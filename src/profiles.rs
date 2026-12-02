//! Connection profiles and groups, stored in ~/.config/rusty/profiles.toml.
//! Four kinds, like Tabby: local shell, SSH, Telnet and serial port.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ssh::{AuthMethod, SshTarget};
use crate::ssh_config::{SshConfig, expand_tilde};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Store {
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Group {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Wait for text / type a reply, after connecting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub login_script: Vec<crate::script::Step>,
    #[serde(flatten)]
    pub kind: ProfileKind,
}

fn is_empty(s: &str) -> bool {
    s.is_empty()
}
fn default_ssh_port() -> u16 {
    22
}
fn default_telnet_port() -> u16 {
    23
}
fn default_baud() -> u32 {
    115_200
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ProfileKind {
    Local {
        /// Empty = the user's login shell.
        #[serde(default, skip_serializing_if = "is_empty")]
        shell: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "is_empty")]
        cwd: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        env: BTreeMap<String, String>,
    },
    Ssh {
        host: String,
        #[serde(default = "default_ssh_port")]
        port: u16,
        #[serde(default, skip_serializing_if = "is_empty")]
        user: String,
        #[serde(default)]
        auth: AuthMethod,
        #[serde(default, skip_serializing_if = "is_empty")]
        identity_file: String,
        #[serde(default, skip_serializing_if = "is_empty")]
        proxy_jump: String,
        /// Remember the password in the macOS Keychain.
        #[serde(default)]
        save_password: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        forwards: Vec<crate::forward::Forward>,
        #[serde(default)]
        agent_forward: bool,
        #[serde(default)]
        x11: bool,
        #[serde(default)]
        proxy: crate::proxy::Proxy,
    },
    Telnet {
        host: String,
        #[serde(default = "default_telnet_port")]
        port: u16,
    },
    Serial {
        device: String,
        #[serde(default = "default_baud")]
        baud: u32,
    },
    Vnc {
        host: String,
        #[serde(default = "default_vnc_port")]
        port: u16,
        /// macOS user for Apple Remote Desktop (Screen Sharing); empty = VNC password.
        #[serde(default, skip_serializing_if = "is_empty")]
        user: String,
        #[serde(default)]
        save_password: bool,
    },
    Rdp {
        host: String,
        #[serde(default = "default_rdp_port")]
        port: u16,
        #[serde(default, skip_serializing_if = "is_empty")]
        user: String,
        #[serde(default, skip_serializing_if = "is_empty")]
        domain: String,
        #[serde(default)]
        save_password: bool,
    },
}

fn default_vnc_port() -> u16 {
    5900
}
fn default_rdp_port() -> u16 {
    3389
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KindTag {
    Local,
    Ssh,
    Telnet,
    Serial,
    Vnc,
    Rdp,
}

impl KindTag {
    pub const ALL: [KindTag; 6] = [
        KindTag::Local,
        KindTag::Ssh,
        KindTag::Telnet,
        KindTag::Serial,
        KindTag::Rdp,
        KindTag::Vnc,
    ];

    pub fn label(self) -> &'static str {
        match self {
            KindTag::Local => "Local",
            KindTag::Ssh => "SSH",
            KindTag::Telnet => "Telnet",
            KindTag::Serial => "Serie",
            KindTag::Vnc => "VNC",
            KindTag::Rdp => "RDP",
        }
    }
}

impl ProfileKind {
    pub fn tag(&self) -> KindTag {
        match self {
            ProfileKind::Local { .. } => KindTag::Local,
            ProfileKind::Ssh { .. } => KindTag::Ssh,
            ProfileKind::Telnet { .. } => KindTag::Telnet,
            ProfileKind::Serial { .. } => KindTag::Serial,
            ProfileKind::Vnc { .. } => KindTag::Vnc,
            ProfileKind::Rdp { .. } => KindTag::Rdp,
        }
    }
}

/// Named colors for profiles (mapped to the theme's ANSI palette).
pub const COLORS: [&str; 7] = ["red", "green", "yellow", "blue", "magenta", "cyan", "white"];

/// Options for a local shell.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalOpts {
    pub shell: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

/// How to start a terminal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Launch {
    Local(LocalOpts),
    Ssh(SshTarget),
    Telnet { host: String, port: u16 },
    Serial { device: String, baud: u32 },
    Vnc(crate::vnc_client::VncTarget),
    Rdp(crate::rdp_client::RdpTarget),
}

impl Launch {
    pub fn local() -> Self {
        Launch::Local(LocalOpts::default())
    }

    pub fn tag(&self) -> KindTag {
        match self {
            Launch::Local(_) => KindTag::Local,
            Launch::Ssh(_) => KindTag::Ssh,
            Launch::Telnet { .. } => KindTag::Telnet,
            Launch::Serial { .. } => KindTag::Serial,
            Launch::Vnc(_) => KindTag::Vnc,
            Launch::Rdp(_) => KindTag::Rdp,
        }
    }

    pub fn default_title(&self) -> String {
        match self {
            Launch::Local(o) => o
                .shell
                .as_deref()
                .and_then(|s| s.rsplit('/').next())
                .map(String::from)
                .or_else(|| {
                    std::env::var("SHELL")
                        .ok()
                        .and_then(|s| s.rsplit('/').next().map(String::from))
                })
                .unwrap_or_else(|| "shell".into()),
            Launch::Ssh(t) => t.label(),
            Launch::Telnet { host, port } => format!("telnet {host}:{port}"),
            Launch::Serial { device, .. } => device.trim_start_matches("/dev/").to_string(),
            Launch::Vnc(t) => t.label(),
            Launch::Rdp(t) => t.label(),
        }
    }
}

impl Profile {
    pub fn subtitle(&self) -> String {
        match &self.kind {
            ProfileKind::Local { shell, cwd, .. } => {
                let sh = if shell.is_empty() {
                    "shell por defecto".to_string()
                } else {
                    shell.clone()
                };
                if cwd.is_empty() { sh } else { format!("{sh} · {cwd}") }
            }
            ProfileKind::Ssh { host, port, user, .. } => {
                let u = if user.is_empty() {
                    String::new()
                } else {
                    format!("{user}@")
                };
                let p = if *port == 22 { String::new() } else { format!(":{port}") };
                format!("{u}{host}{p}")
            }
            ProfileKind::Telnet { host, port } => format!("telnet {host}:{port}"),
            ProfileKind::Serial { device, baud } => format!("{device} · {baud}"),
            ProfileKind::Vnc { host, port, user, .. } => {
                let u = if user.is_empty() {
                    String::new()
                } else {
                    format!("{user}@")
                };
                format!(
                    "vnc {u}{host}{}",
                    if *port == 5900 {
                        String::new()
                    } else {
                        format!(":{port}")
                    }
                )
            }
            ProfileKind::Rdp { host, port, user, .. } => {
                let u = if user.is_empty() {
                    String::new()
                } else {
                    format!("{user}@")
                };
                format!(
                    "rdp {u}{host}{}",
                    if *port == 3389 {
                        String::new()
                    } else {
                        format!(":{port}")
                    }
                )
            }
        }
    }

    pub fn launch(&self, ssh: &SshConfig) -> Launch {
        match &self.kind {
            ProfileKind::Local { shell, args, cwd, env } => Launch::Local(LocalOpts {
                shell: (!shell.trim().is_empty()).then(|| expand_tilde(shell.trim()).to_string_lossy().to_string()),
                args: args.clone(),
                cwd: (!cwd.trim().is_empty()).then(|| expand_tilde(cwd.trim())),
                env: env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            }),
            ProfileKind::Ssh {
                host,
                port,
                user,
                auth,
                identity_file,
                proxy_jump,
                save_password,
                forwards,
                agent_forward,
                x11,
                proxy,
            } => {
                let mut t = SshTarget::resolve(host, ssh);
                t.alias = Some(self.name.clone());
                if !user.is_empty() {
                    t.user = user.clone();
                }
                if *port != 22 || t.port == 0 {
                    t.port = *port;
                }
                if !identity_file.is_empty() {
                    t.identity_files.insert(0, expand_tilde(identity_file));
                }
                if !proxy_jump.is_empty() {
                    t.proxy_jump = Some(proxy_jump.clone());
                }
                t.auth = *auth;
                t.keychain_id = save_password.then(|| self.id.clone());
                // Profile forwards come on top of ~/.ssh/config ones.
                t.forwards.extend(forwards.iter().cloned());
                t.agent_forward |= *agent_forward;
                t.x11 |= *x11;
                if proxy.kind != crate::proxy::ProxyKind::None {
                    t.proxy = proxy.clone();
                }
                Launch::Ssh(t)
            }
            ProfileKind::Telnet { host, port } => Launch::Telnet {
                host: host.clone(),
                port: *port,
            },
            ProfileKind::Serial { device, baud } => Launch::Serial {
                device: device.clone(),
                baud: *baud,
            },
            ProfileKind::Vnc {
                host,
                port,
                user,
                save_password,
            } => Launch::Vnc(crate::vnc_client::VncTarget {
                host: host.clone(),
                port: *port,
                user: user.clone(),
                keychain_id: save_password.then(|| self.id.clone()),
                name: Some(self.name.clone()),
            }),
            ProfileKind::Rdp {
                host,
                port,
                user,
                domain,
                save_password,
            } => Launch::Rdp(crate::rdp_client::RdpTarget {
                host: host.clone(),
                port: *port,
                user: user.clone(),
                domain: domain.clone(),
                keychain_id: save_password.then(|| self.id.clone()),
                name: Some(self.name.clone()),
            }),
        }
    }
}

pub fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{prefix}{:x}{:x}", t.as_millis(), N.fetch_add(1, Ordering::Relaxed))
}

/// Atomically write a config file with private (`0o600`) permissions and `sync_all()`.
pub(crate) fn atomic_write_private(path: &std::path::Path, content: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = path.with_extension(format!("tmp-{}", new_id("w")));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    use std::io::Write;
    if let Err(e) = f.write_all(content.as_bytes()).and_then(|()| f.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    drop(f);
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

pub fn path() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".config/rusty/profiles.toml")
}

impl Store {
    /// Load profiles.toml; on first run (NotFound only), import hosts from the old config.toml.
    pub fn load() -> Result<Store, String> {
        match std::fs::read_to_string(path()) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("profiles.toml: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let store = Store::import_legacy();
                if !store.profiles.is_empty() {
                    let _ = store.save();
                }
                Ok(store)
            }
            Err(e) => Err(format!("profiles.toml: {e}")),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let p = path();
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        atomic_write_private(&p, &text)
    }

    fn import_legacy() -> Store {
        let mut store = Store::default();
        let Ok(cfg) = crate::config::load() else { return store };
        for h in cfg.hosts {
            let group = h.group.as_ref().map(|g| store.group_id_for(g));
            store.profiles.push(Profile {
                id: new_id("p"),
                name: h.name,
                group,
                color: None,
                login_script: Vec::new(),
                kind: ProfileKind::Ssh {
                    host: h.host,
                    port: h.port.unwrap_or(22),
                    user: h.user.unwrap_or_default(),
                    auth: AuthMethod::Auto,
                    identity_file: h.identity_file.unwrap_or_default(),
                    proxy_jump: h.proxy_jump.unwrap_or_default(),
                    save_password: false,
                    forwards: Vec::new(),
                    agent_forward: false,
                    x11: false,
                    proxy: Default::default(),
                },
            });
        }
        store
    }

    /// Id of the group with this name, creating it if needed.
    pub fn group_id_for(&mut self, name: &str) -> String {
        if let Some(g) = self.groups.iter().find(|g| g.name == name) {
            return g.id.clone();
        }
        let id = new_id("g");
        self.groups.push(Group {
            id: id.clone(),
            name: name.to_string(),
        });
        id
    }

    pub fn upsert(&mut self, p: Profile) {
        match self.profiles.iter_mut().find(|x| x.id == p.id) {
            Some(x) => *x = p,
            None => self.profiles.push(p),
        }
    }

    pub fn remove_profile(&mut self, id: &str) {
        self.profiles.retain(|p| p.id != id);
        crate::keychain::forget(id);
    }

    /// Delete a group; its profiles become ungrouped.
    pub fn remove_group(&mut self, id: &str) {
        self.groups.retain(|g| g.id != id);
        for p in &mut self.profiles {
            if p.group.as_deref() == Some(id) {
                p.group = None;
            }
        }
    }
}

/// Serial devices present right now (macOS call-out devices).
pub fn serial_devices() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("cu.") && !n.contains("Bluetooth-Incoming") && n != "cu.debug-console")
        .map(|n| format!("/dev/{n}"))
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_kinds() {
        let mut s = Store::default();
        let g = s.group_id_for("Producción");
        s.profiles = vec![
            Profile {
                id: "a".into(),
                name: "zsh login".into(),
                group: None,
                color: Some("blue".into()),
                login_script: Vec::new(),
                kind: ProfileKind::Local {
                    shell: "/bin/zsh".into(),
                    args: vec!["-l".into()],
                    cwd: "~/src".into(),
                    env: BTreeMap::from([("FOO".into(), "1".into())]),
                },
            },
            Profile {
                id: "b".into(),
                name: "Web ñ".into(),
                group: Some(g.clone()),
                color: None,
                login_script: vec![crate::script::Step {
                    expect: "/\\$ $/".into(),
                    send: "sudo -i".into(),
                }],
                kind: ProfileKind::Ssh {
                    host: "web1".into(),
                    port: 2222,
                    user: "deploy".into(),
                    auth: AuthMethod::Password,
                    identity_file: String::new(),
                    proxy_jump: "bastion".into(),
                    save_password: true,
                    forwards: vec![crate::forward::Forward {
                        kind: crate::forward::ForwardKind::Dynamic,
                        spec: "1080".into(),
                    }],
                    agent_forward: true,
                    x11: true,
                    proxy: crate::proxy::Proxy {
                        kind: crate::proxy::ProxyKind::Http,
                        value: "p:3128".into(),
                    },
                },
            },
            Profile {
                id: "c".into(),
                name: "Router".into(),
                group: Some(g),
                color: None,
                login_script: Vec::new(),
                kind: ProfileKind::Telnet {
                    host: "192.168.1.1".into(),
                    port: 23,
                },
            },
            Profile {
                id: "d".into(),
                name: "Arduino".into(),
                group: None,
                color: None,
                login_script: Vec::new(),
                kind: ProfileKind::Serial {
                    device: "/dev/cu.usbmodem1".into(),
                    baud: 9600,
                },
            },
        ];
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Store = toml::from_str(&text).unwrap();
        assert_eq!(back, s, "{text}");
    }

    #[test]
    fn defaults_when_missing() {
        let s: Store = toml::from_str(
            r#"
[[profiles]]
id = "x"
name = "min"
type = "ssh"
host = "h"
"#,
        )
        .unwrap();
        match &s.profiles[0].kind {
            ProfileKind::Ssh { port, auth, .. } => assert_eq!((*port, *auth), (22, AuthMethod::Auto)),
            k => panic!("{k:?}"),
        }
    }

    #[test]
    fn remove_group_ungroups_profiles() {
        let mut s = Store::default();
        let g = s.group_id_for("Lab");
        s.profiles.push(Profile {
            id: "p".into(),
            name: "x".into(),
            group: Some(g.clone()),
            color: None,
            login_script: Vec::new(),
            kind: ProfileKind::Telnet {
                host: "h".into(),
                port: 23,
            },
        });
        s.remove_group(&g);
        assert!(s.groups.is_empty());
        assert_eq!(s.profiles[0].group, None);
    }

    #[test]
    fn ssh_profile_to_target() {
        let p = Profile {
            id: "pid".into(),
            name: "Web".into(),
            group: None,
            color: None,
            login_script: Vec::new(),
            kind: ProfileKind::Ssh {
                host: "10.0.0.5".into(),
                port: 2200,
                user: "ana".into(),
                auth: AuthMethod::Key,
                identity_file: "/k".into(),
                proxy_jump: String::new(),
                save_password: true,
                forwards: Vec::new(),
                agent_forward: false,
                x11: false,
                proxy: Default::default(),
            },
        };
        let Launch::Ssh(t) = p.launch(&SshConfig::default()) else {
            panic!()
        };
        assert_eq!((t.host.as_str(), t.port, t.user.as_str()), ("10.0.0.5", 2200, "ana"));
        assert_eq!(t.identity_files[0], PathBuf::from("/k"));
        assert_eq!(t.keychain_id.as_deref(), Some("pid"));
        assert_eq!(t.label(), "Web");
    }
}
