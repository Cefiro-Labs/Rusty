//! User settings (~/.config/rusty/settings.toml), applied live.

use std::path::PathBuf;
use std::sync::{LazyLock, RwLock};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CursorKind {
    #[default]
    Block,
    Beam,
    Underline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RightClick {
    #[default]
    Menu,
    Paste,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FontWeightChoice {
    #[default]
    Regular,
    Medium,
}

impl FontWeightChoice {
    pub fn to_gpui(self) -> gpui::FontWeight {
        match self {
            FontWeightChoice::Regular => gpui::FontWeight::NORMAL,
            FontWeightChoice::Medium => gpui::FontWeight::MEDIUM,
        }
    }
}

/// True if Apple's system SF Mono font file exists on this Mac.
pub fn has_sf_mono() -> bool {
    std::path::Path::new("/System/Library/Fonts/SFNSMono.ttf").exists()
}

/// Map friendly display font names (like `"SF Mono"`) to their CoreText family name.
pub fn resolved_font_family(name: &str) -> String {
    if name.eq_ignore_ascii_case("SF Mono") {
        if has_sf_mono() {
            ".SF NS Mono".into()
        } else {
            "Menlo".into()
        }
    } else {
        name.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub font_weight: FontWeightChoice,
    pub cursor: CursorKind,
    /// Window opacity, 0.5..=1.0 (below 1 the window background is blurred).
    pub opacity: f32,
    pub copy_on_select: bool,
    pub right_click: RightClick,
    pub restore_session: bool,
    pub scrollback: usize,
    /// Default local shell path (empty = system login shell from $SHELL).
    pub default_shell: String,
    /// Blend intensity when a gradient theme is active behind terminal text (0.05..=1.0).
    pub gradient_intensity: f32,
    /// Whether to apply each gradient theme's procedural texture effect.
    pub gradient_effect: bool,
    /// Gradient axis direction for gradient themes.
    pub gradient_direction: crate::gradients::Direction,
    /// Ask before closing a tab, window or the app while a connection or a
    /// program (other than the shell) is running in it.
    pub confirm_close: bool,
    /// Option sends Esc+key (Meta) instead of typing symbols like @ # |.
    pub option_as_meta: bool,
    /// Dim the panes without focus when a tab is split.
    pub dim_inactive_panes: bool,
    /// Width of the connections sidebar, in points.
    pub sidebar_width: f32,
    /// Width of the SFTP panel, in points.
    pub sftp_width: f32,
    /// Sidebar folders left collapsed.
    pub collapsed_folders: Vec<String>,
    /// CPUs of the gateway micro-VM.
    pub vm_cpus: usize,
    /// Memory of the gateway micro-VM, in MiB.
    pub vm_memory_mib: u64,
    /// Interface language code (`en`, `es`); empty means English.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub language: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "Rusty".into(),
            font_family: if has_sf_mono() {
                "SF Mono".into()
            } else {
                "Menlo".into()
            },
            font_size: 13.5,
            line_height: 1.4,
            font_weight: FontWeightChoice::Regular,
            cursor: CursorKind::Block,
            opacity: 1.0,
            copy_on_select: false,
            right_click: RightClick::Menu,
            restore_session: true,
            scrollback: 10_000,
            default_shell: String::new(),
            gradient_intensity: 0.30,
            gradient_effect: true,
            gradient_direction: crate::gradients::Direction::Vertical,
            confirm_close: true,
            option_as_meta: false,
            dim_inactive_panes: true,
            sidebar_width: 248.0,
            sftp_width: 360.0,
            collapsed_folders: Vec::new(),
            vm_cpus: 2,
            vm_memory_mib: 512,
            language: String::new(),
        }
    }
}

/// Effective default local shell path: user preference if configured, otherwise `$SHELL`.
pub fn effective_default_shell() -> String {
    let custom = get().default_shell;
    let custom = custom.trim();
    if !custom.is_empty() {
        return crate::ssh_config::expand_tilde(custom).to_string_lossy().to_string();
    }
    system_shell()
}

/// System login shell from `$SHELL`, falling back to `/bin/zsh`.
pub fn system_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/bin/zsh".into())
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Bumped on every change, so views can re-apply cheaply.
pub fn generation() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

static SETTINGS: LazyLock<RwLock<Settings>> = LazyLock::new(|| RwLock::new(Settings::default()));

pub fn path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".config/rusty/settings.toml"))
}

/// Current settings (cheap clone).
pub fn get() -> Settings {
    SETTINGS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn load() {
    let s: Settings = path()
        .and_then(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            match toml::from_str(&text) {
                Ok(s) => Some(s),
                Err(e) => {
                    // Defaults are used, and the next change rewrites the file:
                    // keep the unreadable one so hand edits are not lost.
                    let mut keep = p.clone().into_os_string();
                    keep.push(".invalid");
                    let _ = std::fs::copy(&p, &keep);
                    eprintln!(
                        "rusty: {} no se pudo leer ({e}); se usan los valores por defecto. Copia en {}",
                        p.display(),
                        std::path::Path::new(&keep).display()
                    );
                    None
                }
            }
        })
        .unwrap_or_default();
    apply(s);
}

fn sanitize(mut s: Settings) -> Settings {
    let def = Settings::default();
    s.font_size = if s.font_size.is_finite() {
        s.font_size.clamp(8.0, 32.0)
    } else {
        def.font_size
    };
    s.line_height = if s.line_height.is_finite() {
        s.line_height.clamp(1.0, 2.0)
    } else {
        def.line_height
    };
    s.opacity = if s.opacity.is_finite() {
        s.opacity.clamp(0.5, 1.0)
    } else {
        def.opacity
    };
    s.gradient_intensity = if s.gradient_intensity.is_finite() {
        s.gradient_intensity.clamp(0.05, 1.0)
    } else {
        def.gradient_intensity
    };
    s.scrollback = s.scrollback.clamp(100, 200_000);
    s.sidebar_width = if s.sidebar_width.is_finite() {
        s.sidebar_width.clamp(SIDEBAR_MIN_W, SIDEBAR_MAX_W)
    } else {
        def.sidebar_width
    };
    s.sftp_width = if s.sftp_width.is_finite() {
        s.sftp_width.clamp(SFTP_MIN_W, SFTP_MAX_W)
    } else {
        def.sftp_width
    };
    s.vm_cpus = s.vm_cpus.clamp(1, 8);
    s.vm_memory_mib = s.vm_memory_mib.clamp(256, 4096);
    s
}

pub const SIDEBAR_MIN_W: f32 = 180.0;
pub const SIDEBAR_MAX_W: f32 = 480.0;
pub const SFTP_MIN_W: f32 = 260.0;
pub const SFTP_MAX_W: f32 = 720.0;

/// Change settings in memory only (e.g. while dragging a panel edge); call
/// [`update`] with no change afterwards to persist.
pub fn set_transient(f: impl FnOnce(&mut Settings)) {
    let mut guard = SETTINGS.write().unwrap_or_else(|e| e.into_inner());
    let mut next = guard.clone();
    f(&mut next);
    *guard = sanitize(next);
}

fn apply(s: Settings) {
    let s = sanitize(s);
    crate::theme::set_theme(&s.theme);
    crate::i18n::set(crate::i18n::Lang::from_code(&s.language));
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = s;
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Change settings, persist them atomically, and return the new value.
pub fn update(f: impl FnOnce(&mut Settings)) -> Settings {
    let snapshot = {
        let mut guard = SETTINGS.write().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        f(&mut next);
        let next = sanitize(next);
        crate::theme::set_theme(&next.theme);
        crate::i18n::set(crate::i18n::Lang::from_code(&next.language));
        *guard = next.clone();
        GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        next
    };
    if let (Some(p), Ok(text)) = (path(), toml::to_string_pretty(&snapshot)) {
        let _ = crate::profiles::atomic_write_private(&p, &text);
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_file_uses_defaults() {
        let s: Settings = toml::from_str("font_size = 15.0\ncursor = \"beam\"").unwrap();
        assert_eq!(s.font_size, 15.0);
        assert_eq!(s.cursor, CursorKind::Beam);
        assert_eq!(s.font_family, Settings::default().font_family);
        assert!(s.restore_session);
    }
}
