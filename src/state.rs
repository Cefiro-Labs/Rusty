//! Open windows, tabs and splits, saved to ~/.config/cefiro-terminal/session.toml so
//! they come back on the next launch (or only on the next one, after
//! [`mark_restore_once`]: restarting to install an update).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::profiles::Launch;

/// Maximum per-pane terminal snapshot size persisted to disk (16 MiB).
pub const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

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
        /// Optional snapshot id under `~/.config/cefiro-terminal/snapshots/<id>.bin`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot: Option<String>,
        /// Id of the saved profile the pane was opened from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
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
    dirs::home_dir().map(|h| h.join(".config/cefiro-terminal/session.toml"))
}

/// Marker next to `session.toml`: restore the session on the next launch
/// even if `restore_session` is off.
fn restore_once_path() -> Option<PathBuf> {
    path().map(|p| p.with_file_name("restore-once"))
}

/// Restores the saved session on the next launch only (restarting to
/// install an update brings the tabs back whatever the setting).
pub fn mark_restore_once() {
    if let Some(p) = restore_once_path() {
        let _ = mark_at(&p);
    }
}

/// Whether the next launch was marked to restore the session; removes the
/// mark, so it counts once.
pub fn take_restore_once() -> bool {
    restore_once_path().is_some_and(|p| take_at(&p))
}

fn mark_at(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map(drop)
}

fn take_at(path: &Path) -> bool {
    std::fs::remove_file(path).is_ok()
}

pub fn snapshots_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".config/cefiro-terminal/snapshots"))
}

fn is_valid_snapshot_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn atomic_write_bytes_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    if let Some(dir) = path.parent() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true).mode(0o700);
        b.create(dir)?;
    }
    let tmp = path.with_extension("bin.tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// Persist a binary terminal snapshot under `~/.config/cefiro-terminal/snapshots/<id>.bin`.
pub fn write_snapshot(id: &str, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_SNAPSHOT_BYTES || !is_valid_snapshot_id(id) {
        return None;
    }
    let dir = snapshots_dir()?;
    let file = dir.join(format!("{id}.bin"));
    atomic_write_bytes_private(&file, bytes).ok()?;
    Some(id.to_string())
}

/// Read a previously saved terminal snapshot by id.
pub fn read_snapshot(id: &str) -> Option<Vec<u8>> {
    if !is_valid_snapshot_id(id) {
        return None;
    }
    let file = snapshots_dir()?.join(format!("{id}.bin"));
    let meta = std::fs::metadata(&file).ok()?;
    if meta.len() == 0 || meta.len() as usize > MAX_SNAPSHOT_BYTES {
        return None;
    }
    std::fs::read(&file).ok()
}

/// Remove any snapshot `.bin` files not referenced by `keep`.
pub fn prune_snapshots(keep: &HashSet<String>) {
    let Some(dir) = snapshots_dir() else { return };
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) == Some("bin") {
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if !keep.contains(stem) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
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

    /// Sessions saved before panes knew their profile still load.
    #[test]
    fn old_leaves_have_no_profile() {
        let text = "[state]\n[[state.windows]]\nactive = 0\n[[state.windows.tabs]]\n[state.windows.tabs.root]\n\
                    kind = \"leaf\"\ntitle = \"zsh\"\ncolor = [1, 2, 3]\n\
                    [state.windows.tabs.root.launch]\ntype = \"local\"\n";
        let s: SavedState = codec::from_str(text).unwrap();
        let SavedPane::Leaf { profile, title, .. } = &s.windows[0].tabs[0].root else {
            panic!("not a leaf")
        };
        assert_eq!(title, "zsh");
        assert_eq!(*profile, None);
        // And a pane without a profile writes no `profile` key.
        assert!(!codec::to_string(&s).unwrap().contains("profile"));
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
            snapshot: None,
            profile: None,
        };
        let with_profile = |mut p: SavedPane| {
            if let SavedPane::Leaf { profile, .. } = &mut p {
                *profile = Some("p-web".into());
            }
            p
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
                            a: Box::new(with_profile(leaf(Launch::Ssh(SshTarget {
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
                            })))),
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
        assert!(text.contains("profile = \"p-web\""), "{text}");
        assert_eq!(codec::from_str::<SavedState>(&text), Some(s), "{text}");
    }

    #[test]
    fn restore_once_counts_once() {
        let dir = std::env::temp_dir().join(format!("cefiro-terminal-restore-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let marker = dir.join("cefiro-terminal/restore-once");
        assert!(!take_at(&marker), "no mark yet");
        mark_at(&marker).unwrap();
        mark_at(&marker).unwrap();
        assert!(take_at(&marker));
        assert!(!take_at(&marker), "only once");
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_id_validation_rejects_traversal() {
        assert!(is_valid_snapshot_id("snap-abc_123"));
        assert!(!is_valid_snapshot_id(""));
        assert!(!is_valid_snapshot_id("../etc/passwd"));
        assert!(!is_valid_snapshot_id("a/b"));
        assert!(!is_valid_snapshot_id("a.bin"));
    }
}
