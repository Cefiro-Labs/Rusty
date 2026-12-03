//! WireGuard configurations in wg-quick format.
//!
//! The agent brings WireGuard up itself instead of running `wg-quick`, which
//! would touch the VM-wide resolv.conf and routing. The wg-quick-only keys
//! (`Address`, `DNS`, `MTU`…) are taken out of the `[Interface]` section and
//! the rest is fed to `wg setconf` unchanged.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

#[derive(Debug, Default, PartialEq)]
pub struct WgConfig {
    /// What `wg setconf` accepts, with endpoints rewritten to IP addresses.
    pub setconf: String,
    /// Interface addresses with prefix (`10.0.0.2/32`).
    pub addresses: Vec<String>,
    pub dns: Vec<IpAddr>,
    pub mtu: Option<u32>,
    /// `AllowedIPs` of every peer: routed through the tunnel.
    pub allowed: Vec<String>,
    /// Resolved peer endpoints: reached through the uplink.
    pub endpoints: Vec<IpAddr>,
}

/// Keys only wg-quick understands; `wg setconf` rejects them.
const QUICK_ONLY: &[&str] = &[
    "address",
    "dns",
    "mtu",
    "table",
    "preup",
    "postup",
    "predown",
    "postdown",
    "saveconfig",
];

/// Parses `text`; endpoints given by name are resolved with `resolve`.
pub fn parse(text: &str, resolve: impl Fn(&str) -> Result<SocketAddr, String>) -> Result<WgConfig, String> {
    let mut cfg = WgConfig::default();
    let mut section = String::new();
    let mut peers = 0;
    let mut has_key = false;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            section = line.trim_matches(|c| c == '[' || c == ']').trim().to_ascii_lowercase();
            if section == "peer" {
                peers += 1;
            } else if section != "interface" {
                return Err(format!("sección desconocida en la configuración WireGuard: {line}"));
            }
            cfg.setconf.push_str(line);
            cfg.setconf.push('\n');
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("línea no válida en la configuración WireGuard: {line}"));
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        let list = || value.split(',').map(str::trim).filter(|s| !s.is_empty());
        match (section.as_str(), key.as_str()) {
            ("interface", "address") => cfg.addresses.extend(list().map(with_prefix)),
            ("interface", "dns") => cfg.dns.extend(list().filter_map(|s| s.parse::<IpAddr>().ok())),
            ("interface", "mtu") => cfg.mtu = Some(value.parse().map_err(|_| format!("MTU no válida: {value}"))?),
            ("interface", k) if QUICK_ONLY.contains(&k) => {}
            ("interface", "privatekey") => {
                has_key = true;
                cfg.setconf.push_str(&format!("PrivateKey = {value}\n"));
            }
            ("peer", "allowedips") => {
                cfg.allowed.extend(list().map(String::from));
                cfg.setconf.push_str(&format!("AllowedIPs = {value}\n"));
            }
            ("peer", "endpoint") => {
                let addr = match value.parse::<SocketAddr>() {
                    Ok(a) => a,
                    Err(_) => resolve(value)?,
                };
                cfg.endpoints.push(addr.ip());
                cfg.setconf.push_str(&format!("Endpoint = {addr}\n"));
            }
            ("", _) => return Err("falta la sección [Interface]".into()),
            (_, _) => cfg.setconf.push_str(&format!("{line}\n")),
        }
    }
    if !has_key {
        return Err("falta PrivateKey en [Interface]".into());
    }
    if peers == 0 {
        return Err("la configuración WireGuard no tiene ningún [Peer]".into());
    }
    if cfg.addresses.is_empty() {
        return Err("falta Address en [Interface]".into());
    }
    Ok(cfg)
}

fn with_prefix(addr: &str) -> String {
    if addr.contains('/') {
        addr.to_string()
    } else if addr.contains(':') {
        format!("{addr}/128")
    } else {
        format!("{addr}/32")
    }
}

/// Resolves `host:port` with the VM's own resolver (through the uplink).
pub fn resolve_endpoint(hostport: &str) -> Result<SocketAddr, String> {
    hostport
        .to_socket_addrs()
        .map_err(|e| format!("no se puede resolver el endpoint {hostport}: {e}"))?
        .min_by_key(|a| a.is_ipv6()) // prefer IPv4: the uplink may lack IPv6
        .ok_or_else(|| format!("el endpoint {hostport} no tiene direcciones"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = "\
[Interface]
PrivateKey = cHJpdmF0ZQ==   # comment
Address = 10.8.0.2/24, fd00::2
DNS = 10.8.0.1, corp.example
MTU = 1380
PostUp = iptables -A FORWARD
ListenPort = 51820

[Peer]
PublicKey = cHVibGlj
AllowedIPs = 10.8.0.0/24, 192.168.50.0/24
Endpoint = vpn.example.com:51820
PersistentKeepalive = 25
";

    #[test]
    fn splits_wg_quick_keys() {
        let cfg = parse(CONF, |h| {
            assert_eq!(h, "vpn.example.com:51820");
            Ok("203.0.113.5:51820".parse().unwrap())
        })
        .unwrap();
        assert_eq!(cfg.addresses, ["10.8.0.2/24", "fd00::2/128"]);
        assert_eq!(cfg.dns, ["10.8.0.1".parse::<IpAddr>().unwrap()]);
        assert_eq!(cfg.mtu, Some(1380));
        assert_eq!(cfg.allowed, ["10.8.0.0/24", "192.168.50.0/24"]);
        assert_eq!(cfg.endpoints, ["203.0.113.5".parse::<IpAddr>().unwrap()]);
        assert_eq!(
            cfg.setconf,
            "[Interface]\nPrivateKey = cHJpdmF0ZQ==\nListenPort = 51820\n[Peer]\nPublicKey = cHVibGlj\n\
             AllowedIPs = 10.8.0.0/24, 192.168.50.0/24\nEndpoint = 203.0.113.5:51820\nPersistentKeepalive = 25\n"
        );
    }

    #[test]
    fn rejects_incomplete_configs() {
        let no_peer = "[Interface]\nPrivateKey = a\nAddress = 10.0.0.2\n";
        assert!(parse(no_peer, |_| unreachable!()).unwrap_err().contains("[Peer]"));
        let no_addr = "[Interface]\nPrivateKey = a\n[Peer]\nPublicKey = b\n";
        assert!(parse(no_addr, |_| unreachable!()).unwrap_err().contains("Address"));
        assert!(parse("PrivateKey = a", |_| unreachable!()).is_err());
        let ep = "[Interface]\nPrivateKey = a\nAddress = 10.0.0.2\n[Peer]\nEndpoint = nope:1\n";
        assert!(parse(ep, |_| Err("sin DNS".into())).unwrap_err().contains("sin DNS"));
    }
}
