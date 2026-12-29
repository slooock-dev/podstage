//! Why the capability probe found no codec, read from its failed checks:
//! the cause a start and every ticket name instead of blaming the GPU.

use podstage_proto::host::{ProbeCause, ProbeProblem};

/// The stream library's check that creates the encoder's GPU device.
const VULKAN: &str = "Vulkan";
/// Its check that asks that device for encode profiles.
const CODECS: &str = "Codecs";
/// The text of a failed device creation, in the check's message.
const CREATE_DEVICE: &str = "vkCreateDevice";

/// The cause for a probe that found `codecs`, `failed` its failed checks
/// as (name, message) in probe order; None while a codec was found. A
/// failed check whose message names `vkCreateDevice` is `gpu_device`:
/// the device could not be created, as when another program holds the
/// GPU's memory. A failed Vulkan check otherwise is `failed` with its
/// text: the codec probe needs that device. Else `no_encoder`, with the
/// codec check's text, or none. The names are the stream library's
/// (`healthcheck.rs`); a renamed check reads as `no_encoder`.
pub fn problem<'a>(
    codecs: u32,
    failed: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<ProbeProblem> {
    if codecs != 0 {
        return None;
    }
    let failed: Vec<(&str, &str)> = failed.into_iter().collect();
    let found = |cause: ProbeCause, check: Option<&(&str, &str)>| ProbeProblem {
        cause: cause.into(),
        detail: check
            .map(|&(name, message)| detail(name, message))
            .unwrap_or_default(),
    };
    if let Some(check) = failed.iter().find(|(_, m)| m.contains(CREATE_DEVICE)) {
        return Some(found(ProbeCause::GpuDevice, Some(check)));
    }
    if let Some(check) = failed.iter().find(|(n, _)| *n == VULKAN) {
        return Some(found(ProbeCause::Failed, Some(check)));
    }
    let codecs = failed.iter().find(|(n, _)| *n == CODECS);
    Some(found(ProbeCause::NoEncoder, codecs))
}

/// `name: <first line of the message>`, the message's indent and hints
/// left out.
fn detail(name: &str, message: &str) -> String {
    match message.lines().map(str::trim).find(|l| !l.is_empty()) {
        Some(line) => format!("{name}: {line}"),
        None => name.to_owned(),
    }
}
