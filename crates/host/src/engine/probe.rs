//! Why the capability probe found no codec, read from its failed checks:
//! the cause a start and every ticket name instead of blaming the GPU.

use moonshine::healthcheck::{Capabilities, CheckOutcome, HealthReport};
use podstage_proto::host::{ProbeCause, ProbeProblem};

/// The stream library's check that creates the encoder's GPU device.
const VULKAN: &str = "Vulkan";
/// Its check that asks that device for encode profiles.
const CODECS: &str = "Codecs";
/// The text of a failed device creation, in the check's message.
const CREATE_DEVICE: &str = "vkCreateDevice";

/// What the GPU encodes, and the cause when that is nothing. `probed` is
/// the stream library's short probe, which keeps its failed checks to
/// itself. `check` is its full check, asked only when that found no codec:
/// it also runs bwrap and wireplumber without a time limit, and one that
/// hangs would hold up every start. Its answer then counts, also when it
/// finds a codec, as after another program freed the GPU's memory.
pub fn settle(
    probed: Capabilities,
    check: impl FnOnce() -> HealthReport,
) -> (Capabilities, Option<ProbeProblem>) {
    if probed.supported_codecs != 0 {
        return (probed, None);
    }
    let report = check();
    let problem = problem(report.supported_codecs, failed(&report));
    let probed = Capabilities {
        supported_codecs: report.supported_codecs,
        hdr_supported: report.hdr_supported,
        pyrowave_supported: report.pyrowave_supported,
        dma_buf_supported: report.dma_buf_supported,
        gpu_name: report.gpu_name,
    };
    (probed, problem)
}

/// The failed checks of the stream library's report as (name, message), in
/// its order, for [`problem`]; warnings are left out.
pub fn failed(report: &HealthReport) -> impl Iterator<Item = (&str, &str)> {
    let checks = report.checks.iter();
    checks
        .filter(|check| check.outcome == CheckOutcome::Failed)
        .map(|check| (check.name, check.message.as_str()))
}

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
