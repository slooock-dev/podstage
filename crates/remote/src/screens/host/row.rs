//! The buttons of the sign-in page and the pointer's ids of them.

use podstage_sdlui::Id;

use super::HOSTS_SHOWN;

/// The pointer's id of each row, after the found hosts' own. An id names one
/// row whatever the page lists, so a list that changes under a press never
/// turns it into another row's.
const ADDRESS_ID: Id = HOSTS_SHOWN;
const CODE_ID: Id = ADDRESS_ID + 1;
const DEVICE_ID: Id = CODE_ID + 1;
const SIGN_IN_ID: Id = DEVICE_ID + 1;
const REQUEST_ID: Id = SIGN_IN_ID + 1;
const LEAVE_ID: Id = REQUEST_ID + 1;

/// A button of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Found(usize),
    Address,
    Code,
    Device,
    SignIn,
    Request,
    Leave,
}

impl Row {
    pub(super) fn id(self) -> Id {
        match self {
            Row::Found(n) => n,
            Row::Address => ADDRESS_ID,
            Row::Code => CODE_ID,
            Row::Device => DEVICE_ID,
            Row::SignIn => SIGN_IN_ID,
            Row::Request => REQUEST_ID,
            Row::Leave => LEAVE_ID,
        }
    }
}
