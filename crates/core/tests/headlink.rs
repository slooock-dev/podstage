//! The head and a Moonlight device's calls (0.11 design 6.2, 6.3, 6.8):
//! the head link's proof and bounds, the identity made once, the caps
//! probed per image, what the head is told, and a device's launch,
//! resume and quit through the ordinary start. The head is the testkit's
//! fake on a real socket, the streamer its fake, podman the fake table.

use podstage_testkit::session_scene as scene;

#[path = "headlink/host.rs"]
mod host;
#[path = "headlink/idle.rs"]
mod idle;
#[path = "headlink/launch.rs"]
mod launch;
#[path = "headlink/revoke.rs"]
mod revoke;
#[path = "headlink/support.rs"]
pub(crate) mod support;
