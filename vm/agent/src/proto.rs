//! Control protocol between the host (`rusty-vmm`) and the agent.
//!
//! One JSON object per line in each direction. Every request gets exactly one
//! reply line, `{"ok":true,…}` or `{"ok":false,"error":"…"}`. After a
//! successful `connect` reply the connection stops being line based and
//! becomes a raw byte pipe to the requested host, so the host opens one
//! control connection per proxied TCP connection.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Ping,
    /// Set the guest clock (no RTC in the VM); milliseconds since the epoch.
    SetTime {
        unix_ms: u64,
    },
    GwUp {
        id: String,
        vpn: Vpn,
    },
    GwDown {
        id: String,
    },
    GwList,
    GwLog {
        id: String,
    },
    /// Open a TCP connection from inside gateway `gw`; on success the control
    /// connection turns into a raw pipe.
    Connect {
        gw: String,
        host: String,
        port: u16,
    },
    /// Diagnostics: run a command in the root namespace and return its output.
    Exec {
        argv: Vec<String>,
    },
    Poweroff,
}

/// How a gateway reaches its private network.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Vpn {
    /// A wg-quick style configuration (`[Interface]` + `[Peer]`).
    Wireguard { config: String },
    /// An OpenVPN client configuration; `files` are written next to it
    /// (certificates, `auth-user-pass` files…), keyed by file name.
    Openvpn {
        config: String,
        #[serde(default)]
        files: BTreeMap<String, String>,
    },
    /// Any other client, run inside the gateway's namespaces.
    Command { argv: Vec<String> },
    /// No tunnel and no kill switch: traffic leaves through the VM uplink.
    /// Only meant for tests.
    None,
}

impl Vpn {
    pub fn kind(&self) -> &'static str {
        match self {
            Vpn::Wireguard { .. } => "wireguard",
            Vpn::Openvpn { .. } => "openvpn",
            Vpn::Command { .. } => "command",
            Vpn::None => "none",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct GatewayInfo {
    pub id: String,
    pub index: u32,
    pub vpn: &'static str,
    /// `up`, `starting` or `down` (the VPN client exited).
    pub state: String,
    pub dns: Vec<String>,
}

pub fn ok(extra: serde_json::Value) -> String {
    let mut v = serde_json::json!({ "ok": true });
    if let (Some(obj), serde_json::Value::Object(more)) = (v.as_object_mut(), extra) {
        obj.extend(more);
    }
    v.to_string()
}

pub fn err(msg: impl std::fmt::Display) -> String {
    serde_json::json!({ "ok": false, "error": msg.to_string() }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_requests() {
        let r: Request = serde_json::from_str(r#"{"op":"connect","gw":"a","host":"x.y","port":22}"#).unwrap();
        assert!(matches!(r, Request::Connect { port: 22, .. }));
        let r: Request =
            serde_json::from_str(r#"{"op":"gw_up","id":"a","vpn":{"type":"wireguard","config":"[Interface]"}}"#)
                .unwrap();
        assert!(matches!(
            r,
            Request::GwUp {
                vpn: Vpn::Wireguard { .. },
                ..
            }
        ));
        let r: Request =
            serde_json::from_str(r#"{"op":"gw_up","id":"b","vpn":{"type":"openvpn","config":"c"}}"#).unwrap();
        assert!(matches!(
            r,
            Request::GwUp {
                vpn: Vpn::Openvpn { .. },
                ..
            }
        ));
        assert!(serde_json::from_str::<Request>(r#"{"op":"nope"}"#).is_err());
    }

    #[test]
    fn replies() {
        assert_eq!(ok(serde_json::json!({})), r#"{"ok":true}"#);
        assert_eq!(ok(serde_json::json!({"n":1})), r#"{"n":1,"ok":true}"#);
        assert_eq!(err("x"), r#"{"error":"x","ok":false}"#);
    }
}
