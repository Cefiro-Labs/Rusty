//! Per-profile terminal options shared by local, SSH, Telnet and serial
//! tabs: theme, font, session log, Backspace key, highlighted words,
//! scrollback and bell.

use std::io::Write;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What the bell (BEL, `\a`) does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bell {
    #[default]
    Off,
    Sound,
    Visual,
}

impl Bell {
    pub const ALL: [Bell; 3] = [Bell::Off, Bell::Sound, Bell::Visual];
    pub fn label(self) -> &'static str {
        match self {
            Bell::Off => tr!("Nothing"),
            Bell::Sound => tr!("Sound"),
            Bell::Visual => tr!("Flash"),
        }
    }
}

/// Font sizes offered in the editor (0 = the app's setting).
pub const FONT_SIZES: [f32; 8] = [0.0, 11.0, 12.0, 13.0, 14.0, 16.0, 18.0, 22.0];
/// Scrollback sizes offered in the editor (0 = the app's setting).
pub const SCROLLBACKS: [usize; 5] = [0, 1_000, 10_000, 50_000, 100_000];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TermOptions {
    /// Theme name; empty = the app's theme.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub theme: String,
    /// Font family; empty = the app's font.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub font_family: String,
    /// Font size in points; 0 = the app's size.
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub font_size: f32,
    /// Lines kept above the screen; 0 = the app's setting.
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub scrollback: usize,
    /// Save everything shown to a text file.
    #[serde(skip_serializing_if = "is_false")]
    pub log: bool,
    /// Folder for the logs; empty = ~/Documents/Cefiro Terminal/Registros.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub log_dir: String,
    /// Backspace sends ^H (0x08) instead of DEL (0x7f).
    #[serde(skip_serializing_if = "is_false")]
    pub backspace_ctrl_h: bool,
    /// Words to colour wherever they appear.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub highlights: Vec<String>,
    #[serde(skip_serializing_if = "is_default_bell")]
    pub bell: Bell,
}

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}
fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}
fn is_default_bell(b: &Bell) -> bool {
    *b == Bell::Off
}

impl TermOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The theme to draw with: the profile's, else the app's.
    pub fn theme(&self) -> &'static crate::theme::Theme {
        if self.theme.is_empty() {
            return crate::theme::theme();
        }
        crate::theme::THEMES
            .iter()
            .find(|t| t.name == self.theme)
            .unwrap_or_else(crate::theme::theme)
    }

    /// Font family and size, with the app's settings filling the gaps.
    pub fn font(&self, st: &crate::settings::Settings) -> (String, f32) {
        let family = if self.font_family.trim().is_empty() {
            &st.font_family
        } else {
            self.font_family.trim()
        };
        let size = if self.font_size > 0.0 {
            self.font_size
        } else {
            st.font_size
        };
        (crate::settings::resolved_font_family(family), size)
    }

    pub fn scrollback_or(&self, app: usize) -> usize {
        if self.scrollback > 0 { self.scrollback } else { app }
    }

    pub fn log_folder(&self) -> PathBuf {
        let d = self.log_dir.trim();
        if !d.is_empty() {
            return crate::ssh_config::expand_tilde(d);
        }
        dirs::document_dir()
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default())
            .join("Cefiro Terminal")
            .join("Registros")
    }

    /// One regex for all the highlighted words (literal text, any case).
    pub fn highlight_pattern(&self) -> Option<String> {
        let words: Vec<String> = self
            .highlights
            .iter()
            .map(|w| w.trim())
            .filter(|w| !w.is_empty())
            .map(|w| regex::escape(&w.to_lowercase()))
            .collect();
        (!words.is_empty()).then(|| words.join("|"))
    }
}

/// Words typed in the editor, one per comma.
pub fn parse_words(text: &str) -> Vec<String> {
    text.split(',')
        .map(|w| w.trim().to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Removes escape sequences from terminal output, keeping plain text.
/// Sequences can be cut between two chunks, so it keeps its state.
#[derive(Default)]
pub struct AnsiStripper {
    state: Strip,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Strip {
    #[default]
    Text,
    Esc,
    Csi,
    /// OSC, DCS and the like: until BEL or ESC \.
    Str,
    StrEsc,
}

impl AnsiStripper {
    pub fn feed(&mut self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len());
        for &b in input {
            self.state = match (self.state, b) {
                (Strip::Text, 0x1b) => Strip::Esc,
                (Strip::Text, b'\r') => Strip::Text,
                (Strip::Text, b'\n' | b'\t' | 0x08) => {
                    if b == 0x08 {
                        out.pop();
                    } else {
                        out.push(b);
                    }
                    Strip::Text
                }
                (Strip::Text, b) if b < 0x20 || b == 0x7f => Strip::Text,
                (Strip::Text, b) => {
                    out.push(b);
                    Strip::Text
                }
                (Strip::Esc, b'[') => Strip::Csi,
                (Strip::Esc, b']' | b'P' | b'X' | b'^' | b'_') => Strip::Str,
                // ESC ( B and friends: one more byte.
                (Strip::Esc, b'(' | b')' | b'*' | b'+' | b'#' | b'%') => Strip::Csi,
                (Strip::Esc, _) => Strip::Text,
                (Strip::Csi, 0x40..=0x7e) => Strip::Text,
                (Strip::Csi, _) => Strip::Csi,
                (Strip::Str, 0x07) => Strip::Text,
                (Strip::Str, 0x1b) => Strip::StrEsc,
                (Strip::Str, _) => Strip::Str,
                (Strip::StrEsc, b'\\') => Strip::Text,
                (Strip::StrEsc, _) => Strip::Str,
            };
        }
        out
    }
}

/// A session log on disk.
pub struct SessionLog {
    file: std::fs::File,
    strip: AnsiStripper,
    pub path: PathBuf,
}

impl SessionLog {
    /// A new file named after the tab and the time, in `dir`.
    pub fn create(dir: &std::path::Path, title: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let safe: String = title
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || "-_.@".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let safe = if safe.is_empty() { "sesion".to_string() } else { safe };
        let path = dir.join(format!("{safe}-{}.log", stamp()));
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            file,
            strip: AnsiStripper::default(),
            path,
        })
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let text = self.strip.feed(bytes);
        if !text.is_empty() {
            let _ = self.file.write_all(&text);
        }
    }
}

/// e.g. "2026-12-03_18-05-09" in local time.
fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as libc::time_t;
    // SAFETY: localtime_r fills the struct we own.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// Play the system alert sound, at most a few times a second.
pub fn beep() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if now.saturating_sub(LAST.swap(now, Ordering::Relaxed)) < 300 {
        return;
    }
    let _ = std::process::Command::new("/usr/bin/afplay")
        .arg("/System/Library/Sounds/Tink.aiff")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|mut c| std::thread::spawn(move || c.wait()));
}

/// Show a macOS desktop notification (OSC 9 / OSC 777), rate-limited and safe
/// against AppleScript injection (title and body are passed via argv).
pub fn desktop_notify(title: &str, body: &str) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if now.saturating_sub(LAST.swap(now, Ordering::Relaxed)) < 500 {
        return;
    }
    let clean = |s: &str, max: usize| -> String {
        s.chars()
            .filter(|&c| !c.is_control() || c == ' ')
            .take(max)
            .collect::<String>()
            .trim()
            .to_string()
    };
    let t = clean(title, 120);
    let b = clean(body, 400);
    let (t, b) = match (t.is_empty(), b.is_empty()) {
        (true, true) => return,
        (true, false) => ("Cefiro Terminal".to_string(), b),
        (false, true) => ("Cefiro Terminal".to_string(), t),
        (false, false) => (t, b),
    };
    let _ = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run",
            "--",
            &t,
            &b,
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|mut c| std::thread::spawn(move || c.wait()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_colours_and_titles() {
        let mut s = AnsiStripper::default();
        let a = s.feed(b"\x1b[1;31mhola\x1b[0m \x1b]0;tit");
        let b = s.feed(b"ulo\x07mundo\r\n\x1b(Bfin\x1b[");
        let c = s.feed(b"K ab\x08c");
        assert_eq!(a, b"hola ");
        assert_eq!(b, b"mundo\nfin");
        assert_eq!(c, b" ac");
    }

    #[test]
    fn options_round_trip() {
        let o = TermOptions {
            font_size: 14.0,
            highlights: parse_words("error, Fallo ,,warn"),
            bell: Bell::Visual,
            ..Default::default()
        };
        assert_eq!(o.highlights, ["error", "Fallo", "warn"]);
        assert_eq!(o.highlight_pattern().as_deref(), Some("error|fallo|warn"));
        assert_eq!(TermOptions::default().highlight_pattern(), None);
        let text = toml::to_string(&o).unwrap();
        assert!(!text.contains("theme"), "{text}");
        assert_eq!(toml::from_str::<TermOptions>(&text).unwrap(), o);
        assert!(TermOptions::default().is_default());
        assert_eq!(o.scrollback_or(500), 500);
    }

    #[test]
    fn log_file_gets_plain_text() {
        let dir = std::env::temp_dir().join(format!("cefiro-terminal-log-{}", std::process::id()));
        let mut log = SessionLog::create(&dir, "user@host:22").unwrap();
        log.write(b"\x1b[32m$ \x1b[0mls\r\n");
        let path = log.path.clone();
        drop(log);
        assert!(path.file_name().unwrap().to_string_lossy().starts_with("user@host_22-"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "$ ls\n");
        let _ = std::fs::remove_dir_all(dir);
    }
}
