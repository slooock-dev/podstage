//! The row of NVIDIA's graphics part, for a host whose driver came without
//! it. A host with its own libraries, or without an NVIDIA driver, has no
//! such row.

use super::{Env, Finding, size_text};
use crate::podman::nvidia::{self, Graphics, Stand};

/// The host is one the row is for.
pub(super) fn lacks(env: &Env) -> bool {
    matches!(nvidia::look(env.ctx, env.host.root()), Graphics::Lacks(_))
}

/// What of the driver's graphics part is missing, and whether podstage has
/// it. Without the 64-bit side a session has no picture, a failure; without
/// the 32-bit one only 32-bit games lose the GPU, a warning.
pub(super) fn graphics(env: &Env) -> Finding {
    let lack = match nvidia::look(env.ctx, env.host.root()) {
        Graphics::Lacks(lack) => lack,
        Graphics::Own => return Finding::ok("the host has NVIDIA's graphics libraries"),
        Graphics::NotAsked => return Finding::ok("no NVIDIA driver runs here"),
    };
    let paths = &env.ctx.paths;
    let version = &lack.version;
    let detail = match nvidia::stand(paths, &lack) {
        Stand::Ready(part) => {
            return Finding::ok(format!(
                "driver {version} without graphics libraries of its own, podstage's fetched \
                 ones are used ({})",
                size_text(nvidia::size(part.dir()))
            ));
        }
        Stand::Absent if lack.lib64 => format!(
            "driver {version} came without its graphics libraries (OpenGL, EGL, Vulkan): \
             no session starts"
        ),
        Stand::Absent => format!(
            "driver {version} came without its 32-bit graphics libraries: 32-bit games run \
             without the GPU"
        ),
        Stand::Stale => {
            let have: Vec<String> = nvidia::fetched(paths)
                .iter()
                .map(ToString::to_string)
                .collect();
            let said = nvidia::failure(paths, version).map_or_else(String::new, |why| {
                format!("; the last try failed: {}", env.said(&why))
            });
            format!(
                "driver {version} runs, podstage's fetched graphics libraries are of {}: the \
                 service fetches the new ones at its start{said}",
                have.join(", ")
            )
        }
    };
    match lack.lib64 {
        true => Finding::fail(detail),
        false => Finding::warn(detail),
    }
}
