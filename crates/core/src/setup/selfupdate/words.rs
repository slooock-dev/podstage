//! Why there is no update by button, and why one came to nothing: the
//! sentences Setup and the client show, keys of the catalog.

use serde::{Deserialize, Serialize};

/// What keeps a release from being installed from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// The service does not run from an AppImage.
    NoAppimage,
    /// The unit starts another copy, or this process is not the unit's.
    OtherUnit,
    /// The folder of the AppImage takes no new file or is open to everybody,
    /// or the AppImage is a link.
    Folder,
    /// The release does not hold its AppImage and the checksum yet.
    Incomplete,
    /// It was tried and did not start.
    Failed,
}

impl Block {
    pub fn sentence(self) -> &'static str {
        match self {
            Block::NoAppimage => crate::tr_key!("podstage does not run from an AppImage."),
            Block::OtherUnit => {
                crate::tr_key!("This AppImage is not the one the podstage service starts.")
            }
            Block::Folder => {
                crate::tr_key!("podstage cannot put a new file into the folder of its AppImage.")
            }
            Block::Incomplete => crate::tr_key!("This release is not complete yet."),
            Block::Failed => crate::tr_key!("This version did not start here before."),
        }
    }
}

/// Why a change of the version came to nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// The other version did not say who it is in time.
    NoAnswer,
    /// The user manager refused, or the disk did.
    NotStarted,
    /// Cut short: the power, the end of the login session, or a disk that
    /// took nothing.
    Interrupted,
    /// A session or a job was in the way.
    InUse,
}

impl Failure {
    /// Whether it says nothing about the version, which may be tried again.
    pub(super) fn again(self) -> bool {
        matches!(self, Failure::Interrupted | Failure::InUse)
    }

    pub fn sentence(self) -> &'static str {
        match self {
            Failure::NoAnswer => crate::tr_key!(
                "It did not answer. The version before runs again, with its settings and devices."
            ),
            Failure::NotStarted => crate::tr_key!(
                "It could not be started. The version before runs again, with its settings and devices."
            ),
            Failure::Interrupted => crate::tr_key!(
                "The change was interrupted. The version before runs again, with its settings and devices."
            ),
            Failure::InUse => {
                crate::tr_key!("A session or a job came in between. Nothing was changed.")
            }
        }
    }
}
