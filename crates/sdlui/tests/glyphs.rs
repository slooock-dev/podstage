//! The bundled font has no fallback: a character it lacks draws as a box,
//! silently. Every character of the string literals of the client, the
//! stream overlay, the launcher and this crate, and of their German
//! entries, is in both faces.

use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use podstage_sdlui::sdl3::iostream::IOStream;
use podstage_sdlui::tr;
use podstage_testkit::covers;

/// One test at a time holds SDL_ttf: `ttf::init` returns to a second
/// thread while the first one's `TTF_Init` still runs, and its fonts then
/// fail with "Library not initialized".
fn ttf_alone() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The string literals of `source`, comment lines skipped, `\u{..}`
/// escapes decoded and every other escape dropped.
fn literals(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    let code: String = source
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c {
            // A char literal of a quote opens no string.
            '\'' if chars.as_str().starts_with("\"'") => {
                chars.nth(1);
            }
            '"' => {
                let mut literal = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if chars.next() == Some('u') {
                                let hex: String =
                                    chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                                literal.extend(
                                    u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32),
                                );
                            }
                        }
                        c => literal.push(c),
                    }
                }
                found.push(literal);
            }
            _ => {}
        }
    }
    found
}

fn sources(dir: &Path, into: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs") {
            into.push(fs::read_to_string(path).unwrap());
        }
    }
}

#[test]
fn every_character_of_the_labels_is_in_the_bundled_font() {
    covers!("F-LCH-07");
    let _alone = ttf_alone();
    let ttf = podstage_sdlui::sdl3::ttf::init().unwrap();
    let fonts = podstage_sdlui::paint::faces().map(|face| {
        ttf.load_font_from_iostream(IOStream::from_bytes(face).unwrap(), 24.0)
            .unwrap()
    });
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in ["src", "../launcher/src", "../remote/src", "../play/src"] {
        sources(&here.join(dir), &mut files);
    }
    let mut missing = Vec::new();
    let mut seen = 0;
    for literal in files.iter().flat_map(|f| literals(f)) {
        seen += 1;
        for text in [tr("de", &literal, &[]), literal] {
            for c in text.chars().filter(|c| !c.is_control()) {
                if fonts.iter().any(|f| f.find_glyph(c).is_none()) {
                    missing.push(format!("U+{:04X} in {text:?}", u32::from(c)));
                }
            }
        }
    }
    assert!(seen > 100, "the scan reads the sources: {seen}");
    assert!(missing.is_empty(), "{missing:#?}");
}

#[test]
fn line_height_holds_a_line_of_the_font() {
    covers!("F-LCH-02");
    let _alone = ttf_alone();
    let ttf = podstage_sdlui::sdl3::ttf::init().unwrap();
    for face in podstage_sdlui::paint::faces() {
        for size in 12..=96u16 {
            let font = ttf
                .load_font_from_iostream(IOStream::from_bytes(face).unwrap(), f32::from(size))
                .unwrap();
            let line = podstage_sdlui::line_height(f32::from(size));
            assert!(
                line >= font.height() as f32 && line <= font.height() as f32 + 2.0,
                "{size}: {line} for {}",
                font.height()
            );
        }
    }
}
