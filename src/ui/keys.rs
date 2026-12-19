use crate::screen::Modes;

pub const KEY_RETURN: u32 = 0xff0d;
pub const KEY_KP_ENTER: u32 = 0xff8d;
pub const KEY_BACKSPACE: u32 = 0xff08;
pub const KEY_TAB: u32 = 0xff09;
pub const KEY_ISO_LEFT_TAB: u32 = 0xfe20;
pub const KEY_ESCAPE: u32 = 0xff1b;
pub const KEY_DELETE: u32 = 0xffff;
pub const KEY_INSERT: u32 = 0xff63;
pub const KEY_HOME: u32 = 0xff50;
pub const KEY_END: u32 = 0xff57;
pub const KEY_PAGE_UP: u32 = 0xff55;
pub const KEY_PAGE_DOWN: u32 = 0xff56;
pub const KEY_UP: u32 = 0xff52;
pub const KEY_DOWN: u32 = 0xff54;
pub const KEY_LEFT: u32 = 0xff51;
pub const KEY_RIGHT: u32 = 0xff53;
pub const KEY_F1: u32 = 0xffbe;
pub const KEY_F5: u32 = KEY_F1 + 4;
pub const KEY_F12: u32 = 0xffc9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
}

/// Translate a key press that the input method did not consume into the bytes
/// a terminal application expects on the PTY.
pub fn translate_key(keyval: u32, modifiers: Modifiers, modes: Modes) -> Option<Vec<u8>> {
    if modifiers.super_key {
        return None;
    }
    if modifiers.ctrl && !modifiers.alt {
        if let Some(byte) = control_byte(keyval) {
            return Some(vec![byte]);
        }
    }
    if let Some(bytes) = special_key(keyval, modifiers.shift, modes) {
        let mut out = Vec::with_capacity(bytes.len() + usize::from(modifiers.alt));
        if modifiers.alt {
            out.push(0x1b);
        }
        out.extend_from_slice(&bytes);
        return Some(out);
    }
    if modifiers.alt && !modifiers.ctrl {
        let ch = printable_char(keyval)?;
        let mut out = Vec::with_capacity(5);
        out.push(0x1b);
        let mut buffer = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
        return Some(out);
    }
    if modifiers.ctrl || modifiers.alt {
        return None;
    }
    let ch = printable_char(keyval)?;
    let mut buffer = [0u8; 4];
    Some(ch.encode_utf8(&mut buffer).as_bytes().to_vec())
}

pub fn shortcut_letter(keyval: u32) -> Option<char> {
    let ch = char::from_u32(keyval)?;
    if ch.is_ascii_alphabetic() {
        Some(ch.to_ascii_lowercase())
    } else {
        None
    }
}

fn control_byte(keyval: u32) -> Option<u8> {
    match keyval {
        0x41..=0x5a => Some((keyval - 0x40) as u8),
        0x61..=0x7a => Some((keyval - 0x60) as u8),
        0x40 | 0x20 => Some(0),
        0x5b => Some(0x1b),
        0x5c => Some(0x1c),
        0x5d => Some(0x1d),
        0x5e => Some(0x1e),
        0x5f => Some(0x1f),
        0x3f => Some(0x7f),
        _ => None,
    }
}

fn printable_char(keyval: u32) -> Option<char> {
    // GDK keysyms above 0xfe00 are special keys (modifiers, dead keys,
    // function keys). They are not text even though some map to Unicode
    // code points such as U+FFE1, which would otherwise be sent as `￡`.
    if (0xfe00..=0xffff).contains(&keyval) {
        return None;
    }
    let ch = char::from_u32(keyval)?;
    if ch.is_control() {
        None
    } else {
        Some(ch)
    }
}

fn special_key(keyval: u32, shift: bool, modes: Modes) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = match keyval {
        KEY_RETURN | KEY_KP_ENTER => b"\r".to_vec(),
        KEY_BACKSPACE => vec![0x7f],
        KEY_TAB => {
            if shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        KEY_ISO_LEFT_TAB => b"\x1b[Z".to_vec(),
        KEY_ESCAPE => vec![0x1b],
        KEY_DELETE => b"\x1b[3~".to_vec(),
        KEY_INSERT => b"\x1b[2~".to_vec(),
        KEY_PAGE_UP => b"\x1b[5~".to_vec(),
        KEY_PAGE_DOWN => b"\x1b[6~".to_vec(),
        KEY_HOME => {
            if modes.cursor_keys_app {
                b"\x1bOH".to_vec()
            } else {
                b"\x1b[H".to_vec()
            }
        }
        KEY_END => {
            if modes.cursor_keys_app {
                b"\x1bOF".to_vec()
            } else {
                b"\x1b[F".to_vec()
            }
        }
        KEY_UP => arrow(b'A', modes),
        KEY_DOWN => arrow(b'B', modes),
        KEY_RIGHT => arrow(b'C', modes),
        KEY_LEFT => arrow(b'D', modes),
        KEY_F1..=KEY_F12 => function_key(keyval)?,
        _ => return None,
    };
    Some(bytes)
}

fn arrow(final_byte: u8, modes: Modes) -> Vec<u8> {
    if modes.cursor_keys_app {
        vec![0x1b, b'O', final_byte]
    } else {
        vec![0x1b, b'[', final_byte]
    }
}

fn function_key(keyval: u32) -> Option<Vec<u8>> {
    let code = match keyval.checked_sub(KEY_F1)? {
        0 => b"OP".to_vec(),
        1 => b"OQ".to_vec(),
        2 => b"OR".to_vec(),
        3 => b"OS".to_vec(),
        4 => b"[15~".to_vec(),
        5 => b"[17~".to_vec(),
        6 => b"[18~".to_vec(),
        7 => b"[19~".to_vec(),
        8 => b"[20~".to_vec(),
        9 => b"[21~".to_vec(),
        10 => b"[23~".to_vec(),
        11 => b"[24~".to_vec(),
        _ => return None,
    };
    let mut out = vec![0x1b];
    out.extend_from_slice(&code);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctrl() -> Modifiers {
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        }
    }

    #[test]
    fn editing_keys_send_their_terminal_sequences() {
        let modes = Modes::default();
        assert_eq!(
            translate_key(KEY_RETURN, Modifiers::default(), modes),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            translate_key(KEY_BACKSPACE, Modifiers::default(), modes),
            Some(vec![0x7f])
        );
        assert_eq!(
            translate_key(KEY_TAB, Modifiers::default(), modes),
            Some(b"\t".to_vec())
        );
        assert_eq!(
            translate_key(KEY_DELETE, Modifiers::default(), modes),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            translate_key(KEY_ESCAPE, Modifiers::default(), modes),
            Some(vec![0x1b])
        );
        assert_eq!(
            translate_key('a' as u32, Modifiers::default(), modes),
            Some(b"a".to_vec())
        );
    }

    #[test]
    fn arrow_keys_follow_the_cursor_key_mode() {
        let normal = Modifiers::default();
        assert_eq!(
            translate_key(KEY_UP, normal, Modes::default()),
            Some(b"\x1b[A".to_vec())
        );
        let app = Modes {
            cursor_keys_app: true,
            ..Modes::default()
        };
        assert_eq!(translate_key(KEY_UP, normal, app), Some(b"\x1bOA".to_vec()));
        assert_eq!(
            translate_key(KEY_LEFT, normal, app),
            Some(b"\x1bOD".to_vec())
        );
    }

    #[test]
    fn control_and_alt_combinations_map_to_control_bytes() {
        assert_eq!(
            translate_key('c' as u32, ctrl(), Modes::default()),
            Some(vec![0x03])
        );
        assert_eq!(
            translate_key('C' as u32, ctrl(), Modes::default()),
            Some(vec![0x03])
        );
        assert_eq!(
            translate_key(' ' as u32, ctrl(), Modes::default()),
            Some(vec![0x00])
        );
        assert_eq!(
            translate_key('[' as u32, ctrl(), Modes::default()),
            Some(vec![0x1b])
        );
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        assert_eq!(
            translate_key('b' as u32, alt, Modes::default()),
            Some(b"\x1bb".to_vec())
        );
    }

    #[test]
    fn shift_tab_and_function_keys_emit_sequences() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(
            translate_key(KEY_TAB, shift, Modes::default()),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            translate_key(KEY_F1, Modifiers::default(), Modes::default()),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            translate_key(KEY_F5, Modifiers::default(), Modes::default()),
            Some(b"\x1b[15~".to_vec())
        );
        assert_eq!(
            translate_key(KEY_F12, Modifiers::default(), Modes::default()),
            Some(b"\x1b[24~".to_vec())
        );
    }

    #[test]
    fn super_modified_keys_are_left_to_the_desktop() {
        let super_key = Modifiers {
            super_key: true,
            ..Modifiers::default()
        };
        assert_eq!(translate_key('a' as u32, super_key, Modes::default()), None);
    }

    #[test]
    fn modifier_keys_are_not_sent_as_text() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(translate_key(0xffe1, shift, Modes::default()), None);
        assert_eq!(translate_key(0xffe2, shift, Modes::default()), None);
        assert_eq!(translate_key(0xffe3, ctrl(), Modes::default()), None);
        assert_eq!(
            translate_key(0xffe9, Modifiers::default(), Modes::default()),
            None
        );
        assert_eq!(
            translate_key(0xffeb, Modifiers::default(), Modes::default()),
            None
        );
        assert_eq!(
            translate_key(0xfe03, Modifiers::default(), Modes::default()),
            None
        );
    }

    #[test]
    fn shifted_letters_are_sent_once_without_modifier_text() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(
            translate_key('A' as u32, shift, Modes::default()),
            Some(b"A".to_vec())
        );
        assert_eq!(
            translate_key('A' as u32, Modifiers::default(), Modes::default()),
            Some(b"A".to_vec())
        );
    }
}
