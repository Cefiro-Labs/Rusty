//! VPN configurations as the user imports them, turned into the agent's
//! `gw_up` requests.
//!
//! - WireGuard: a wg-quick `.conf`, passed as is.
//! - OpenVPN: a `.ovpn`. Files it names (`ca`, `cert`, `key`, `tls-auth`…)
//!   are inlined when importing, so the configuration is self-contained and
//!   can live in the Keychain. `auth-user-pass` is answered with the user and
//!   password Rusty keeps, through a file only the gateway sees.
//! - openconnect (Cisco AnyConnect, GlobalProtect, Ivanti/Pulse, Fortinet…)
//!   and openfortivpn: server, user and password; the client asks for OTP
//!   codes while connecting.
//! - IPsec (IKEv2): server, identities and EAP password or a PKCS#12
//!   certificate, turned into a swanctl.conf for the gateway's own charon.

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

/// openconnect protocols, as openconnect names them, with their labels.
pub const OPENCONNECT_PROTOCOLS: &[(&str, &str)] = &[
    ("anyconnect", "Cisco AnyConnect"),
    ("gp", "GlobalProtect"),
    ("pulse", "Ivanti / Pulse"),
    ("nc", "Juniper"),
    ("fortinet", "Fortinet"),
    ("f5", "F5"),
    ("array", "Array"),
];

fn one_line(what: &str, v: &str) -> Result<(), String> {
    if v.contains(['\n', '\r']) {
        Err(format!("{what} no puede tener saltos de línea"))
    } else {
        Ok(())
    }
}

/// The `vpn` object of a `gw_up` request for openconnect.
pub fn openconnect_request(
    protocol: &str,
    server: &str,
    user: &str,
    password: &str,
    authgroup: &str,
) -> Result<Value, String> {
    if !OPENCONNECT_PROTOCOLS.iter().any(|(p, _)| *p == protocol) {
        return Err(format!("protocolo desconocido: {protocol}"));
    }
    if server.trim().is_empty() {
        return Err("falta el servidor de la VPN".into());
    }
    for (what, v) in [
        ("el servidor", server),
        ("el usuario", user),
        ("la contraseña", password),
        ("el grupo", authgroup),
    ] {
        one_line(what, v)?;
    }
    Ok(json!({
        "type": "openconnect",
        "protocol": protocol,
        "server": server.trim(),
        "user": user.trim(),
        "password": password,
        "authgroup": authgroup.trim(),
    }))
}

/// The `vpn` object of a `gw_up` request for openfortivpn. `trusted_cert`
/// holds SHA-256 digests of server certificates, separated by commas or spaces.
pub fn openfortivpn_request(server: &str, user: &str, password: &str, trusted_cert: &str) -> Result<Value, String> {
    if server.trim().is_empty() {
        return Err("falta el servidor de la VPN".into());
    }
    for (what, v) in [
        ("el servidor", server),
        ("el usuario", user),
        ("la contraseña", password),
    ] {
        one_line(what, v)?;
    }
    let certs: Vec<&str> = trusted_cert
        .split([',', ' ', '\n'])
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .collect();
    if let Some(bad) = certs
        .iter()
        .find(|c| !c.chars().all(|ch| ch.is_ascii_hexdigit() || ch == ':'))
    {
        return Err(format!("huella de certificado no válida: {bad}"));
    }
    Ok(json!({
        "type": "openfortivpn",
        "server": server.trim(),
        "user": user.trim(),
        "password": password,
        "trusted_cert": certs,
    }))
}

/// How an IPsec gateway proves who it is.
pub enum IpsecAuth<'a> {
    /// EAP (MSCHAPv2 and the other methods charon negotiates) with a user and password.
    Eap { user: &'a str, password: &'a str },
    /// A client certificate and key in a PKCS#12 file; `id` is the identity
    /// in the certificate (its subject or an e-mail/DNS name in it).
    Certificate {
        id: &'a str,
        p12: &'a [u8],
        password: &'a str,
    },
}

/// A swanctl.conf string value, quoted.
fn swan_str(what: &str, v: &str) -> Result<String, String> {
    one_line(what, v)?;
    Ok(format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// XFRM interface id of the gateway's `ipsec0` (the agent's IPSEC_IF_ID).
const IPSEC_IF_ID: u32 = 0x52;

/// The `vpn` object of a `gw_up` request for IKEv2: a swanctl.conf that
/// routes everything through the gateway's `ipsec0`, plus its files.
/// `remote_id` defaults to the server name; `ca_pem` replaces the system CAs.
pub fn ipsec_request(server: &str, remote_id: &str, auth: &IpsecAuth, ca_pem: Option<&str>) -> Result<Value, String> {
    use base64::Engine;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let server = server.trim();
    if server.is_empty() {
        return Err("falta el servidor de la VPN".into());
    }
    let remote_id = if remote_id.trim().is_empty() {
        server
    } else {
        remote_id.trim()
    };
    let mut files = serde_json::Map::new();
    let (local, secrets) = match auth {
        IpsecAuth::Eap { user, password } => {
            if user.trim().is_empty() {
                return Err("falta el usuario".into());
            }
            let user = swan_str("el usuario", user.trim())?;
            (
                format!("      auth = eap\n      eap_id = {user}\n"),
                format!(
                    "  eap-rusty {{\n    id = {user}\n    secret = {}\n  }}\n",
                    swan_str("la contraseña", password)?
                ),
            )
        }
        IpsecAuth::Certificate { id, p12, password } => {
            if p12.is_empty() {
                return Err("falta el certificado (.p12)".into());
            }
            files.insert("pkcs12/client.p12".into(), b64(p12).into());
            let id_line = if id.trim().is_empty() {
                String::new()
            } else {
                format!("      id = {}\n", swan_str("la identidad", id.trim())?)
            };
            (
                format!("      auth = pubkey\n{id_line}"),
                format!(
                    "  pkcs12-rusty {{\n    file = client.p12\n    secret = {}\n  }}\n",
                    swan_str("la contraseña del certificado", password)?
                ),
            )
        }
    };
    if let Some(ca) = ca_pem.filter(|c| !c.trim().is_empty()) {
        if !ca.contains("BEGIN CERTIFICATE") {
            return Err("la CA no es un certificado PEM".into());
        }
        files.insert("x509ca/ca.pem".into(), b64(ca.as_bytes()).into());
    }
    let config = format!(
        "connections {{
  rusty {{
    version = 2
    remote_addrs = {server}
    vips = 0.0.0.0
    if_id_in = {IPSEC_IF_ID}
    if_id_out = {IPSEC_IF_ID}
    dpd_delay = 30s
    local {{
{local}    }}
    remote {{
      auth = pubkey
      id = {remote_id}
    }}
    children {{
      rusty {{
        remote_ts = 0.0.0.0/0
        if_id_in = {IPSEC_IF_ID}
        if_id_out = {IPSEC_IF_ID}
        set_mark_out = 0/0x1
        updown = /usr/sbin/rusty-agent ipsec-updown
        start_action = start
        dpd_action = restart
      }}
    }}
  }}
}}
secrets {{
{secrets}}}
",
        server = swan_str("el servidor", server)?,
        remote_id = swan_str("la identidad del servidor", remote_id)?,
    );
    Ok(json!({ "type": "ipsec", "config": config, "files": files }))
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
    fn openconnect_and_forti_requests() {
        let r = openconnect_request("gp", " vpn.example ", "ana", "pw", "").unwrap();
        assert_eq!(r["server"], "vpn.example");
        assert_eq!(r["protocol"], "gp");
        assert!(openconnect_request("ssh", "vpn", "", "", "").is_err());
        assert!(openconnect_request("gp", "", "", "", "").is_err());
        assert!(openconnect_request("gp", "vpn", "ana\n--script=x", "", "").is_err());
        let r = openfortivpn_request("fw:10443", "ana", "pw", "ab12cd, EF34").unwrap();
        assert_eq!(r["trusted_cert"], json!(["ab12cd", "EF34"]));
        assert!(openfortivpn_request("fw", "", "", "zz").is_err());
    }

    #[test]
    fn ipsec_swanctl() {
        let r = ipsec_request(
            "vpn.example",
            "",
            &IpsecAuth::Eap {
                user: "bob",
                password: "a\"b\\c",
            },
            None,
        )
        .unwrap();
        let c = r["config"].as_str().unwrap();
        assert!(c.contains("remote_addrs = \"vpn.example\""));
        assert!(c.contains("id = \"vpn.example\""), "remote id defaults to the server");
        assert!(c.contains("eap_id = \"bob\""));
        assert!(c.contains("secret = \"a\\\"b\\\\c\""), "{c}");
        assert!(c.contains("if_id_out = 82"));
        assert_eq!(c.matches('{').count(), c.matches('}').count());
        assert_eq!(r["files"], json!({}));
        let r = ipsec_request(
            "1.2.3.4",
            "vpn.corp",
            &IpsecAuth::Certificate {
                id: "ana@corp",
                p12: b"P12",
                password: "x",
            },
            Some("-----BEGIN CERTIFICATE-----\nA\n-----END CERTIFICATE-----\n"),
        )
        .unwrap();
        let c = r["config"].as_str().unwrap();
        assert!(c.contains("auth = pubkey\n      id = \"ana@corp\""));
        assert!(c.contains("file = client.p12"));
        assert_eq!(r["files"]["pkcs12/client.p12"], "UDEy");
        assert!(r["files"]["x509ca/ca.pem"].is_string());
        assert!(ipsec_request("vpn", "", &IpsecAuth::Eap { user: "", password: "" }, None).is_err());
        assert!(
            ipsec_request(
                "vpn",
                "",
                &IpsecAuth::Eap {
                    user: "a",
                    password: ""
                },
                Some("nope")
            )
            .is_err()
        );
    }

    /// The e2e test in QEMU connects with a copy of this configuration.
    #[test]
    fn e2e_test_uses_the_generated_swanctl() {
        let test = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../image/test-e2e.py")).unwrap();
        let copy = test
            .split_once("SWANCTL_CLIENT = \"\"\"")
            .and_then(|(_, rest)| rest.split_once("\"\"\""))
            .unwrap()
            .0;
        let auth = IpsecAuth::Eap {
            user: "bob",
            password: "clave-ipsec",
        };
        let r = ipsec_request("203.0.113.2", "vpn.test", &auth, None).unwrap();
        assert_eq!(copy, r["config"].as_str().unwrap());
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
