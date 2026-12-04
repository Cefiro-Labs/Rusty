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

/// Inline PEM/key blocks whose contents are not OpenVPN directives.
const OVPN_OPAQUE_TAGS: &[&str] = &[
    "ca",
    "cert",
    "key",
    "tls-auth",
    "tls-crypt",
    "tls-crypt-v2",
    "extra-certs",
    "dh",
    "secret",
    "crl-verify",
    "pkcs12",
];

/// Directives dropped from imported configurations: hooks, logging and
/// process management that Rusty does itself (`--up`, `--down`, its own log),
/// or that only make sense on the machine the profile was exported for.
/// Common in real profiles (`setenv FORWARD_COMPATIBLE 1` in OpenVPN Access
/// Server ones, `script-security 2` + `up update-resolv-conf` on Linux), so
/// they are removed rather than refused.
const STRIPPED_OVPN_DIRECTIVES: &[&str] = &[
    "script-security",
    "up",
    "down",
    "down-pre",
    "up-delay",
    "up-restart",
    "route-up",
    "route-pre-down",
    "ipchange",
    "user",
    "group",
    "setenv",
    "setenv-safe",
    "log",
    "log-append",
    "status",
    "writepid",
    "daemon",
    "cd",
    "tmp-dir",
];

/// Directives that load code, run commands, read other files of the VM or
/// open a control channel: a profile with them is refused.
const FORBIDDEN_OVPN_DIRECTIVES: &[&str] = &[
    "client-connect",
    "client-disconnect",
    "learn-address",
    "auth-user-pass-verify",
    "tls-verify",
    "tls-crypt-v2-verify",
    "client-crresponse",
    "plugin",
    "config",
    "management",
    "askpass",
    "chroot",
    "ifconfig-pool-persist",
    "replay-persist",
    "inetd",
];

const MAX_INLINE_FILE_BYTES: u64 = 1 << 20;

/// Tokenizes one OpenVPN configuration line, handling single/double quotes,
/// backslash escapes and `#`/`;` comments.
fn tokenize_ovpn_line(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == '\\' && q == '"' {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            } else if c == q {
                quote = None;
            } else {
                cur.push(c);
            }
            continue;
        }
        match c {
            '#' | ';' if !in_token => break,
            '"' | '\'' => {
                quote = Some(c);
                in_token = true;
            }
            '\\' => {
                in_token = true;
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut cur));
                    in_token = false;
                }
            }
            _ => {
                in_token = true;
                cur.push(c);
            }
        }
    }
    if in_token {
        tokens.push(cur);
    }
    tokens
}

/// Reads an external file referenced by a `.ovpn`, confined strictly within `dir`
/// (rejecting absolute paths, `..`, symlink escapes, oversized files and `</` tags).
fn read_confined_ovpn_file(dir: &Path, file: &str) -> Result<String, String> {
    let bytes = read_confined_ovpn_bytes(dir, file)?;
    let body = String::from_utf8(bytes).map_err(|_| format!("{file}: no es un archivo de texto"))?;
    if body.contains("</") {
        return Err(format!(
            "el archivo {file} contiene una etiqueta de cierre `</` no válida"
        ));
    }
    Ok(body)
}

/// The bytes of a file a `.ovpn` names, confined like [`read_confined_ovpn_file`].
fn read_confined_ovpn_bytes(dir: &Path, file: &str) -> Result<Vec<u8>, String> {
    let rel = Path::new(file);
    if file.is_empty()
        || rel.is_absolute()
        || file.starts_with('~')
        || rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir))
    {
        return Err(format!("ruta no permitida en la configuración OpenVPN: {file}"));
    }
    let base = std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let target = std::fs::canonicalize(dir.join(rel)).map_err(|e| format!("{file}: {e}"))?;
    if !target.starts_with(&base) {
        return Err(format!(
            "el archivo {file} apunta fuera de la carpeta del .ovpn y no se leerá"
        ));
    }
    let meta = std::fs::metadata(&target).map_err(|e| format!("{file}: {e}"))?;
    if meta.len() > MAX_INLINE_FILE_BYTES {
        return Err(format!("el archivo {file} supera el límite de 1 MiB"));
    }
    std::fs::read(&target).map_err(|e| format!("{file}: {e}"))
}

/// Inlines the files a `.ovpn` refers to (relative to `dir`, when importing
/// from disk). Pass `dir = None` when pasting from the clipboard so external
/// host files are never read. Also returns the user and password of an
/// `auth-user-pass FILE`, if it names one.
pub fn inline_ovpn(text: &str, dir: Option<&Path>) -> Result<(String, Option<(String, String)>), String> {
    let mut out = String::with_capacity(text.len());
    let mut creds = None;
    let mut in_tag: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(tag) = &in_tag {
            out.push_str(line);
            out.push('\n');
            if trimmed.eq_ignore_ascii_case(&format!("</{tag}>")) {
                in_tag = None;
            }
            continue;
        }
        if let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
            let lower = inner.to_ascii_lowercase();
            if OVPN_OPAQUE_TAGS.contains(&lower.as_str()) {
                in_tag = Some(lower);
                out.push_str(line);
                out.push('\n');
                continue;
            }
        }
        let words = tokenize_ovpn_line(line);
        let Some(first) = words.first() else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        let directive = first.trim_start_matches('-').to_ascii_lowercase();
        if INLINE.contains(&directive.as_str())
            && let Some(file) = words.get(1)
            && file != "[inline]"
        {
            let Some(base) = dir else {
                return Err(format!(
                    "la configuración referencia el archivo externo «{file}»; impórtala desde su carpeta con «Importar…»"
                ));
            };
            let body = read_confined_ovpn_file(base, file)?;
            out.push_str(&format!("<{directive}>\n{}\n</{directive}>\n", body.trim_end()));
            if directive == "tls-auth"
                && let Some(dirn) = words.get(2)
            {
                out.push_str(&format!("key-direction {dirn}\n"));
            }
            continue;
        }
        // A PKCS#12 bundle (pfSense and others export it as a file) is binary:
        // OpenVPN takes it inline in base64.
        if directive == "pkcs12"
            && let Some(file) = words.get(1)
            && file != "[inline]"
        {
            let Some(base) = dir else {
                return Err(format!(
                    "la configuración referencia el archivo externo «{file}»; impórtala desde su carpeta con «Importar…»"
                ));
            };
            use base64::Engine;
            let body = base64::engine::general_purpose::STANDARD.encode(read_confined_ovpn_bytes(base, file)?);
            out.push_str("<pkcs12>\n");
            for chunk in body.as_bytes().chunks(64) {
                out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
                out.push('\n');
            }
            out.push_str("</pkcs12>\n");
            continue;
        }
        if directive == "auth-user-pass"
            && let Some(file) = words.get(1)
        {
            if let Some(base) = dir
                && let Ok(body) = read_confined_ovpn_file(base, file)
            {
                let mut l = body.lines();
                if let (Some(u), Some(p)) = (l.next(), l.next()) {
                    creds = Some((u.to_string(), p.to_string()));
                }
            }
            out.push_str("auth-user-pass\n");
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    Ok((out, creds))
}

/// Whether the server asks for a user and password.
pub fn ovpn_needs_password(config: &str) -> bool {
    let mut in_tag: Option<String> = None;
    for line in config.lines() {
        let trimmed = line.trim();
        if let Some(tag) = &in_tag {
            if trimmed.eq_ignore_ascii_case(&format!("</{tag}>")) {
                in_tag = None;
            }
            continue;
        }
        if let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
            let lower = inner.to_ascii_lowercase();
            if OVPN_OPAQUE_TAGS.contains(&lower.as_str()) {
                in_tag = Some(lower);
                continue;
            }
        }
        let words = tokenize_ovpn_line(line);
        if words
            .first()
            .is_some_and(|w| w.trim_start_matches('-').eq_ignore_ascii_case("auth-user-pass"))
        {
            return true;
        }
    }
    false
}

/// Sanitizes an OpenVPN config: rejects dangerous execution/file directives,
/// strips hooks/privilege lines that Rusty manages itself, and optionally
/// rewrites `auth-user-pass` to `auth-user-pass auth.txt`.
pub fn sanitize_ovpn(config: &str, with_auth_file: bool) -> Result<String, String> {
    let mut out = String::with_capacity(config.len());
    let mut in_tag: Option<String> = None;
    for line in config.lines() {
        let trimmed = line.trim();
        if let Some(tag) = &in_tag {
            out.push_str(line);
            out.push('\n');
            if trimmed.eq_ignore_ascii_case(&format!("</{tag}>")) {
                in_tag = None;
            }
            continue;
        }
        if let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
            let lower = inner.to_ascii_lowercase();
            if OVPN_OPAQUE_TAGS.contains(&lower.as_str()) {
                in_tag = Some(lower);
                out.push_str(line);
                out.push('\n');
                continue;
            }
            if lower == "connection" || lower == "/connection" {
                out.push_str(line);
                out.push('\n');
                continue;
            }
        }
        let words = tokenize_ovpn_line(line);
        let Some(first) = words.first() else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        let directive = first.trim_start_matches('-').to_ascii_lowercase();
        if FORBIDDEN_OVPN_DIRECTIVES.contains(&directive.as_str()) {
            return Err(format!(
                "la configuración OpenVPN contiene una directiva no permitida por seguridad: {directive}"
            ));
        }
        if matches!(directive.as_str(), "crl-verify" | "pkcs12") && words.get(1).is_some_and(|a| a != "[inline]") {
            return Err(format!(
                "la directiva `{directive}` con un archivo externo no está permitida: vuelve a importar el .ovpn desde su carpeta"
            ));
        }
        if STRIPPED_OVPN_DIRECTIVES.contains(&directive.as_str()) {
            continue;
        }
        if directive == "auth-user-pass" {
            if with_auth_file {
                out.push_str("auth-user-pass auth.txt\n");
            } else {
                out.push_str("auth-user-pass\n");
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    Ok(out)
}

/// The `vpn` object of a `gw_up` request for an OpenVPN configuration.
pub fn openvpn_request(config: &str, user: &str, password: &str) -> Result<Value, String> {
    one_line("el usuario", user)?;
    one_line("la contraseña", password)?;
    if !ovpn_needs_password(config) {
        let clean = sanitize_ovpn(config, false)?;
        return Ok(json!({ "type": "openvpn", "config": clean }));
    }
    if user.is_empty() {
        return Err("el servidor OpenVPN pide usuario y contraseña: escríbelos en el gateway".into());
    }
    let clean = sanitize_ovpn(config, true)?;
    Ok(json!({
        "type": "openvpn",
        "config": clean,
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
    if v.contains(['\n', '\r', '\0']) {
        Err(format!("{what} no puede tener saltos de línea ni caracteres nulos"))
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

/// Turns an openconnect request into a single sign-on one (Cisco SAML in
/// the Mac's browser, see [`crate::saml`]): no password goes to the VM.
pub fn openconnect_saml(mut req: Value) -> Result<Value, String> {
    if req["protocol"] != "anyconnect" {
        return Err("el inicio de sesión SAML en el navegador solo está disponible para Cisco AnyConnect".into());
    }
    if let Some(o) = req.as_object_mut() {
        o.remove("password");
        o.insert("saml".into(), Value::Bool(true));
    }
    Ok(req)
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
    let mut certs: Vec<String> = Vec::new();
    for raw in trusted_cert
        .split([',', ' ', '\n', '\r', '\t'])
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        if !raw.chars().all(|ch| ch.is_ascii_hexdigit() || ch == ':') {
            return Err(format!("huella de certificado no válida: {raw}"));
        }
        let hex: String = raw.chars().filter(|&ch| ch != ':').collect();
        if hex.len() != 64 {
            return Err(format!(
                "la huella SHA-256 debe tener 64 dígitos hexadecimales (tiene {}): {raw}",
                hex.len()
            ));
        }
        certs.push(hex.to_ascii_lowercase());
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

/// Splits a PEM bundle into individual `-----BEGIN CERTIFICATE-----…-----END CERTIFICATE-----`
/// blocks so strongSwan loads every root and intermediate CA in `x509ca/`.
fn split_pem_certs(pem: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut inside = false;
    for line in pem.lines() {
        if line.contains("-----BEGIN CERTIFICATE-----") {
            inside = true;
            cur.clear();
        }
        if inside {
            cur.push_str(line);
            cur.push('\n');
        }
        if inside && line.contains("-----END CERTIFICATE-----") {
            inside = false;
            out.push(std::mem::take(&mut cur));
        }
    }
    out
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
            one_line("la contraseña", password)?;
            // Passwords starting with `0x` or `0s` are parsed by swanctl as hex/base64
            // unless explicitly encoded as `0s<base64>`.
            let secret = if password.starts_with("0x") || password.starts_with("0s") {
                format!("0s{}", b64(password.as_bytes()))
            } else {
                swan_str("la contraseña", password)?
            };
            (
                format!("      auth = eap\n      eap_id = {user}\n"),
                format!("  eap-rusty {{\n    id = {user}\n    secret = {secret}\n  }}\n"),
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
        let certs = split_pem_certs(ca);
        if certs.is_empty() {
            return Err("la CA no es un certificado PEM".into());
        }
        if certs.len() == 1 {
            files.insert("x509ca/ca.pem".into(), b64(certs[0].as_bytes()).into());
        } else {
            for (i, cert) in certs.iter().enumerate() {
                files.insert(format!("x509ca/ca-{i}.pem"), b64(cert.as_bytes()).into());
            }
        }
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

/// Ensures every `[Peer]` in a WireGuard config has a `PersistentKeepalive`
/// (default 25 s) so handshakes start immediately and stay alive across NAT,
/// and strips `FwMark` which could conflict with the VM's kill-switch mark.
fn normalize_wireguard(config: &str) -> String {
    let mut out = String::with_capacity(config.len() + 32);
    let mut section = String::new();
    let mut peer_has_keepalive = false;
    for raw in config.lines() {
        let code = raw.split('#').next().unwrap_or("").trim();
        if code.starts_with('[') && code.ends_with(']') {
            if section == "peer" && !peer_has_keepalive {
                out.push_str("PersistentKeepalive = 25\n");
            }
            section = code.trim_matches(|c| c == '[' || c == ']').trim().to_ascii_lowercase();
            peer_has_keepalive = false;
            out.push_str(raw);
            out.push('\n');
            continue;
        }
        if let Some((k, v)) = code.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            if section == "interface" && key == "fwmark" {
                continue;
            }
            if section == "peer" && key == "persistentkeepalive" {
                if v.trim().parse::<u16>().is_ok_and(|n| n > 0) {
                    peer_has_keepalive = true;
                } else {
                    continue;
                }
            }
        }
        out.push_str(raw);
        out.push('\n');
    }
    if section == "peer" && !peer_has_keepalive {
        out.push_str("PersistentKeepalive = 25\n");
    }
    out
}

pub fn wireguard_request(config: &str) -> Value {
    json!({ "type": "wireguard", "config": normalize_wireguard(config) })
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
        std::fs::write(dir.join("evil.crt"), "AAA\n</ca>\nplugin /tmp/x.so\n").unwrap();
        let ovpn = "client\nremote vpn.example.com 1194\nca \"ca.crt\"\ntls-auth ta.key 1\nauth-user-pass pass.txt\n<cert>\nX\n</cert>\n";
        let (out, creds) = inline_ovpn(ovpn, Some(&dir)).unwrap();
        assert_eq!(
            out,
            "client\nremote vpn.example.com 1194\n<ca>\n-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----\n</ca>\n\
             <tls-auth>\nKEY\n</tls-auth>\nkey-direction 1\nauth-user-pass\n<cert>\nX\n</cert>\n"
        );
        assert_eq!(creds, Some(("ana".into(), "secreto".into())));
        assert!(inline_ovpn("ca nope.crt\n", Some(&dir)).unwrap_err().contains("nope.crt"));
        // Reject path traversal, absolute paths, clipboard external files, and tag escape.
        assert!(inline_ovpn("ca /etc/passwd\n", Some(&dir)).is_err());
        assert!(inline_ovpn("ca ../secret.key\n", Some(&dir)).is_err());
        assert!(inline_ovpn("ca ca.crt\n", None).is_err());
        assert!(inline_ovpn("ca evil.crt\n", Some(&dir)).is_err());
        // A binary PKCS#12 bundle goes inline in base64, and then passes the sanitizer.
        std::fs::write(dir.join("client.p12"), [0u8, 1, 2, 0xff]).unwrap();
        let (out, _) = inline_ovpn("remote a 1\npkcs12 client.p12\n", Some(&dir)).unwrap();
        assert_eq!(out, "remote a 1\n<pkcs12>\nAAEC/w==\n</pkcs12>\n");
        assert!(sanitize_ovpn(&out, false).is_ok());
        assert!(sanitize_ovpn("pkcs12 client.p12\n", false).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn openvpn_password_and_sanitization() {
        let r = openvpn_request(
            "remote a 1\nuser nobody\nscript-security 2\nup /etc/openvpn/up\nsetenv FORWARD_COMPATIBLE 1\n\
             setenv-safe UV_X y\nstatus st.log\nauth-user-pass\n",
            "ana",
            "x",
        )
        .unwrap();
        assert_eq!(r["config"], "remote a 1\nauth-user-pass auth.txt\n");
        assert_eq!(r["files"]["auth.txt"], "ana\nx\n");
        assert!(openvpn_request("remote a 1\nauth-user-pass\n", "", "").is_err());
        assert!(openvpn_request("remote a 1\nplugin /tmp/evil.so\n", "", "").is_err());
        assert!(openvpn_request("remote a 1\n--tls-verify /bin/sh\n", "", "").is_err());
        assert!(openvpn_request("remote a 1\nauth-user-pass\n", "ana\npw", "x").is_err());
        let r = openvpn_request("remote a 1\n", "", "").unwrap();
        assert!(r.get("files").is_none());
    }

    #[test]
    fn openconnect_and_forti_requests() {
        let r = openconnect_request("gp", " vpn.example ", "ana", "pw", "").unwrap();
        assert_eq!(r["server"], "vpn.example");
        assert_eq!(r["protocol"], "gp");
        let sso = openconnect_saml(openconnect_request("anyconnect", "vpn", "ana", "pw", "").unwrap()).unwrap();
        assert_eq!(sso["saml"], true);
        assert!(sso.get("password").is_none());
        assert!(openconnect_saml(openconnect_request("gp", "vpn", "", "", "").unwrap()).is_err());
        assert!(openconnect_request("ssh", "vpn", "", "", "").is_err());
        assert!(openconnect_request("gp", "", "", "", "").is_err());
        assert!(openconnect_request("gp", "vpn", "ana\n--script=x", "", "").is_err());
        let h1 = "ab".repeat(32);
        let h2_colon = vec!["EF"; 32].join(":");
        let r = openfortivpn_request("fw:10443", "ana", "pw", &format!("{h1}, {h2_colon}")).unwrap();
        assert_eq!(r["trusted_cert"], json!([h1, "ef".repeat(32)]));
        assert!(openfortivpn_request("fw", "", "", "zz").is_err());
        assert!(openfortivpn_request("fw", "", "", "ab12cd").is_err());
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
        // Passwords starting with 0x or 0s must be base64-encoded so swanctl treats them literally.
        let r0x = ipsec_request(
            "vpn.example",
            "",
            &IpsecAuth::Eap {
                user: "bob",
                password: "0xdeadbeef",
            },
            None,
        )
        .unwrap();
        assert!(r0x["config"].as_str().unwrap().contains("secret = 0s"));
        let bundle = "-----BEGIN CERTIFICATE-----\nA\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\nB\n-----END CERTIFICATE-----\n";
        let r = ipsec_request(
            "1.2.3.4",
            "vpn.corp",
            &IpsecAuth::Certificate {
                id: "ana@corp",
                p12: b"P12",
                password: "x",
            },
            Some(bundle),
        )
        .unwrap();
        let c = r["config"].as_str().unwrap();
        assert!(c.contains("auth = pubkey\n      id = \"ana@corp\""));
        assert!(c.contains("file = client.p12"));
        assert_eq!(r["files"]["pkcs12/client.p12"], "UDEy");
        assert!(r["files"]["x509ca/ca-0.pem"].is_string());
        assert!(r["files"]["x509ca/ca-1.pem"].is_string());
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
