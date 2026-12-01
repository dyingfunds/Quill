//! Turning keys, mouse events and pastes into the bytes programs expect.

use alacritty_terminal::term::TermMode;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// `text` is what the key types with every modifier applied (Ctrl+C gives \x03).
pub fn encode_key(key: &Key, text: Option<&str>, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
    let (shift, alt, ctrl) = (mods.shift_key(), mods.alt_key(), mods.control_key());
    let m = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let esc = |bytes: &[u8]| {
        let mut v = if alt { vec![0x1b] } else { vec![] };
        v.extend_from_slice(bytes);
        Some(v)
    };
    let letter = |c: char, app: bool| {
        Some(if m > 1 {
            format!("\x1b[1;{m}{c}").into_bytes()
        } else if app {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        })
    };
    let tilde = |n: u8| {
        Some(if m > 1 { format!("\x1b[{n};{m}~") } else { format!("\x1b[{n}~") }.into_bytes())
    };
    let app = mode.contains(TermMode::APP_CURSOR);

    if let Key::Named(named) = key {
        match named {
            NamedKey::Enter => return esc(b"\r"),
            NamedKey::Backspace => return esc(if ctrl { b"\x17" } else { b"\x7f" }),
            NamedKey::Tab if shift => return Some(b"\x1b[Z".to_vec()),
            NamedKey::Tab => return esc(b"\t"),
            NamedKey::Escape => return esc(b"\x1b"),
            NamedKey::Space => return esc(if ctrl { b"\0" } else { b" " }),
            NamedKey::ArrowUp => return letter('A', app),
            NamedKey::ArrowDown => return letter('B', app),
            NamedKey::ArrowRight => return letter('C', app),
            NamedKey::ArrowLeft => return letter('D', app),
            NamedKey::Home => return letter('H', app),
            NamedKey::End => return letter('F', app),
            NamedKey::Insert => return tilde(2),
            NamedKey::Delete => return tilde(3),
            NamedKey::PageUp => return tilde(5),
            NamedKey::PageDown => return tilde(6),
            NamedKey::F1 => return letter('P', true),
            NamedKey::F2 => return letter('Q', true),
            NamedKey::F3 => return letter('R', true),
            NamedKey::F4 => return letter('S', true),
            NamedKey::F5 => return tilde(15),
            NamedKey::F6 => return tilde(17),
            NamedKey::F7 => return tilde(18),
            NamedKey::F8 => return tilde(19),
            NamedKey::F9 => return tilde(20),
            NamedKey::F10 => return tilde(21),
            NamedKey::F11 => return tilde(23),
            NamedKey::F12 => return tilde(24),
            _ => {}
        }
    }
    if mods.super_key() {
        return None;
    }
    let text = text.filter(|t| !t.is_empty())?;
    esc(text.as_bytes())
}

pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    // Hidden control characters would act as key presses, or end the bracket early and run commands.
    let safe: String = text.chars().filter(|&c| !c.is_control() || matches!(c, '\t' | '\n' | '\r')).collect();
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{safe}\x1b[201~").into_bytes()
    } else {
        safe.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

/// `button`: 0 left, 1 middle, 2 right, 3 none, 64/65 wheel; +32 for motion.
pub fn encode_mouse(
    button: u8, pressed: bool, col: usize, row: usize, mods: ModifiersState, mode: TermMode,
) -> Option<Vec<u8>> {
    let extra = 4 * mods.shift_key() as u8 + 8 * mods.alt_key() as u8 + 16 * mods.control_key() as u8;
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{};{};{}{end}", button + extra, col + 1, row + 1).into_bytes());
    }
    if col >= 223 || row >= 223 {
        return None;
    }
    let code = if pressed { button } else { 3 } + extra;
    Some(vec![0x1b, b'[', b'M', 32 + code, 33 + col as u8, 33 + row as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_backspace_deletes_a_word() {
        let back = |mods| encode_key(&Key::Named(NamedKey::Backspace), None, mods, TermMode::empty());
        assert_eq!(back(ModifiersState::empty()), Some(b"\x7f".to_vec()));
        assert_eq!(back(ModifiersState::CONTROL), Some(b"\x17".to_vec()));
        assert_eq!(back(ModifiersState::ALT), Some(b"\x1b\x7f".to_vec()));
    }
    const NONE: ModifiersState = ModifiersState::empty();

    fn named(k: NamedKey, m: ModifiersState, mode: TermMode) -> Vec<u8> {
        encode_key(&Key::Named(k), None, m, mode).unwrap()
    }

    #[test]
    fn keys() {
        let n = TermMode::NONE;
        assert_eq!(named(NamedKey::ArrowUp, NONE, n), b"\x1b[A");
        assert_eq!(named(NamedKey::ArrowUp, NONE, TermMode::APP_CURSOR), b"\x1bOA");
        assert_eq!(named(NamedKey::ArrowLeft, ModifiersState::CONTROL, n), b"\x1b[1;5D");
        assert_eq!(named(NamedKey::Delete, NONE, n), b"\x1b[3~");
        assert_eq!(named(NamedKey::Tab, ModifiersState::SHIFT, n), b"\x1b[Z");
        assert_eq!(named(NamedKey::Backspace, ModifiersState::ALT, n), b"\x1b\x7f");
        assert_eq!(named(NamedKey::F1, NONE, n), b"\x1bOP");
        assert_eq!(named(NamedKey::F12, ModifiersState::SHIFT, n), b"\x1b[24;2~");
        let c = Key::Character("c".into());
        assert_eq!(encode_key(&c, Some("\x03"), ModifiersState::CONTROL, n).unwrap(), b"\x03");
        assert_eq!(encode_key(&c, Some("c"), ModifiersState::ALT, n).unwrap(), b"\x1bc");
        assert_eq!(encode_key(&c, Some("é"), NONE, n).unwrap(), "é".as_bytes());
        assert!(encode_key(&c, Some("c"), ModifiersState::SUPER, n).is_none());
        assert!(encode_key(&Key::Named(NamedKey::Shift), None, ModifiersState::SHIFT, n).is_none());
    }

    #[test]
    fn paste_cannot_escape_its_bracket() {
        let out = encode_paste("a\x1b[201~b\n", TermMode::BRACKETED_PASTE);
        assert_eq!(out, b"\x1b[200~a[201~b\n\x1b[201~");
        assert_eq!(encode_paste("a\r\nb\n", TermMode::NONE), b"a\rb\r");
    }

    #[test]
    fn pastes_have_no_hidden_key_presses() {
        let text = "é\t日\x1b:q\x03\x04\x08\x7f\0\u{85}\u{9b}😀\n";
        assert_eq!(encode_paste(text, TermMode::NONE), "é\t日:q😀\r".as_bytes());
        assert_eq!(encode_paste(text, TermMode::BRACKETED_PASTE), "\x1b[200~é\t日:q😀\n\x1b[201~".as_bytes());
    }

    #[test]
    fn mouse() {
        assert_eq!(encode_mouse(0, true, 4, 2, NONE, TermMode::SGR_MOUSE).unwrap(), b"\x1b[<0;5;3M");
        assert_eq!(encode_mouse(0, false, 4, 2, NONE, TermMode::SGR_MOUSE).unwrap(), b"\x1b[<0;5;3m");
        assert_eq!(encode_mouse(0, true, 0, 0, NONE, TermMode::NONE).unwrap(), b"\x1b[M !!");
        assert!(encode_mouse(0, true, 300, 0, NONE, TermMode::NONE).is_none());
    }
}
