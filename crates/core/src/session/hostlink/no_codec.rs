//! The refusal of a session whose streamer's probe found no codec, and
//! the one place its extras are written and read: `probe_cause` and
//! `probe_detail`, the `ErrorExtra` keys a `gpu_unknown` refusal carries
//! to every surface. The cause crosses as `ProbeCause`'s serde text,
//! written by [`refusal`] and read back through the typed `ErrorExtra`
//! ([`problem`], [`problem_of`]). A surface that read the keys any other
//! way would word an unknown or renamed cause as no encoder, silently.

use podstage_proto::codes::ErrorExtra;
use podstage_proto::host::{Open, ProbeCause, ProbeProblem};
use podstage_proto::{Code, Sid};
use serde_json::Value;

use crate::error::Error;
use crate::i18n::tr;

/// The extra that names the probe's cause.
const PROBE_CAUSE: &str = "probe_cause";
/// The extra that carries the probe's failed check
/// (`ProbeProblem.detail`), the streamer's English text.
const PROBE_DETAIL: &str = "probe_detail";

/// The refusal of `sid`'s session whose streamer's probe found no codec
/// (`hello.capabilities.codecs` 0, `probe` the hello's): `Code::GpuUnknown`
/// with the probe's cause in English, the sandbox, the cause and its
/// detail as extras. Without a probe (a streamer before it) the cause
/// reads as no encoder. Nothing streams from such a session: a start
/// fails with it and stops its container, a ticket is refused with it.
pub fn refusal(sid: &Sid, probe: Option<&ProbeProblem>) -> Error {
    let problem = probe.cloned().unwrap_or_else(|| ProbeProblem {
        cause: ProbeCause::NoEncoder.into(),
        detail: String::new(),
    });
    let cause = match &problem.cause {
        Open::Known(c) => Value::from(c.as_str()),
        Open::Unknown(text) => Value::from(text.as_str()),
    };
    Error::new(Code::GpuUnknown, sentence("en", sid.as_str(), &problem))
        .with("sandbox", sid.as_str())
        .with(PROBE_CAUSE, cause)
        .with(PROBE_DETAIL, problem.detail)
}

/// The probe a refusal's extras name, as a client reads them (`ApiError`
/// or `Job.extra`); None without `probe_cause`.
pub fn problem(extra: &ErrorExtra) -> Option<ProbeProblem> {
    let cause = extra.probe_cause.clone()?;
    Some(ProbeProblem {
        cause,
        detail: extra.probe_detail.clone().unwrap_or_default(),
    })
}

/// [`problem`] of an error before it crossed: only `Code::GpuUnknown`
/// carries the keys; malformed ones name no probe.
pub fn problem_of(e: &Error) -> Option<ProbeProblem> {
    if e.code != Code::GpuUnknown {
        return None;
    }
    problem(&ErrorExtra::from_map(&e.extra).ok()?)
}

/// The sentence of a no-codec refusal of `sandbox` in `lang`: the GPU
/// device that could not be opened (another program may hold its
/// memory), no encoder, or the failed check named by its detail; a cause
/// this build does not know reads as a failed check.
pub fn sentence(lang: &str, sandbox: &str, problem: &ProbeProblem) -> String {
    let args = [("sandbox", sandbox), ("detail", problem.detail.as_str())];
    match problem.cause.known() {
        Some(ProbeCause::GpuDevice) => tr(
            lang,
            "{sandbox} cannot stream: the GPU device could not be opened, another program may hold its memory.",
            &args,
        ),
        Some(ProbeCause::NoEncoder) => tr(
            lang,
            "{sandbox} cannot stream: the GPU offers no video encoder podstage uses.",
            &args,
        ),
        _ if problem.detail.is_empty() => tr(
            lang,
            "{sandbox} cannot stream: a GPU check of its streamer failed, see the session log.",
            &args,
        ),
        _ => tr(
            lang,
            "{sandbox} cannot stream: a GPU check of its streamer failed ({detail}).",
            &args,
        ),
    }
}
