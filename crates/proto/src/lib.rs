//! Shared vocabulary of the podstage crates: codes, ids, error and blocker
//! objects, the contract-file checker. No I/O.

pub mod api;
pub mod codes;
pub mod contract;
pub mod host;
pub mod ids;
pub mod session_files;
pub mod unknown;

pub use codes::{ApiError, Blocker, Code};
pub use ids::{DeviceId, GameId, IdError, Sid};
