//! Shared vocabulary of the podstage crates: codes, ids, error and blocker
//! objects, the catalog lookup, the contract-file checker. No I/O.

pub mod api;
pub mod codes;
pub mod contract;
pub mod host;
pub mod i18n;
pub mod ids;
pub mod mac;
pub mod session_files;
pub mod stream;
pub mod unknown;

pub use codes::{ApiError, Blocker, Code};
pub use ids::{DeviceId, GameId, IdError, Sid};
pub use mac::Mac;
