//! Open windows, tabs and splits, saved to ~/.config/rusty/session.toml so
//! they come back on the next launch.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::profiles::Launch;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedState {
    #[serde(default)]
    pub windows: Vec<SavedWindow>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
    /// Where the window was: x, y, width, height (points).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f32; 4]>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maximized: bool,
    #[serde(default = "yes")]
    pub show_sidebar: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    /// Name given by the user (tab rename).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    pub root: SavedPane,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
// Lives only while a session is saved or restored: not worth boxing the leaf.
#[allow(clippy::large_enum_variant)]
pub enum SavedPane {
    Leaf {
        title: String,
        color: [u8; 3],
        launch: Launch,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        script: Vec<crate::script::Step>,
        #[serde(default, skip_serializing_if = "crate::term_options::TermOptions::is_default")]
        terminal: crate::term_options::TermOptions,
    },
    Split {
        /// true = side by side.
        row: bool,
        ratio: f32,
        a: Box<SavedPane>,
        b: Box<SavedPane>,
    },
}

pub fn path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".config/rusty/session.toml"))
}

pub fn load() -> Option<SavedState> {
    let text = std::fs::read_to_string(path()?).ok()?;
    codec::from_str(&text)
}

pub fn save(state: &SavedState) {
    let Some(p) = path() else { return };
    if let Some(text) = codec::to_string(state) {
        let _ = crate::profiles::atomic_write_private(&p, &text);
    }
}

/// TOML needs a table at the top level: the state goes under `state`.
mod codec {
    use serde::{Serialize, de::DeserializeOwned};

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Wrap<T> {
        state: T,
    }

    pub fn to_string<T: Serialize>(v: &T) -> Option<String> {
        toml::to_string(&Wrap { state: v }).ok()
    }

    pub fn from_str<T: DeserializeOwned>(s: &str) -> Option<T> {
        toml::from_str::<Wrap<T>>(s).ok().map(|w| w.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::LocalOpts;
    use crate::ssh::{AuthMethod, SshTarget};

    #[test]
    fn old_sessions_keep_the_sidebar() {
        let s: SavedState = codec::from_str("[state]\n[[state.windows]]\nactive = 0\n").unwrap();
        assert!(s.windows[0].show_sidebar);
        assert_eq!(s.windows[0].bounds, None);
    }

    #[test]
    fn roundtrip() {
        let leaf = |launch| SavedPane::Leaf {
            script: vec![crate::script::Step {
                expect: "$ ".into(),
                send: "cd /srv".into(),
            }],
            title: "t".into(),
            color: [1, 2, 3],
            launch,
            terminal: crate::term_options::TermOptions {
                font_family: "Menlo".into(),
                bell: crate::term_options::Bell::Sound,
                ..Default::default()
            },
        };
        let s = SavedState {
            windows: vec![SavedWindow {
                bounds: Some([10.0, 20.0, 900.0, 600.0]),
                maximized: false,
                show_sidebar: false,
                active: 1,
                tabs: vec![
                    SavedTab {
                        title: Some("Mi pestaña".into()),
                        color: None,
                        root: leaf(Launch::Local(LocalOpts {
                            cwd: Some("/tmp".into()),
                            ..Default::default()
                        })),
                    },
                    SavedTab {
                        title: None,
                        color: Some([9, 9, 9]),
                        root: SavedPane::Split {
                            row: true,
                            ratio: 0.3,
                            a: Box::new(leaf(Launch::Ssh(SshTarget {
                                alias: Some("web".into()),
                                host: "10.0.0.1".into(),
                                port: 22,
                                user: "ana".into(),
                                identity_files: vec![],
                                proxy_jump: None,
                                auth: AuthMethod::Auto,
                                keychain_id: Some("p1".into()),
                                forwards: vec![crate::forward::Forward {
                                    kind: crate::forward::ForwardKind::Local,
                                    spec: "8080:db:5432".into(),
                                }],
                                agent_forward: true,
                                ..Default::default()
                            }))),
                            b: Box::new(leaf(Launch::Serial {
                                device: "/dev/cu.x".into(),
                                baud: 9600,
                                options: Default::default(),
                            })),
                        },
                    },
                ],
            }],
        };
        let text = codec::to_string(&s).unwrap();
        assert_eq!(codec::from_str::<SavedState>(&text), Some(s), "{text}");
    }
}
