//! Everything the core asks of podman and prepares for it: what runs
//! (`calls`), the GPU vendor (`gpu`), the session image (`image`), its
//! build (`renew`) and the prune of its superseded builds (`prune`), the
//! seccomp profile (`seccomp`), the CDI spec (`cdi`), NVIDIA's graphics
//! part on a host without it (`nvidia`), the port probe (`ports`), the CPU
//! weight of the stream (`cgroup`), the group of its input devices
//! (`group`) and the `podman run` arguments of a session (`argv`). No call
//! reads silence from podman as "nothing runs".
//!
//! `LAYERS.toml` counts this folder module as its highest child, the
//! argument builder: a module below that layer names
//! `podman::calls::running`, not the re-export `podman::running`.

pub mod argv;
pub mod calls;
pub mod cdi;
pub mod cgroup;
pub mod gpu;
pub mod group;
pub mod image;
pub mod nvidia;
pub mod ports;
pub mod prune;
pub mod renew;
pub mod seccomp;

pub use self::calls::{Running, running};
