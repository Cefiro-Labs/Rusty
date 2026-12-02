//! Translate gpui keystrokes into the bytes a terminal expects.

use alacritty_terminal::term::TermMode;
use gpui::Keystroke;

/// xterm modifier parameter: 1 + shift + 2*alt + 4*ctrl.
fn modifier_param(k: &Keystroke) -> u8 {
    1 + k.modifiers.shift as u8 + 2 * k.modifiers.alt as u8 + 4 * k.modifiers.control as u8
}

/// `option_as_meta`: Option+key sends Esc+key (Meta, for readline, emacs,
/// tmux) instead of letting macOS compose a symbol (@, #, |, ñ...).
pub fn to_bytes(k: &Keystroke, mode: TermMode, option_as_meta: bool) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let param = modifier_param(k);

    // Cursor-style keys: ESC [ X, ESC O X in app mode, ESC [ 1 ; m X with modifiers.
    let cursor = |c: char| -> Vec<u8> {
        if param > 1 {
            format!("\x1b[1;{param}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    // Tilde-style keys: ESC [ n ~, ESC [ n ; m ~ with modifiers.
    let tilde = |n: u8| -> Vec<u8> {
        if param > 1 {
            format!("\x1b[{n};{param}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };

    let bytes = match k.key.as_str() {
        "enter" if m.alt => b"\x1b\r".to_vec(),
        "enter" => b"\r".to_vec(),
        "tab" if m.control => return None,
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => b"\t".to_vec(),
        "escape" => b"\x1b".to_vec(),
        "backspace" if m.alt && m.control => b"\x1b\x08".to_vec(),
        "backspace" if m.alt => b"\x1b\x7f".to_vec(),
        "backspace" if m.control => b"\x08".to_vec(),
        "backspace" => b"\x7f".to_vec(),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => cursor_ss3('P', param),
        "f2" => cursor_ss3('Q', param),
        "f3" => cursor_ss3('R', param),
        "f4" => cursor_ss3('S', param),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if m.control => vec![0],
        key if m.control && !m.platform => {
            // Ctrl + letter / a few symbols -> C0 control codes.
            let c = key.chars().next()?;
            if key.chars().count() != 1 {
                return None;
            }
            let code = match c.to_ascii_lowercase() {
                c @ 'a'..='z' => c as u8 - b'a' + 1,
                '@' | '2' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' | '/' | '7' => 0x1f,
                '?' | '8' => 0x7f,
                _ => return None,
            };
            let mut v = Vec::new();
            if m.alt {
                v.push(0x1b);
            }
            v.push(code);
            v
        }
        key if option_as_meta && m.alt && !m.control && !m.platform && key.chars().count() == 1 => {
            let c = key.chars().next()?;
            let c = if m.shift { c.to_ascii_uppercase() } else { c };
            let mut v = vec![0x1b];
            v.extend_from_slice(c.to_string().as_bytes());
            v
        }
        "space" if option_as_meta && m.alt && !m.control && !m.platform => b"\x1b ".to_vec(),
        // Plain text (including Option+key on intl layouts, dead keys, IME)
        // is left to the platform text input system, which calls back into
        // the view's input handler with the composed text (á, ñ, @...).
        _ => return None,
    };
    Some(bytes)
}

fn cursor_ss3(c: char, param: u8) -> Vec<u8> {
    if param > 1 {
        format!("\x1b[1;{param}{c}").into_bytes()
    } else {
        format!("\x1bO{c}").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn option_as_meta() {
        let mode = TermMode::empty();
        // Off: Option+b is left to macOS (it composes a symbol).
        assert_eq!(to_bytes(&ks("alt-b"), mode, false), None);
        // On: Esc + b, as readline expects for word-back.
        assert_eq!(to_bytes(&ks("alt-b"), mode, true), Some(b"\x1bb".to_vec()));
        assert_eq!(to_bytes(&ks("alt-shift-b"), mode, true), Some(b"\x1bB".to_vec()));
        // Arrows keep their xterm encoding either way.
        assert_eq!(to_bytes(&ks("alt-left"), mode, true), Some(b"\x1b[1;3D".to_vec()));
    }
}
