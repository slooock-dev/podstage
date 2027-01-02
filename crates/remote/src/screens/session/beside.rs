//! A stream beside the device that plays a sandbox, on its session page:
//! whom it would join, the two ways to, and what became of it.

use podstage_proto::Sid;
use podstage_proto::host::{Over, Sends};
use podstage_sdlui::tr;
use podstage_sdlui::widgets::color;

use crate::flow::{Note, Status, running_stream};
use crate::screens::App;

pub(super) fn label(lang: &str, sends: Sends) -> String {
    match sends {
        Sends::Watch => tr(lang, "Watch", &[]),
        Sends::Pads => tr(lang, "Play along", &[]),
    }
}

/// The sentence of `note`.
pub(crate) fn text(lang: &str, sandbox: &Sid, note: &Note) -> (String, color::Color) {
    let sandbox = ("sandbox", sandbox.as_str());
    match note {
        Note::Asked(device) => {
            let text = tr(lang, "Asking {device} ...", &[("device", device)]);
            (text, color::SECONDARY)
        }
        Note::Declined(device) => {
            let device = [("device", device.as_str())];
            let text = tr(lang, "{device} does not let this device in.", &device);
            (text, color::DANGER)
        }
        Note::Unanswered(device) => {
            let text = tr(lang, "{device} did not answer.", &[("device", device)]);
            (text, color::DANGER)
        }
        Note::NoPlace => {
            let text = tr(lang, "{sandbox} takes no second device now.", &[sandbox]);
            (text, color::DANGER)
        }
        Note::Hdr => {
            let text = tr(
                lang,
                "{sandbox} streams HDR, and this device joins only with HDR too.",
                &[sandbox],
            );
            (text, color::DANGER)
        }
        Note::Over(why, device) => (
            over(lang, *why, &[("device", device), sandbox]),
            color::TEXT,
        ),
    }
}

/// Why its stream is over, where the host said it.
fn over(lang: &str, why: Option<Over>, args: &[(&str, &str)]) -> String {
    match why {
        Some(Over::Player) => tr(lang, "{device} ended the stream for this device.", args),
        Some(Over::Left) => tr(lang, "{device} no longer plays {sandbox}.", args),
        Some(Over::Taken) => tr(lang, "Another device plays {sandbox} now.", args),
        Some(Over::Right) => tr(lang, "This device may not open {sandbox}.", args),
        Some(Over::Ended) => tr(lang, "The session ended on the host.", args),
        None => tr(lang, "The stream for this device ended.", args),
    }
}

impl App {
    /// The device whose player this one can ask to join `sid` now. Not while
    /// a flow of this client runs.
    pub(super) fn joins(&self, sid: &Sid) -> Option<&str> {
        let pc = self.host();
        if self.busy_with(pc.key, sid) {
            return None;
        }
        let stream = running_stream(pc.state.as_ref()?, sid)?;
        stream.device.as_deref().filter(|_| stream.can_join)
    }

    /// Whether `status` says that the player left, while one plays again.
    pub(super) fn plays_again(&self, sid: &Sid, status: &Status) -> bool {
        let left = matches!(status, Status::Beside(Note::Over(Some(Over::Left), _)));
        left && self.joins(sid).is_some()
    }

    /// Who has it, above the ways to join; a line of the same device says so
    /// already.
    pub(super) fn joins_line(
        &self,
        sid: &Sid,
        status: Option<&Status>,
    ) -> Option<(String, color::Color)> {
        let device = self.joins(sid)?;
        if matches!(status, Some(Status::InUse(_))) {
            return None;
        }
        let args = [("sandbox", sid.as_str()), ("device", device)];
        let line = tr(self.lang(), "{sandbox} is in use by {device}.", &args);
        Some((line, color::TEXT))
    }
}
