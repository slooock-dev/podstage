//! Steam's own files and the facts read from them.

pub mod acf;
pub mod binvdf;
pub mod installed;
pub mod libraries;
pub mod login;
pub mod orders;
pub mod owned;
pub mod procs;
pub mod shared;
pub mod shm;
pub mod vdf;

/// A yes-or-no fact whose source can be unreadable. `Unknown` is not `No`:
/// a caller that guards a destructive step treats it as `Yes` (see
/// [`Fact::possible`]); a caller that only informs may show it as unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    Yes,
    No,
    Unknown,
}

impl Fact {
    /// True for `Yes` and `Unknown`: the answer to give a guard, which must
    /// not proceed on a fact it could not read.
    pub fn possible(self) -> bool {
        self != Fact::No
    }
}
