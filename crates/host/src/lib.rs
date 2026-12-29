//! `podstage-host`: the stream host of the session image, one binary with
//! one mode per subcommand. The modes are library modules so the tests run
//! them in process; the streamer's engine is a trait the tests fake.

pub mod caps;
pub mod engine;
pub mod head;
pub mod identity;
pub mod session;
