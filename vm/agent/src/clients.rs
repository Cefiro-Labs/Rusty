//! VPN clients besides WireGuard and OpenVPN, and the hooks they call.
//!
//! - openconnect (AnyConnect, GlobalProtect, Ivanti/Pulse, Fortinet, F5,
//!   Array) calls `rusty-agent vpnc-script` instead of vpnc-scripts: it sets
//!   the tunnel's address, routes and DNS inside the gateway.
//! - openfortivpn sets its routes and DNS itself (in the gateway's private
//!   `/etc` and `/run`) and drives pppd.
//! - strongSwan runs under `rusty-agent ipsec-run DIR`: an XFRM interface
//!   `ipsec0`, a charon of its own and `swanctl --load-all`. Its updown hook,
//!   `rusty-agent ipsec-updown`, routes the remote traffic selectors through
//!   `ipsec0`.
//!
//! Every hook marks the tunnel as up with `/etc/rusty-vpn-up`, like the
//! OpenVPN one.

use crate::util::run;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::Path;

/// Protocols of openconnect a gateway may use.
pub const OPENCONNECT_PROTOCOLS: &[&str] = &["anyconnect", "gp", "pulse", "nc", "fortinet", "f5", "array"];

/// The charon plugins a gateway loads.
pub const CHARON_PLUGINS: &str = "random nonce openssl aes sha1 sha2 hmac gmp curve25519 pem pkcs1 pkcs8 pkcs12 x509 \
revocation constraints pubkey kernel-netlink socket-default vici updown resolve attr eap-identity eap-mschapv2 \
eap-md5 eap-gtc eap-tls eap-ttls eap-peap eap-dynamic xauth-generic counters";

/// XFRM interface id shared by the `ipsec0` link and the SAs.
pub const IPSEC_IF_ID: u32 = 0x52;

const UP_MARKER: &str = "/etc/rusty-vpn-up";

fn agent() -> Result<String, String> {
    Ok(std::env::current_exe()
        .map_err(|e| e.to_string())?
        .display()
        .to_string())
}

/// Writes `body` to `dir/name` (mode 0600), creating parent directories.
pub fn write_private(dir: &str, name: &str, body: &[u8]) -> Result<(), String> {
    if name.is_empty() || name.starts_with('/') || name.split('/').any(|c| c.is_empty() || c.starts_with('.')) {
        return Err(format!("nombre de archivo no válido: {name}"));
    }
    let path = Path::new(dir).join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&path, body).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// What a gateway asks of openconnect (see `proto::Vpn::Openconnect`).
pub struct Openconnect<'a> {
    pub protocol: &'a str,
    pub server: &'a str,
    pub user: &'a str,
    pub password: &'a str,
    pub authgroup: &'a str,
    pub usergroup: &'a str,
    pub servercert: &'a str,
    pub cookie: &'a str,
}

/// The openconnect command line and what to write first on its stdin.
pub fn openconnect_argv(o: &Openconnect) -> Result<(Vec<String>, Option<String>), String> {
    if !OPENCONNECT_PROTOCOLS.contains(&o.protocol) {
        return Err(format!("protocolo de openconnect desconocido: {}", o.protocol));
    }
    if o.server.trim().is_empty() || o.server.starts_with('-') {
        return Err("falta el servidor de la VPN".into());
    }
    let agent = agent()?;
    let mut argv = vec![
        "openconnect".to_string(),
        format!("--protocol={}", o.protocol),
        "--interface=tun0".into(),
        // Notice a dead tunnel in half a minute, not when the server says
        "--force-dpd=30".into(),
        format!("--script={agent} vpnc-script"),
    ];
    let mut stdin = None;
    if !o.cookie.is_empty() {
        argv.push("--cookie-on-stdin".into());
        stdin = Some(o.cookie.to_string());
    } else {
        if !o.user.is_empty() {
            argv.push(format!("--user={}", o.user));
        }
        if !o.authgroup.is_empty() {
            argv.push(format!("--authgroup={}", o.authgroup));
        }
        if !o.usergroup.is_empty() {
            argv.push(format!("--usergroup={}", o.usergroup));
        }
        if !o.password.is_empty() {
            argv.push("--passwd-on-stdin".into());
            stdin = Some(o.password.to_string());
        }
    }
    if !o.servercert.is_empty() {
        argv.push(format!("--servercert={}", o.servercert));
    }
    argv.push("--".into());
    argv.push(o.server.trim().to_string());
    Ok((argv, stdin))
}

/// Writes openfortivpn's configuration in `dir` and returns its command line.
pub fn openfortivpn_argv(
    dir: &str,
    server: &str,
    user: &str,
    password: &str,
    trusted_cert: &[String],
) -> Result<Vec<String>, String> {
    let server = server.trim();
    let (host, port) = match server.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (h, p),
        _ => (server, "443"),
    };
    if host.is_empty() {
        return Err("falta el servidor de la VPN".into());
    }
    let clean = |s: &str| !s.contains(['\n', '\r']);
    if !clean(host) || !clean(user) || !clean(password) || !trusted_cert.iter().all(|c| clean(c)) {
        return Err("la configuración de openfortivpn tiene saltos de línea".into());
    }
    let mut conf = format!("host = {host}\nport = {port}\nset-dns = 1\nset-routes = 1\npppd-use-peerdns = 0\n");
    if !user.is_empty() {
        conf += &format!("username = {user}\n");
    }
    if !password.is_empty() {
        conf += &format!("password = {password}\n");
    }
    for c in trusted_cert {
        conf += &format!("trusted-cert = {}\n", c.trim());
    }
    write_private(dir, "openfortivpn.conf", conf.as_bytes())?;
    Ok(vec![
        "openfortivpn".into(),
        "-c".into(),
        format!("{dir}/openfortivpn.conf"),
    ])
}

/// Writes strongSwan's files in `dir` and returns the `ipsec-run` command.
pub fn ipsec_argv(dir: &str, config: &str, files: &BTreeMap<String, String>) -> Result<Vec<String>, String> {
    use base64::Engine;
    let swanctl = format!("{dir}/swanctl");
    write_private(&swanctl, "swanctl.conf", config.as_bytes())?;
    for (name, b64) in files {
        let body = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| format!("{name}: base64 no válido: {e}"))?;
        write_private(&swanctl, name, &body)?;
    }
    // Without a CA of its own, trust the system ones (like a browser would).
    let has_ca = std::fs::read_dir(format!("{swanctl}/x509ca")).is_ok_and(|mut d| d.next().is_some());
    if !has_ca {
        std::fs::create_dir_all(format!("{swanctl}/x509ca")).map_err(|e| e.to_string())?;
        if let Ok(entries) = std::fs::read_dir("/usr/share/ca-certificates/mozilla") {
            for e in entries.flatten() {
                let _ = std::os::unix::fs::symlink(e.path(), Path::new(&swanctl).join("x509ca").join(e.file_name()));
            }
        }
    }
    let conf = "# Generated by rusty-agent: system plugins, then this gateway's settings.
include /etc/strongswan.d/*.conf

charon {
  # Only what a client needs: no kernel-libipsec (it makes its own TUN
  # device), no HA, DHCP or multicast forecast plugins.
  load = PLUGINS
  install_routes = no
  install_virtual_ip = yes
  install_virtual_ip_on = ipsec0
  plugins {
    resolve {
      file = /etc/resolv.conf
    }
    vici {
      socket = unix:///run/charon.vici
    }
  }
}

swanctl {
  load = random openssl pem pkcs1 pkcs8 pkcs12 x509 revocation constraints pubkey
}
";
    let conf = conf.replace("PLUGINS", CHARON_PLUGINS);
    write_private(dir, "strongswan.conf", conf.as_bytes())?;
    Ok(vec![agent()?, "ipsec-run".into(), dir.to_string()])
}

/// The address of the root namespace on the gateway's veth: the next hop
/// to the VPN server, whatever the default route is now.
fn uplink_gateway() -> Result<Ipv4Addr, String> {
    let out = run(&["ip", "-4", "-o", "addr", "show", "dev", "eth0"])?;
    let addr = out
        .split_whitespace()
        .skip_while(|w| *w != "inet")
        .nth(1)
        .and_then(|a| a.split('/').next()?.parse::<Ipv4Addr>().ok())
        .ok_or("eth0 no tiene dirección")?;
    Ok(Ipv4Addr::from(u32::from(addr) - 1))
}

/// Keeps the VPN server reachable through the uplink once the default route
/// points at the tunnel.
fn route_to_server(server: &str) -> Result<(), String> {
    match server.parse::<Ipv4Addr>() {
        Ok(ip) => {
            let via = uplink_gateway()?.to_string();
            run(&[
                "ip",
                "route",
                "replace",
                &format!("{ip}/32"),
                "via",
                &via,
                "dev",
                "eth0",
            ])
            .map(drop)
        }
        Err(_) => Ok(()), // IPv6 server: the VM has no IPv6 uplink, nothing to protect
    }
}

fn resolv_conf(servers: &[&str], domain: Option<&str>) -> String {
    let mut s = String::new();
    if let Some(d) = domain.filter(|d| !d.trim().is_empty()) {
        s += &format!("search {}\n", d.trim());
    }
    for ns in servers {
        s += &format!("nameserver {ns}\n");
    }
    s
}

fn marker(up: bool) {
    if up {
        let _ = std::fs::write(UP_MARKER, "");
    } else {
        let _ = std::fs::remove_file(UP_MARKER);
    }
}

/// Split routes of vpnc-script's environment: `PREFIX_N_ADDR`/`_MASKLEN`.
fn split_routes(env: &BTreeMap<String, String>, prefix: &str) -> Vec<String> {
    let n: usize = env.get(prefix).and_then(|n| n.parse().ok()).unwrap_or(0);
    (0..n)
        .filter_map(|i| {
            let addr = env.get(&format!("{prefix}_{i}_ADDR"))?;
            let len = env.get(&format!("{prefix}_{i}_MASKLEN"))?;
            Some(format!("{addr}/{len}"))
        })
        .collect()
}

/// What vpnc-script must do, as `ip` commands and a resolv.conf (pure, for tests).
fn vpnc_plan(env: &BTreeMap<String, String>) -> (Vec<Vec<String>>, Option<String>) {
    let get = |k: &str| env.get(k).map(String::as_str).unwrap_or("");
    let dev = get("TUNDEV");
    let mut cmds: Vec<Vec<String>> = vec![];
    let mut ip = |args: &[&str]| {
        cmds.push(
            std::iter::once("ip")
                .chain(args.iter().copied())
                .map(String::from)
                .collect(),
        )
    };
    let mtu = env.get("INTERNAL_IP4_MTU").map_or("1300", String::as_str);
    ip(&["link", "set", "dev", dev, "up", "mtu", mtu]);
    let v4 = get("INTERNAL_IP4_ADDRESS");
    if !v4.is_empty() {
        ip(&["addr", "replace", &format!("{v4}/32"), "dev", dev]);
    }
    // INTERNAL_IP6_NETMASK carries the address with its prefix when set.
    let v6 = match (get("INTERNAL_IP6_NETMASK"), get("INTERNAL_IP6_ADDRESS")) {
        (m, _) if m.contains('/') => m.to_string(),
        (_, a) if !a.is_empty() => format!("{a}/128"),
        _ => String::new(),
    };
    if !v6.is_empty() {
        ip(&["-6", "addr", "replace", &v6, "dev", dev]);
    }
    let inc4 = split_routes(env, "CISCO_SPLIT_INC");
    if inc4.is_empty() {
        if !v4.is_empty() {
            ip(&["route", "replace", "default", "dev", dev]);
        }
    } else {
        for net in &inc4 {
            ip(&["route", "replace", net, "dev", dev]);
        }
    }
    if !v6.is_empty() {
        let inc6 = split_routes(env, "CISCO_IPV6_SPLIT_INC");
        if inc6.is_empty() {
            ip(&["-6", "route", "replace", "default", "dev", dev]);
        }
        for net in &inc6 {
            ip(&["-6", "route", "replace", net, "dev", dev]);
        }
    }
    let dns: Vec<&str> = [get("INTERNAL_IP4_DNS"), get("INTERNAL_IP6_DNS")]
        .iter()
        .flat_map(|s| s.split_whitespace())
        .collect();
    let resolv = (!dns.is_empty()).then(|| resolv_conf(&dns, env.get("CISCO_DEF_DOMAIN").map(String::as_str)));
    (cmds, resolv)
}

/// `rusty-agent vpnc-script`: openconnect's `--script`.
pub fn vpnc_script() -> Result<(), String> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let reason = env.get("reason").map(String::as_str).unwrap_or("");
    match reason {
        "connect" => {
            if let Some(gw) = env.get("VPNGATEWAY") {
                route_to_server(gw)?;
            }
            let (cmds, resolv) = vpnc_plan(&env);
            for c in &cmds {
                let argv: Vec<&str> = c.iter().map(String::as_str).collect();
                run(&argv)?;
            }
            if let Some(r) = resolv {
                std::fs::write("/etc/resolv.conf", r).map_err(|e| format!("/etc/resolv.conf: {e}"))?;
            }
            if !split_routes(&env, "CISCO_SPLIT_EXC").is_empty() {
                println!(
                    "rusty-agent: las exclusiones del túnel (split-exclude) se ignoran: el kill switch las bloquea"
                );
            }
            marker(true);
            println!(
                "rusty-agent: túnel activo: {} en {}",
                env.get("INTERNAL_IP4_ADDRESS").map_or("-", String::as_str),
                env.get("TUNDEV").map_or("-", String::as_str)
            );
        }
        "reconnect" => marker(true),
        "attempt-reconnect" | "disconnect" => marker(false),
        _ => {} // pre-init and future reasons
    }
    Ok(())
}

/// `rusty-agent ipsec-run DIR`: PID 1 of an IPsec gateway (inside `nsrun`).
pub fn ipsec_run(args: &[String]) -> Result<(), String> {
    let [dir] = args else {
        return Err("uso: rusty-agent ipsec-run DIR".into());
    };
    let id = IPSEC_IF_ID.to_string();
    run(&[
        "ip", "link", "add", "ipsec0", "type", "xfrm", "dev", "eth0", "if_id", &id,
    ])?;
    run(&["ip", "link", "set", "ipsec0", "mtu", "1400", "up"])?;
    let charon = ["/usr/lib/ipsec/charon", "/usr/libexec/ipsec/charon"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .ok_or("no encuentro charon en la imagen")?;
    let mut daemon = std::process::Command::new(charon)
        .env("STRONGSWAN_CONF", format!("{dir}/strongswan.conf"))
        .spawn()
        .map_err(|e| format!("{charon}: {e}"))?;
    let start = std::time::Instant::now();
    while !Path::new("/run/charon.vici").exists() {
        if start.elapsed() > std::time::Duration::from_secs(15) || daemon.try_wait().ok().flatten().is_some() {
            let _ = daemon.kill();
            return Err("charon no arrancó".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // charon's own log goes to the gateway log through vici
    let _ = std::process::Command::new("swanctl")
        .args(["--log", "--uri", "unix:///run/charon.vici"])
        .env("STRONGSWAN_CONF", format!("{dir}/strongswan.conf"))
        .spawn();
    let load = std::process::Command::new("swanctl")
        .args(["--load-all", "--uri", "unix:///run/charon.vici", "--file"])
        .arg(format!("{dir}/swanctl/swanctl.conf"))
        .env("SWANCTL_DIR", format!("{dir}/swanctl"))
        .env("STRONGSWAN_CONF", format!("{dir}/strongswan.conf"))
        .status()
        .map_err(|e| format!("swanctl: {e}"))?;
    if !load.success() {
        let _ = daemon.kill();
        return Err("swanctl no pudo cargar la configuración".into());
    }
    let status = daemon.wait().map_err(|e| e.to_string())?;
    Err(format!("charon terminó: {status}"))
}

/// `rusty-agent ipsec-updown`: strongSwan's updown hook for one CHILD_SA.
pub fn ipsec_updown() -> Result<(), String> {
    let get = |k: &str| std::env::var(k).unwrap_or_default();
    let verb = get("PLUTO_VERB");
    let peer_client = get("PLUTO_PEER_CLIENT");
    let dest = match peer_client.as_str() {
        "0.0.0.0/0" | "::/0" => "default",
        other => other,
    };
    let fam = if peer_client.contains(':') { "-6" } else { "-4" };
    let src = get("PLUTO_MY_SOURCEIP");
    match verb.as_str() {
        v if v.starts_with("up-client") => {
            route_to_server(&get("PLUTO_PEER"))?;
            let mut argv = vec!["ip", fam, "route", "replace", dest, "dev", "ipsec0"];
            if !src.is_empty() && src.contains(':') == peer_client.contains(':') {
                argv.extend(["src", src.as_str()]);
            }
            run(&argv)?;
            marker(true);
            println!("rusty-agent: túnel IPsec activo: {peer_client} por ipsec0 ({src})");
        }
        v if v.starts_with("down-client") => {
            let _ = run(&["ip", fam, "route", "del", dest, "dev", "ipsec0"]);
            marker(false);
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn openconnect_command_lines() {
        let oc = |protocol, server, user, password, servercert, cookie| Openconnect {
            protocol,
            server,
            user,
            password,
            authgroup: "",
            usergroup: "",
            servercert,
            cookie,
        };
        let (argv, stdin) = openconnect_argv(&oc("gp", "vpn.example", "ana", "s3cr", "", "")).unwrap();
        assert!(argv.contains(&"--protocol=gp".to_string()));
        assert!(argv.contains(&"--user=ana".to_string()));
        assert!(argv.contains(&"--passwd-on-stdin".to_string()));
        assert_eq!(argv.last().unwrap(), "vpn.example");
        assert_eq!(stdin.as_deref(), Some("s3cr"));
        let (argv, stdin) = openconnect_argv(&oc("anyconnect", "vpn", "ana", "pw", "pin-sha256:x", "COOKIE")).unwrap();
        assert!(argv.contains(&"--cookie-on-stdin".to_string()));
        assert!(!argv.iter().any(|a| a.starts_with("--user")));
        assert!(argv.contains(&"--servercert=pin-sha256:x".to_string()));
        assert_eq!(stdin.as_deref(), Some("COOKIE"));
        assert!(openconnect_argv(&oc("ssh", "vpn", "", "", "", "")).is_err());
        assert!(openconnect_argv(&oc("gp", "--script=x", "", "", "", "")).is_err());
    }

    #[test]
    fn vpnc_full_tunnel() {
        let (cmds, resolv) = vpnc_plan(&env(&[
            ("TUNDEV", "tun0"),
            ("INTERNAL_IP4_ADDRESS", "10.77.0.5"),
            ("INTERNAL_IP4_MTU", "1400"),
            ("INTERNAL_IP4_DNS", "10.77.0.1 10.77.0.2"),
            ("CISCO_DEF_DOMAIN", "corp.example"),
        ]));
        let flat: Vec<String> = cmds.iter().map(|c| c.join(" ")).collect();
        assert_eq!(flat[0], "ip link set dev tun0 up mtu 1400");
        assert!(flat.contains(&"ip addr replace 10.77.0.5/32 dev tun0".into()));
        assert!(flat.contains(&"ip route replace default dev tun0".into()));
        assert_eq!(
            resolv.unwrap(),
            "search corp.example\nnameserver 10.77.0.1\nnameserver 10.77.0.2\n"
        );
    }

    #[test]
    fn vpnc_split_tunnel() {
        let (cmds, resolv) = vpnc_plan(&env(&[
            ("TUNDEV", "tun0"),
            ("INTERNAL_IP4_ADDRESS", "10.77.0.5"),
            ("CISCO_SPLIT_INC", "2"),
            ("CISCO_SPLIT_INC_0_ADDR", "10.0.0.0"),
            ("CISCO_SPLIT_INC_0_MASKLEN", "8"),
            ("CISCO_SPLIT_INC_1_ADDR", "192.168.5.0"),
            ("CISCO_SPLIT_INC_1_MASKLEN", "24"),
            ("INTERNAL_IP6_NETMASK", "fd00::5/64"),
        ]));
        let flat: Vec<String> = cmds.iter().map(|c| c.join(" ")).collect();
        assert!(flat.contains(&"ip route replace 10.0.0.0/8 dev tun0".into()));
        assert!(flat.contains(&"ip route replace 192.168.5.0/24 dev tun0".into()));
        assert!(!flat.iter().any(|c| c == "ip route replace default dev tun0"));
        assert!(flat.contains(&"ip -6 addr replace fd00::5/64 dev tun0".into()));
        assert!(resolv.is_none());
    }

    #[test]
    fn private_files() {
        let dir = std::env::temp_dir().join(format!("rusty-clients-{}", std::process::id()));
        let dir = dir.to_str().unwrap();
        write_private(dir, "x509ca/ca.pem", b"x").unwrap();
        assert!(write_private(dir, "../etc/passwd", b"x").is_err());
        assert!(write_private(dir, "/etc/passwd", b"x").is_err());
        assert!(write_private(dir, "a//b", b"x").is_err());
        let argv = openfortivpn_argv(dir, "fw.example:10443", "ana", "pw", &["ab12".into()]).unwrap();
        assert_eq!(argv[0], "openfortivpn");
        let conf = std::fs::read_to_string(format!("{dir}/openfortivpn.conf")).unwrap();
        assert!(conf.contains("host = fw.example\nport = 10443\n"));
        assert!(conf.contains("trusted-cert = ab12\n"));
        assert!(openfortivpn_argv(dir, "fw", "ana\nhost = evil", "", &[]).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
