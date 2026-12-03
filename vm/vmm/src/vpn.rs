//! VPN configurations as the user imports them, turned into the agent's
//! `gw_up` requests.
//!
//! - WireGuard: a wg-quick `.conf`, passed as is.
//! - OpenVPN: a `.ovpn`. Files it names (`ca`, `cert`, `key`, `tls-auth`…)
//!   are inlined when importing, so the configuration is self-contained and
//!   can live in the Keychain. `auth-user-pass` is answered with the user and
//!   password Rusty keeps, through a file only the gateway sees.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Directives whose argument is a file that can be written inline.
const INLINE: &[&str] = &[
    "ca",
    "cert",
    "key",
    "tls-auth",
    "tls-crypt",
    "tls-crypt-v2",
    "extra-certs",
    "dh",
];

/// Inlines the files a `.ovpn` refers to (relative to `dir`). Also returns
/// the user and password of an `auth-user-pass FILE`, if it names one.
pub fn inline_ovpn(text: &str, dir: &Path) -> Result<(String, Option<(String, String)>), String> {
    let mut out = String::with_capacity(text.len());
    let mut creds = None;
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            [d, file, rest @ ..] if INLINE.contains(d) && *file != "[inline]" && !file.starts_with('#') => {
                let path = dir.join(file.trim_matches('"'));
                let body = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                out.push_str(&format!("<{d}>\n{}\n</{d}>\n", body.trim_end()));
                if *d == "tls-auth"
                    && let Some(dirn) = rest.first()
                {
                    out.push_str(&format!("key-direction {dirn}\n"));
                }
            }
            ["auth-user-pass", file, ..] if !file.starts_with('#') => {
                let path = dir.join(file.trim_matches('"'));
                if let Ok(body) = std::fs::read_to_string(&path) {
                    let mut l = body.lines();
                    if let (Some(u), Some(p)) = (l.next(), l.next()) {
                        creds = Some((u.to_string(), p.to_string()));
                    }
                }
                out.push_str("auth-user-pass\n");
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    Ok((out, creds))
}

/// Whether the server asks for a user and password.
pub fn ovpn_needs_password(config: &str) -> bool {
    config
        .lines()
        .any(|l| l.split_whitespace().next() == Some("auth-user-pass"))
}

/// The `vpn` object of a `gw_up` request for an OpenVPN configuration.
pub fn openvpn_request(config: &str, user: &str, password: &str) -> Result<Value, String> {
    if !ovpn_needs_password(config) {
        return Ok(json!({ "type": "openvpn", "config": config }));
    }
    if user.is_empty() {
        return Err("el servidor OpenVPN pide usuario y contraseña: escríbelos en el gateway".into());
    }
    let config: String = config
        .lines()
        .map(|l| {
            if l.split_whitespace().next() == Some("auth-user-pass") {
                "auth-user-pass auth.txt"
            } else {
                l
            }
        })
        .map(|l| format!("{l}\n"))
        .collect();
    Ok(json!({
        "type": "openvpn",
        "config": config,
        "files": { "auth.txt": format!("{user}\n{password}\n") },
    }))
}

pub fn wireguard_request(config: &str) -> Value {
    json!({ "type": "wireguard", "config": config })
}

/// A short fingerprint of a `gw_up` request, so the VM's copy of a gateway is
/// replaced when its configuration changes.
pub fn fingerprint(vpn: &Value) -> String {
    let h = Sha256::digest(vpn.to_string().as_bytes());
    h.iter().take(5).map(|b| format!("{b:02x}")).collect()
}

/// One line describing a configuration, for the editor.
pub fn summary(config: &str) -> String {
    let get = |key: &str| {
        config.lines().find_map(|l| {
            let l = l.trim();
            let (k, v) = l
                .split_once('=')
                .map(|(k, v)| (k.trim(), v.trim()))
                .or_else(|| l.split_once(' '))?;
            k.eq_ignore_ascii_case(key).then(|| v.trim().to_string())
        })
    };
    if config.contains("[Interface]") {
        let peers = config.matches("[Peer]").count();
        let addr = get("Address").unwrap_or_else(|| "sin dirección".into());
        let ep = get("Endpoint").unwrap_or_else(|| "sin endpoint".into());
        format!(
            "WireGuard · {addr} · {peers} peer{} · {ep}",
            if peers == 1 { "" } else { "s" }
        )
    } else {
        let remote = get("remote").unwrap_or_else(|| "sin servidor (remote)".into());
        let auth = if ovpn_needs_password(config) {
            " · usuario y contraseña"
        } else {
            ""
        };
        format!("OpenVPN · {remote}{auth}")
    }
}

/// Checks that `text` looks like the kind of configuration expected.
pub fn validate(text: &str, wireguard: bool) -> Result<(), String> {
    if wireguard {
        if !text.contains("[Interface]") || !text.contains("[Peer]") {
            return Err("no parece una configuración WireGuard (faltan [Interface] o [Peer])".into());
        }
    } else if !text.lines().any(|l| l.trim_start().starts_with("remote ")) {
        return Err("no parece una configuración OpenVPN (falta la línea remote)".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inlines_ovpn_files() {
        let dir = std::env::temp_dir().join(format!("rusty-ovpn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ca.crt"),
            "-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        std::fs::write(dir.join("ta.key"), "KEY\n").unwrap();
        std::fs::write(dir.join("pass.txt"), "ana\nsecreto\n").unwrap();
        let ovpn = "client\nremote vpn.example.com 1194\nca ca.crt\ntls-auth ta.key 1\nauth-user-pass pass.txt\n<cert>\nX\n</cert>\n";
        let (out, creds) = inline_ovpn(ovpn, &dir).unwrap();
        assert_eq!(
            out,
            "client\nremote vpn.example.com 1194\n<ca>\n-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----\n</ca>\n\
             <tls-auth>\nKEY\n</tls-auth>\nkey-direction 1\nauth-user-pass\n<cert>\nX\n</cert>\n"
        );
        assert_eq!(creds, Some(("ana".into(), "secreto".into())));
        assert!(inline_ovpn("ca nope.crt\n", &dir).unwrap_err().contains("nope.crt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn openvpn_password_goes_in_a_file() {
        let r = openvpn_request("remote a 1\nauth-user-pass\n", "ana", "x").unwrap();
        assert_eq!(r["config"], "remote a 1\nauth-user-pass auth.txt\n");
        assert_eq!(r["files"]["auth.txt"], "ana\nx\n");
        assert!(openvpn_request("remote a 1\nauth-user-pass\n", "", "").is_err());
        let r = openvpn_request("remote a 1\n", "", "").unwrap();
        assert!(r.get("files").is_none());
    }

    #[test]
    fn summaries_and_fingerprints() {
        let wg = "[Interface]\nPrivateKey = k\nAddress = 10.8.0.2/24\n[Peer]\nEndpoint = vpn.x:51820\n";
        assert_eq!(summary(wg), "WireGuard · 10.8.0.2/24 · 1 peer · vpn.x:51820");
        assert_eq!(
            summary("remote vpn.y 443 tcp\nauth-user-pass\n"),
            "OpenVPN · vpn.y 443 tcp · usuario y contraseña"
        );
        assert!(validate(wg, true).is_ok());
        assert!(validate(wg, false).is_err());
        assert!(validate("remote a 1", false).is_ok());
        let a = fingerprint(&wireguard_request(wg));
        assert_eq!(a.len(), 10);
        assert_ne!(a, fingerprint(&wireguard_request("otra")));
    }
}
