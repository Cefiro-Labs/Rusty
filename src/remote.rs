//! Shared pieces for remote desktops (VNC, RDP): the framebuffer the view
//! paints, the input events it sends back, and key tables.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::session::SessionEvent;

/// The remote screen, BGRA, top-down.
#[derive(Default)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

const MAX_SCREEN_DIM: u32 = 16_384;

impl Screen {
    pub fn resize(&mut self, w: u32, h: u32) {
        let w = w.min(MAX_SCREEN_DIM);
        let h = h.min(MAX_SCREEN_DIM);
        let Some(bytes) = (w as usize).checked_mul(h as usize).and_then(|p| p.checked_mul(4)) else {
            return;
        };
        self.width = w;
        self.height = h;
        self.bgra = vec![0; bytes];
    }

    /// Copy a BGRA rectangle into the screen (clipped, overflow-safe).
    pub fn blit(&mut self, x: u32, y: u32, w: u32, h: u32, data: &[u8]) {
        let (sw, sh) = (self.width, self.height);
        if x >= sw || y >= sh || w == 0 || h == 0 {
            return;
        }
        let cw = w.min(sw - x) as usize;
        let ch = h.min(sh - y) as usize;
        let Some(row_bytes) = cw.checked_mul(4) else { return };
        let Some(src_stride) = (w as usize).checked_mul(4) else {
            return;
        };
        let Some(dst_stride) = (sw as usize).checked_mul(4) else {
            return;
        };
        for row in 0..ch {
            let Some(src) = row.checked_mul(src_stride) else { break };
            let Some(dst) = (y as usize + row)
                .checked_mul(dst_stride)
                .and_then(|o| o.checked_add((x as usize) * 4))
            else {
                break;
            };
            if src.saturating_add(row_bytes) <= data.len() && dst.saturating_add(row_bytes) <= self.bgra.len() {
                let out = &mut self.bgra[dst..dst + row_bytes];
                out.copy_from_slice(&data[src..src + row_bytes]);
                // Servers leave the padding byte at 0: make it opaque.
                for a in out.iter_mut().skip(3).step_by(4) {
                    *a = 255;
                }
            }
        }
    }

    /// Move a rectangle within the screen (VNC CopyRect).
    pub fn copy_rect(&mut self, sx: u32, sy: u32, dx: u32, dy: u32, w: u32, h: u32) {
        if w == 0 || h == 0 || w > MAX_SCREEN_DIM || h > MAX_SCREEN_DIM {
            return;
        }
        let Some(cap) = (w as usize).checked_mul(h as usize).and_then(|p| p.checked_mul(4)) else {
            return;
        };
        let mut tmp = Vec::with_capacity(cap);
        for row in 0..h {
            let Some(y) = sy.checked_add(row) else {
                tmp.extend(std::iter::repeat_n(0, (w as usize) * 4));
                continue;
            };
            if y >= self.height || sx >= self.width {
                tmp.extend(std::iter::repeat_n(0, (w as usize) * 4));
                continue;
            }
            let cw = w.min(self.width - sx) as usize;
            let start = ((y as usize) * (self.width as usize) + (sx as usize)) * 4;
            let end = start + cw * 4;
            if end <= self.bgra.len() {
                tmp.extend_from_slice(&self.bgra[start..end]);
            } else {
                tmp.extend(std::iter::repeat_n(0, cw * 4));
            }
            tmp.extend(std::iter::repeat_n(0, (w as usize - cw) * 4));
        }
        self.blit(dx, dy, w, h, &tmp);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// Absolute position in remote pixels, buttons: bit0 left, bit1 middle, bit2 right.
    Mouse {
        x: u16,
        y: u16,
        buttons: u8,
    },
    /// Wheel notches: positive = up / right.
    Wheel {
        x: u16,
        y: u16,
        dy: i32,
        dx: i32,
    },
    /// A non-text key (gpui key name: "enter", "left", "f5", "a" with ctrl…).
    Key {
        key: String,
        down: bool,
    },
    /// Modifier keys.
    Modifier {
        which: Mod,
        down: bool,
    },
    /// Typed text (after IME, accents, dead keys).
    Text(String),
    /// The Mac clipboard's text, offered to the remote clipboard.
    Clipboard(String),
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mod {
    Shift,
    Control,
    Alt,
}

/// One remote desktop session, shared by the network task and the view.
pub struct Remote {
    pub screen: Mutex<Screen>,
    /// Bumped on every change, so the view knows when to re-upload.
    pub generation: AtomicU64,
    /// Showing the desktop (vs. the text console while connecting).
    pub active: AtomicBool,
    pub input: flume::Sender<Input>,
    /// Pane size in points and the display scale, for the desktop size.
    pub viewport: Mutex<(f32, f32, f32)>,
    /// Connection state shown on the tab (shared with the session).
    pub link: crate::session::Link,
    /// The session shares the Mac clipboard with the remote one (RDP).
    pub clipboard_sync: AtomicBool,
    /// Hand the Mac clipboard to the remote one on each click, without
    /// pressing its paste keys (VNC).
    pub offer_clipboard: AtomicBool,
    /// ⌘ shortcuts go to the remote desktop as Ctrl (a PC or Linux).
    pub cmd_as_ctrl: AtomicBool,
    /// One remote pixel per point, panned with the pointer, instead of fitted.
    pub actual_size: AtomicBool,
    /// The remote pointer, drawn locally where the mouse is.
    pub cursor: Mutex<Option<RemoteCursor>>,
    wake: flume::Sender<SessionEvent>,
}

/// A pointer image sent by the server (BGRA) and its hot spot.
#[derive(Clone, Default)]
pub struct RemoteCursor {
    pub width: u32,
    pub height: u32,
    pub hot_x: u32,
    pub hot_y: u32,
    pub bgra: Vec<u8>,
    /// Bumped when the image changes.
    pub generation: u64,
}

/// Resolves when the tab is closed, so a handshake still in flight can be
/// abandoned instead of leaking. Input that arrives before the desktop is up
/// has nowhere to go and is dropped.
pub async fn until_closed(input: &flume::Receiver<Input>) {
    loop {
        match input.recv_async().await {
            Ok(Input::Close) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

impl Remote {
    pub fn new(wake: flume::Sender<SessionEvent>) -> (Arc<Remote>, flume::Receiver<Input>) {
        let (tx, rx) = flume::unbounded();
        let r = Arc::new(Remote {
            screen: Mutex::default(),
            generation: AtomicU64::new(0),
            active: AtomicBool::new(false),
            input: tx,
            viewport: Mutex::new((0.0, 0.0, 1.0)),
            link: crate::session::Link::default(),
            clipboard_sync: AtomicBool::new(false),
            offer_clipboard: AtomicBool::new(false),
            cmd_as_ctrl: AtomicBool::new(false),
            actual_size: AtomicBool::new(false),
            cursor: Mutex::new(None),
            wake,
        });
        (r, rx)
    }

    /// Mark the screen changed and ask the view to repaint.
    pub fn changed(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        let _ = self.wake.send(SessionEvent::Wakeup);
    }

    pub fn set_active(&self, on: bool) {
        self.active.store(on, Ordering::Relaxed);
        if on {
            crate::session::set_link(&self.link, crate::session::LINK_UP);
        }
        self.changed();
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    /// Pane size in points and its backing scale.
    pub fn pane(&self) -> (f32, f32, f32) {
        *self.viewport.lock().unwrap_or_else(|e| e.into_inner())
    }
}

// ---- key tables --------------------------------------------------------------------

/// X11 keysym for a gpui key name (VNC).
pub fn keysym(key: &str) -> Option<u32> {
    Some(match key {
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "enter" => 0xff0d,
        "escape" => 0xff1b,
        "delete" => 0xffff,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "end" => 0xff57,
        "insert" => 0xff63,
        "space" => 0x20,
        k if k.len() > 1 && k.starts_with('f') => {
            let n: u32 = k[1..].parse().ok()?;
            if !(1..=24).contains(&n) {
                return None;
            }
            0xffbe + n - 1
        }
        k => {
            let mut it = k.chars();
            let c = it.next()?;
            if it.next().is_some() {
                return None;
            }
            char_keysym(c)
        }
    })
}

pub fn char_keysym(c: char) -> u32 {
    let cp = c as u32;
    if (0x20..0x7f).contains(&cp) || (0xa0..0x100).contains(&cp) {
        cp
    } else {
        0x0100_0000 + cp
    }
}

pub fn mod_keysym(m: Mod) -> u32 {
    match m {
        Mod::Shift => 0xffe1,
        Mod::Control => 0xffe3,
        Mod::Alt => 0xffe9,
    }
}

/// PC set-1 scancode (with the 0xE0 prefix as 0xE0xx) for a gpui key name (RDP).
pub fn scancode(key: &str) -> Option<u16> {
    const ROWS: [(&str, u16); 4] = [
        ("1234567890", 0x02),
        ("qwertyuiop", 0x10),
        ("asdfghjkl", 0x1e),
        ("zxcvbnm", 0x2c),
    ];
    Some(match key {
        "escape" => 0x01,
        "-" => 0x0c,
        "=" => 0x0d,
        "backspace" => 0x0e,
        "tab" => 0x0f,
        "[" => 0x1a,
        "]" => 0x1b,
        "enter" => 0x1c,
        ";" => 0x27,
        "'" => 0x28,
        "`" => 0x29,
        "\\" => 0x2b,
        "," => 0x33,
        "." => 0x34,
        "/" => 0x35,
        "space" => 0x39,
        "home" => 0xe047,
        "up" => 0xe048,
        "pageup" => 0xe049,
        "left" => 0xe04b,
        "right" => 0xe04d,
        "end" => 0xe04f,
        "down" => 0xe050,
        "pagedown" => 0xe051,
        "insert" => 0xe052,
        "delete" => 0xe053,
        "f11" => 0x57,
        "f12" => 0x58,
        k if k.len() > 1 && k.starts_with('f') => {
            let n: u16 = k[1..].parse().ok()?;
            if !(1..=10).contains(&n) {
                return None;
            }
            0x3b + n - 1
        }
        k if k.chars().count() == 1 => {
            let c = k.chars().next()?.to_ascii_lowercase();
            ROWS.iter()
                .find_map(|(row, base)| row.find(c).map(|i| base + i as u16))?
        }
        _ => return None,
    })
}

pub fn mod_scancode(m: Mod) -> u16 {
    match m {
        Mod::Shift => 0x2a,
        Mod::Control => 0x1d,
        Mod::Alt => 0x38,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(keysym("enter"), Some(0xff0d));
        assert_eq!(keysym("f5"), Some(0xffc2));
        assert_eq!(keysym("a"), Some(0x61));
        assert_eq!(char_keysym('ñ'), 0xf1);
        assert_eq!(char_keysym('€'), 0x0100_20ac);
        assert_eq!(scancode("a"), Some(0x1e));
        assert_eq!(scancode("m"), Some(0x32));
        assert_eq!(scancode("0"), Some(0x0b));
        assert_eq!(scancode("f10"), Some(0x44));
        assert_eq!(scancode("left"), Some(0xe04b));
        assert_eq!(scancode("ñ"), None);
    }

    #[test]
    fn blits() {
        let mut s = Screen::default();
        s.resize(4, 3);
        s.blit(1, 1, 2, 1, &[1, 1, 1, 1, 2, 2, 2, 2]);
        assert_eq!(&s.bgra[(4 + 1) * 4..(4 + 3) * 4], &[1, 1, 1, 255, 2, 2, 2, 255]);
        s.copy_rect(1, 1, 0, 2, 2, 1);
        assert_eq!(&s.bgra[(8) * 4..(10) * 4], &[1, 1, 1, 255, 2, 2, 2, 255]);
        // Clipped at the edge.
        s.blit(3, 0, 2, 1, &[9; 8]);
        assert_eq!(&s.bgra[12..16], &[9, 9, 9, 255]);
    }
}
