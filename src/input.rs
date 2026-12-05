//! Keyboard → PTY byte encoding (xterm style).

use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl From<ModifiersState> for Mods {
    fn from(m: ModifiersState) -> Self {
        Mods {
            shift: m.shift_key(),
            ctrl: m.control_key(),
            alt: m.alt_key(),
        }
    }
}

impl Mods {
    /// xterm modifier parameter: 1 + shift + 2*alt + 4*ctrl.
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }
}

// ---------------------------------------------------------------- hotkeys
//
// retroTerm's own shortcuts follow the platform: Cmd+<key> on macOS (Shift
// optional, so Cmd+Shift+[ works too), Ctrl+Shift+<key> elsewhere, where
// plain Ctrl+<key> belongs to the shell. Links open with Cmd+click on macOS
// (Ctrl+click is a right-click there) and Ctrl+click elsewhere.

pub const MAC: bool = cfg!(target_os = "macos");

/// A shortcut label for a hotkey letter: "Cmd+C" or "Ctrl+Shift+C".
macro_rules! hk {
    ($k:literal) => {
        if $crate::input::MAC {
            concat!("Cmd+", $k)
        } else {
            concat!("Ctrl+Shift+", $k)
        }
    };
}
pub(crate) use hk;

/// How to open a link, for menu labels.
pub const LINK_CLICK: &str = if MAC { "Cmd+click" } else { "Ctrl+click" };

/// Whether `m` is the hotkey modifier combination for this platform.
pub fn is_hotkey(m: ModifiersState) -> bool {
    if MAC {
        m.super_key() && !m.control_key() && !m.alt_key()
    } else {
        m.control_key() && m.shift_key()
    }
}

/// Whether the link modifier (Cmd on macOS, Ctrl elsewhere) is held.
pub fn link_mod(m: ModifiersState) -> bool {
    if MAC { m.super_key() } else { m.control_key() }
}

fn with_alt(mods: Mods, bytes: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(bytes.len() + 1);
    if mods.alt {
        v.push(0x1b);
    }
    v.extend_from_slice(bytes);
    v
}

fn ctrl_byte(c: char) -> Option<u8> {
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        'A'..='Z' => c as u8 - b'A' + 1,
        '@' | '2' | ' ' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' | '~' => 0x1e,
        '_' | '-' | '7' | '/' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

/// Encode a key press. Returns `None` when the key produces no input.
pub fn encode_key(key: &Key, text: Option<&str>, mods: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let mp = mods.param();
    let cursor = |l: char| -> Vec<u8> {
        if mp > 1 {
            format!("\x1b[1;{mp}{l}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{l}").into_bytes()
        } else {
            format!("\x1b[{l}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if mp > 1 {
            format!("\x1b[{n};{mp}~")
        } else {
            format!("\x1b[{n}~")
        }
        .into_bytes()
    };
    let ss3 = |l: char| -> Vec<u8> {
        if mp > 1 {
            format!("\x1b[1;{mp}{l}")
        } else {
            format!("\x1bO{l}")
        }
        .into_bytes()
    };

    match key {
        Key::Named(named) => Some(match named {
            NamedKey::Enter => with_alt(mods, b"\r"),
            NamedKey::Tab if mods.shift => b"\x1b[Z".to_vec(),
            NamedKey::Tab => with_alt(mods, b"\t"),
            NamedKey::Backspace if mods.ctrl => with_alt(mods, b"\x08"),
            NamedKey::Backspace => with_alt(mods, b"\x7f"),
            NamedKey::Escape => with_alt(mods, b"\x1b"),
            NamedKey::Space if mods.ctrl => with_alt(mods, b"\0"),
            NamedKey::Space => with_alt(mods, b" "),
            NamedKey::ArrowUp => cursor('A'),
            NamedKey::ArrowDown => cursor('B'),
            NamedKey::ArrowRight => cursor('C'),
            NamedKey::ArrowLeft => cursor('D'),
            NamedKey::Home => cursor('H'),
            NamedKey::End => cursor('F'),
            NamedKey::Insert => tilde(2),
            NamedKey::Delete => tilde(3),
            NamedKey::PageUp => tilde(5),
            NamedKey::PageDown => tilde(6),
            NamedKey::F1 => ss3('P'),
            NamedKey::F2 => ss3('Q'),
            NamedKey::F3 => ss3('R'),
            NamedKey::F4 => ss3('S'),
            NamedKey::F5 => tilde(15),
            NamedKey::F6 => tilde(17),
            NamedKey::F7 => tilde(18),
            NamedKey::F8 => tilde(19),
            NamedKey::F9 => tilde(20),
            NamedKey::F10 => tilde(21),
            NamedKey::F11 => tilde(23),
            NamedKey::F12 => tilde(24),
            _ => return None,
        }),
        Key::Character(s) => {
            if mods.ctrl {
                let mut chars = s.chars();
                if let (Some(c), None) = (chars.next(), chars.next())
                    && let Some(b) = ctrl_byte(c)
                {
                    return Some(with_alt(mods, &[b]));
                }
            }
            // Prefer the composed text (respects layouts / dead keys), but
            // ignore control characters the platform may have produced.
            let t = text
                .filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
                .unwrap_or(s.as_str());
            if t.is_empty() {
                return None;
            }
            Some(with_alt(mods, t.as_bytes()))
        }
        _ => text
            .filter(|t| !t.is_empty())
            .map(|t| with_alt(mods, t.as_bytes())),
    }
}

/// Button codes for xterm mouse reports.
pub mod mouse_btn {
    pub const LEFT: u8 = 0;
    pub const MIDDLE: u8 = 1;
    pub const RIGHT: u8 = 2;
    /// "No button" (legacy release / plain motion).
    pub const NONE: u8 = 3;
    pub const WHEEL_UP: u8 = 64;
    pub const WHEEL_DOWN: u8 = 65;
}

/// Encode an xterm mouse report for a 0-based viewport cell.
///
/// `pressed` is false for a release; `motion` marks drag/move reports.
/// Returns `None` when the legacy encoding can't represent the position.
pub fn encode_mouse(
    button: u8,
    pressed: bool,
    motion: bool,
    col: usize,
    row: usize,
    mods: Mods,
    sgr: bool,
) -> Option<Vec<u8>> {
    let modifiers = 4 * mods.shift as u8 + 8 * mods.alt as u8 + 16 * mods.ctrl as u8;
    let motion_bit = if motion { 32 } else { 0 };
    if sgr {
        let cb = button + modifiers + motion_bit;
        let fin = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{cb};{};{}{fin}", col + 1, row + 1).into_bytes());
    }
    // Legacy X10/normal encoding: releases are reported as button 3.
    let b = if pressed { button } else { mouse_btn::NONE };
    let cb = 32 + b + modifiers + motion_bit;
    let (x, y) = (col + 1 + 32, row + 1 + 32);
    if x > 255 || y > 255 {
        return None;
    }
    Some(vec![0x1b, b'[', b'M', cb, x as u8, y as u8])
}

/// Prepare clipboard text for the PTY.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let clean = text.replace('\x1b', "");
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }
    const NONE: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: false,
    };
    const CTRL: Mods = Mods {
        shift: false,
        ctrl: true,
        alt: false,
    };
    const ALT: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: true,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        ctrl: false,
        alt: false,
    };

    #[test]
    fn plain_text() {
        assert_eq!(encode_key(&ch("a"), Some("a"), NONE, false).unwrap(), b"a");
        assert_eq!(encode_key(&ch("A"), Some("A"), SHIFT, false).unwrap(), b"A");
        assert_eq!(
            encode_key(&ch("é"), Some("é"), NONE, false).unwrap(),
            "é".as_bytes()
        );
    }

    #[test]
    fn ctrl_letters() {
        assert_eq!(
            encode_key(&ch("c"), Some("\x03"), CTRL, false).unwrap(),
            b"\x03"
        );
        assert_eq!(encode_key(&ch("a"), None, CTRL, false).unwrap(), b"\x01");
        assert_eq!(encode_key(&ch("["), None, CTRL, false).unwrap(), b"\x1b");
        assert_eq!(
            encode_key(&Key::Named(NamedKey::Space), Some(" "), CTRL, false).unwrap(),
            b"\0"
        );
    }

    #[test]
    fn alt_prefixes_escape() {
        assert_eq!(
            encode_key(&ch("b"), Some("b"), ALT, false).unwrap(),
            b"\x1bb"
        );
        let ctrl_alt = Mods {
            ctrl: true,
            alt: true,
            ..NONE
        };
        assert_eq!(
            encode_key(&ch("x"), None, ctrl_alt, false).unwrap(),
            b"\x1b\x18"
        );
    }

    #[test]
    fn arrows_respect_app_cursor() {
        let up = Key::Named(NamedKey::ArrowUp);
        assert_eq!(encode_key(&up, None, NONE, false).unwrap(), b"\x1b[A");
        assert_eq!(encode_key(&up, None, NONE, true).unwrap(), b"\x1bOA");
        assert_eq!(encode_key(&up, None, CTRL, true).unwrap(), b"\x1b[1;5A");
        assert_eq!(
            encode_key(&Key::Named(NamedKey::Home), None, SHIFT, false).unwrap(),
            b"\x1b[1;2H"
        );
    }

    #[test]
    fn special_keys() {
        let k = |n| Key::Named(n);
        assert_eq!(
            encode_key(&k(NamedKey::Enter), Some("\r"), NONE, false).unwrap(),
            b"\r"
        );
        assert_eq!(
            encode_key(&k(NamedKey::Backspace), None, NONE, false).unwrap(),
            b"\x7f"
        );
        assert_eq!(
            encode_key(&k(NamedKey::Tab), None, SHIFT, false).unwrap(),
            b"\x1b[Z"
        );
        assert_eq!(
            encode_key(&k(NamedKey::Delete), None, NONE, false).unwrap(),
            b"\x1b[3~"
        );
        assert_eq!(
            encode_key(&k(NamedKey::PageUp), None, CTRL, false).unwrap(),
            b"\x1b[5;5~"
        );
        assert_eq!(
            encode_key(&k(NamedKey::F1), None, NONE, false).unwrap(),
            b"\x1bOP"
        );
        assert_eq!(
            encode_key(&k(NamedKey::F5), None, NONE, false).unwrap(),
            b"\x1b[15~"
        );
        assert_eq!(
            encode_key(&k(NamedKey::F12), None, SHIFT, false).unwrap(),
            b"\x1b[24;2~"
        );
        assert!(encode_key(&k(NamedKey::Shift), None, SHIFT, false).is_none());
    }

    #[test]
    fn mouse_sgr() {
        let m = |b, p, mo, c, r, mods| encode_mouse(b, p, mo, c, r, mods, true).unwrap();
        assert_eq!(m(mouse_btn::LEFT, true, false, 0, 0, NONE), b"\x1b[<0;1;1M");
        assert_eq!(
            m(mouse_btn::LEFT, false, false, 9, 4, NONE),
            b"\x1b[<0;10;5m"
        );
        assert_eq!(
            m(mouse_btn::RIGHT, true, false, 299, 99, CTRL),
            b"\x1b[<18;300;100M"
        );
        assert_eq!(m(mouse_btn::LEFT, true, true, 1, 1, NONE), b"\x1b[<32;2;2M");
        assert_eq!(
            m(mouse_btn::WHEEL_UP, true, false, 0, 0, SHIFT),
            b"\x1b[<68;1;1M"
        );
    }

    #[test]
    fn mouse_legacy() {
        let m = |b, p, c, r| encode_mouse(b, p, false, c, r, NONE, false);
        assert_eq!(m(mouse_btn::LEFT, true, 0, 0).unwrap(), b"\x1b[M !!");
        assert_eq!(m(mouse_btn::LEFT, false, 2, 3).unwrap(), b"\x1b[M##$");
        assert!(m(mouse_btn::LEFT, true, 300, 0).is_none());
    }

    #[test]
    fn paste_modes() {
        assert_eq!(encode_paste("a\nb", false), b"a\rb");
        assert_eq!(encode_paste("a\x1bb", true), b"\x1b[200~ab\x1b[201~");
    }

    #[test]
    fn hotkey_modifier_follows_the_platform() {
        use ModifiersState as M;
        assert_eq!(is_hotkey(M::SUPER), MAC);
        assert_eq!(is_hotkey(M::SUPER | M::SHIFT), MAC);
        assert_eq!(is_hotkey(M::CONTROL | M::SHIFT), !MAC);
        assert!(!is_hotkey(M::CONTROL), "plain Ctrl belongs to the shell");
        assert_eq!(link_mod(M::SUPER), MAC);
        assert_eq!(link_mod(M::CONTROL), !MAC);
    }
}
