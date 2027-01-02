//! The Stream screen (F-RMT-09): the stream settings of the signed-in host,
//! one row each. Up and Down pick a row, Left and Right move its value,
//! Confirm steps it on (the bitrate: to Automatic and back), Back returns to
//! the tiles. Each change is saved at once, so a page change by a flow or a
//! sign-out loses none.

use podstage_proto::api::{BITRATE_KBPS, StreamMode};
use podstage_sdlui::theme::{S8, S12, S16, S24};
use podstage_sdlui::widgets::{Button, Progress, Text, color};
use podstage_sdlui::{Action, Bind, Dir, Frame, Hints, Id, Rect, tr};

use super::pc::Key;
use super::{App, Msg, Page, SECONDARY_H, Tiles, column, heading_at, left, paragraph, step};
use crate::flow;
use crate::stream::{
    Audio, Codec, Field, Resolution, Shift, StreamSettings, no_common_codec, offered_codecs,
    used_codec,
};

/// The width of a row's name beside a bar.
const LABEL_W: f32 = 180.0;
/// The width of a row's value with its arrows, at the row's right end:
/// "Automatic (from the device)" fits between them.
const VALUE_W: f32 = 340.0;
/// The same for a switch, centred below the others' values: its name may be
/// a sentence.
const SWITCH_W: f32 = 160.0;

pub struct StreamPage {
    /// The host the settings are for.
    pub(super) host: Key,
    pub focus: usize,
    /// The HDR row shows: this screen has HDR on and the host offers it.
    pub hdr: bool,
    /// The codecs `podstage-play` decodes; none until it answered.
    pub decoders: Option<Vec<Codec>>,
    /// The tiles it was opened from, shown again by Back.
    tiles: Tiles,
}

impl StreamPage {
    pub(super) fn point(&mut self, id: Id) {
        self.focus = id.min(Field::shown(self.hdr).len() - 1);
    }

    fn field(&self) -> Field {
        let shown = Field::shown(self.hdr);
        shown[self.focus.min(shown.len() - 1)]
    }
}

pub(super) fn no_codec_text(lang: &str) -> String {
    tr(
        lang,
        "This device can decode none of the codecs the host encodes.",
        &[],
    )
}

fn on_off(lang: &str, on: bool) -> String {
    if on {
        tr(lang, "On", &[])
    } else {
        tr(lang, "Off", &[])
    }
}

/// The arrows around a focused value: Left and Right move it.
fn arrows(f: &mut Frame, at: Rect) {
    let mid = at.y + at.h / 2.0;
    let (l, r) = (at.x + S8, at.x + at.w - S8);
    f.triangle(
        [(l, mid), (l + 8.0, mid - 7.0), (l + 8.0, mid + 7.0)],
        color::SECONDARY,
    );
    f.triangle(
        [(r, mid), (r - 8.0, mid - 7.0), (r - 8.0, mid + 7.0)],
        color::SECONDARY,
    );
}

/// One row of settings: its name, its value at the right end.
pub(super) fn setting(f: &mut Frame, row: Rect, id: Id, name: &str, value: &str, focused: bool) {
    setting_in(f, row, id, (name, value), VALUE_W, focused);
}

/// A row whose value and arrows take `width`, around the same middle.
fn setting_in(f: &mut Frame, row: Rect, id: Id, texts: (&str, &str), width: f32, focused: bool) {
    let (name, value) = texts;
    f.button(row, id, &Button::new("").focused(focused));
    let mid = row.x + row.w - S24 - VALUE_W / 2.0;
    let at = Rect::new(mid - width / 2.0, row.y, width, row.h);
    let label = Rect::new(row.x + S24, row.y, at.x - row.x - S24, row.h);
    f.text_mid(label, &Text::new(name).semibold());
    f.text_mid(at, &Text::new(value).centered());
    if focused {
        arrows(f, at);
    }
}

impl App {
    /// Opens the Stream screen of `host` from the tiles and asks
    /// `podstage-play` which codecs it decodes.
    pub(super) fn open_stream(&mut self, host: Key) {
        let page = std::mem::replace(&mut self.page, Page::Missing(Vec::new()));
        let Page::Tiles(tiles) = page else {
            self.page = page;
            return;
        };
        let offered = |pc: &super::Pc| pc.state.as_ref().is_some_and(|s| s.host.hdr);
        let hdr = self.env.hdr && self.pc(host).is_some_and(offered);
        self.go(Page::Stream(StreamPage {
            host,
            focus: 0,
            hdr,
            decoders: None,
            tiles,
        }));
        let player = self.env.player.clone();
        self.call(move || Msg::Decoders(player.decoders()));
    }

    fn close_stream(&mut self) {
        let page = std::mem::replace(&mut self.page, Page::Missing(Vec::new()));
        let Page::Stream(stream) = page else {
            self.page = page;
            return;
        };
        self.back_to(stream.tiles);
    }

    /// The tiles a page was opened from, up to date again.
    pub(super) fn back_to(&mut self, tiles: Tiles) {
        self.go(Page::Tiles(tiles));
        self.list_all();
        for pc in &mut self.pcs {
            pc.polled_ms = None;
        }
    }

    /// The settings of the page's host.
    fn settings(&self) -> StreamSettings {
        self.state.stream_of(&self.host().base)
    }

    /// The mode of the next stream of the sandbox whose tile is selected:
    /// a running stream resumes with its own.
    fn next_mode(&self, s: &StreamSettings) -> StreamMode {
        let running = match (&self.page, &self.host().state) {
            (Page::Stream(page), Some(state)) => page
                .tiles
                .selected()
                .and_then(|sid| flow::running_stream(state, &sid))
                .and_then(|stream| stream.mode.as_ref()),
            _ => None,
        };
        s.next_mode(&self.env.mode, running)
    }

    pub(super) fn on_stream(&mut self, a: &Action) {
        let Page::Stream(page) = &mut self.page else {
            return;
        };
        let by = match a {
            Action::Back => return self.close_stream(),
            Action::Move(Dir::Up | Dir::Down) => {
                return step(&mut page.focus, Field::shown(page.hdr).len(), a);
            }
            Action::Move(Dir::Left) => Shift::Back,
            Action::Move(Dir::Right) => Shift::On,
            Action::Confirm => Shift::Press,
            _ => return,
        };
        let field = page.field();
        let decoders = page.decoders.clone().unwrap_or_default();
        let codecs = offered_codecs(&decoders, self.settings().host_codecs);
        let next = self.next_mode(&self.settings());
        let host = self.host().base.clone();
        let stream = self.state.stream_mut(&host);
        let before = stream.clone();
        stream.shift(field, by, &next, &codecs);
        if *stream != before {
            self.save();
        }
    }

    pub(super) fn stream_hints(&self, page: &StreamPage, h: Hints) -> Hints {
        let lang = self.lang();
        let manual = self.settings().bitrate_mbps.is_some();
        let confirm = if page.field() == Field::Bitrate && manual {
            tr(lang, "Automatic", &[])
        } else {
            tr(lang, "Change", &[])
        };
        h.on(Bind::Confirm, confirm)
            .on(Bind::Back, tr(lang, "Back", &[]))
    }

    fn field_name(&self, field: Field) -> String {
        let lang = self.lang();
        match field {
            Field::Resolution => tr(lang, "Resolution", &[]),
            Field::FrameRate => tr(lang, "Frame rate", &[]),
            Field::Bitrate => tr(lang, "Bitrate", &[]),
            Field::AdaptiveBitrate => tr(lang, "Lower the picture on a bad network", &[]),
            Field::Codec => tr(lang, "Codec", &[]),
            Field::Hdr => tr(lang, "HDR", &[]),
            Field::Audio => tr(lang, "Audio", &[]),
            Field::VSync => tr(lang, "V-Sync", &[]),
        }
    }

    /// The value the open Stream screen shows for `field`; none on another
    /// page.
    pub fn stream_value(&self, field: Field) -> Option<String> {
        let Page::Stream(page) = &self.page else {
            return None;
        };
        let decoders = page.decoders.as_deref();
        Some(self.field_value(field, &self.settings(), decoders))
    }

    /// The line of the open Stream screen when no stream can show a
    /// picture.
    pub fn stream_warning(&self) -> Option<String> {
        let Page::Stream(page) = &self.page else {
            return None;
        };
        let device = page.decoders.as_deref().unwrap_or_default();
        no_common_codec(device, self.settings().host_codecs).then(|| no_codec_text(self.lang()))
    }

    /// The line of the open Stream screen for a Deck whose controller only
    /// Steam reads.
    pub fn stream_note(&self) -> Option<String> {
        matches!(self.page, Page::Stream(_))
            .then(|| self.steams_pad_note())
            .flatten()
    }

    pub(super) fn steams_pad_note(&self) -> Option<String> {
        self.env.steams_pad.then(|| {
            tr(
                self.lang(),
                "Trackpads, back buttons and gyro reach the session with Steam Input off for podstage.",
                &[],
            )
        })
    }

    fn field_value(&self, field: Field, s: &StreamSettings, decoders: Option<&[Codec]>) -> String {
        let lang = self.lang();
        let device = || tr(lang, "Automatic (from the device)", &[]);
        match field {
            Field::Resolution => match s.resolution {
                Resolution::Auto => device(),
                Resolution::P2160 => "4K".to_owned(),
                r => r.size().map_or_else(device, |(_, h)| format!("{h}p")),
            },
            Field::FrameRate => s.fps.fps().map_or_else(device, |n| n.to_string()),
            Field::Bitrate => {
                let rate = s.bitrate_mbps_for(&self.next_mode(s)).to_string();
                match s.bitrate_mbps {
                    None => tr(lang, "Automatic ({rate} Mbit/s)", &[("rate", &rate)]),
                    Some(_) => tr(lang, "{rate} Mbit/s", &[("rate", &rate)]),
                }
            }
            // The stored codec while podstage-play named no decoders: the
            // connect passes it on.
            Field::Codec => match decoders.filter(|d| !d.is_empty()).map_or(s.codec, |d| {
                used_codec(s.codec, &offered_codecs(d, s.host_codecs))
            }) {
                Codec::Auto => tr(lang, "Automatic", &[]),
                codec => codec.label().to_owned(),
            },
            Field::Audio => match s.audio {
                Audio::Stereo => tr(lang, "Stereo", &[]),
                other => other.name().to_owned(),
            },
            Field::Hdr if s.hdr => tr(lang, "Automatic", &[]),
            Field::Hdr => tr(lang, "Off", &[]),
            Field::AdaptiveBitrate => on_off(lang, s.adaptive_bitrate),
            Field::VSync => on_off(lang, s.vsync),
        }
    }

    pub(super) fn view_stream(&self, page: &StreamPage, f: &mut Frame) {
        let lang = self.lang();
        let s = self.settings();
        let rows: Vec<(Field, String, String)> = Field::shown(page.hdr)
            .into_iter()
            .map(|field| {
                let value = self.field_value(field, &s, page.decoders.as_deref());
                (field, self.field_name(field), value)
            })
            .collect();
        let rate = s.bitrate_mbps_for(&self.next_mode(&s)) as f32 * 1000.0;
        let (low, high) = (*BITRATE_KBPS.start() as f32, *BITRATE_KBPS.end() as f32);
        let share = (rate - low) / (high - low);
        super::page(f, |f, top| {
            let mut y = heading_at(f, top, &tr(lang, "Stream", &[]));
            let note = if self.several() {
                tr(
                    lang,
                    "For {host}, from the next connection.",
                    &[("host", &self.pc_name(self.host()))],
                )
            } else {
                tr(lang, "Applies from the next connection.", &[])
            };
            y = paragraph(f, y, &note, color::SECONDARY) + S8;
            if let Some(none) = self.stream_warning() {
                y = paragraph(f, y, &none, color::DANGER) + S8;
            }
            if let Some(note) = self.stream_note() {
                y = paragraph(f, y, &note, color::SECONDARY) + S8;
            }
            for (i, (field, name, value)) in rows.iter().enumerate() {
                let row = Rect::new(left(f), y, column(f), SECONDARY_H);
                let focused = i == page.focus;
                let width = match field {
                    Field::AdaptiveBitrate | Field::VSync => SWITCH_W,
                    _ => VALUE_W,
                };
                setting_in(f, row, i, (name, value), width, focused);
                if *field == Field::Bitrate {
                    let x = row.x + S24 + LABEL_W + S16;
                    let end = row.x + row.w - S24 - VALUE_W - S16;
                    let bar = Rect::new(x, row.y + row.h / 2.0 - 3.0, end - x, 6.0);
                    f.progress(bar, &Progress::Done(share));
                }
                y += SECONDARY_H + S12;
            }
            y - S12
        });
    }
}
