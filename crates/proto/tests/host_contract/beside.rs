//! The device beside the one that plays: in a `prepare` and in the state.

use podstage_proto::host::{Beside, Guest, Sends};

use super::{Sample, sample};

pub(super) fn beside() -> Beside {
    Beside {
        name: "Phone".into(),
        sends: Sends::Pads,
    }
}

pub(super) fn guest() -> Guest {
    Guest {
        device: "cd".repeat(8),
        sends: Sends::Watch.into(),
    }
}

pub(super) fn sample_beside() -> Sample {
    sample("Beside", beside(), beside())
}

pub(super) fn sample_guest() -> Sample {
    sample("Guest", guest(), guest())
}
