//! The keyboard shortcuts of the client, and what pasting sends: the text
//! of this device's clipboard, typed into the session. Nothing of the
//! clipboard goes out without the shortcut, and nothing comes back.

use podstage_sdlui::sdl3::keyboard::{Mod, Scancode};

/// The longest text a paste types, in bytes: the session gets it key by
/// key, and a book copied by mistake would type for minutes.
pub const PASTE_MAX: usize = 4096;

/// A shortcut with Ctrl+Alt+Shift, which the host never sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chord {
    /// M: the overlay.
    Menu,
    /// V: types the clipboard's text.
    Paste,
}

pub fn chord(sc: Scancode, held: Mod) -> Option<Chord> {
    let all = [
        Mod::LCTRLMOD | Mod::RCTRLMOD,
        Mod::LALTMOD | Mod::RALTMOD,
        Mod::LSHIFTMOD | Mod::RSHIFTMOD,
    ];
    if !all.iter().all(|m| held.intersects(*m)) {
        return None;
    }
    match sc {
        Scancode::M => Some(Chord::Menu),
        Scancode::V => Some(Chord::Paste),
        _ => None,
    }
}

/// What a paste of `text` types: one kind of line end, none at the end (it
/// would press Enter), no control characters but tab and line end. None for
/// nothing, and for more than [`PASTE_MAX`]: half a text helps nobody.
pub fn typed(text: &str) -> Option<String> {
    let text: String = text
        .trim_end_matches(['\n', '\r'])
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    (!text.is_empty() && text.len() <= PASTE_MAX).then_some(text)
}
