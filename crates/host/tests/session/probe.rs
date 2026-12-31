//! Why the capability probe found no codec: the cause read from the
//! failed checks, and the hello that names it.

use moonshine::healthcheck::{Capabilities as Probed, CheckOutcome, CheckResult, HealthReport};
use podstage_host::engine::probe;
use podstage_proto::host::{ProbeCause, ProbeProblem};
use podstage_testkit::covers;

use crate::harness::Harness;

#[test]
fn hello_names_why_the_probe_found_no_codec() {
    covers!("R-HST-02", "F-SES-01");
    let problem = ProbeProblem {
        cause: ProbeCause::GpuDevice.into(),
        detail: "Vulkan: vkCreateDevice failed: ERROR_OUT_OF_DEVICE_MEMORY".to_owned(),
    };
    let h = Harness::start_without_codec(problem);
    let mut c = h.connect();
    let answer = c.ask(r#"{"type":"hello","id":1,"contract":3}"#);
    assert_eq!(answer["capabilities"]["codecs"], 0, "{answer}");
    assert_eq!(answer["probe"]["cause"], "gpu_device", "{answer}");
    assert_eq!(
        answer["probe"]["detail"],
        "Vulkan: vkCreateDevice failed: ERROR_OUT_OF_DEVICE_MEMORY"
    );
    h.finish().expect("streamer");
    // A streamer that found a codec names no probe.
    let h = Harness::start(60);
    let answer = h.connect().ask(r#"{"type":"hello","id":1,"contract":3}"#);
    assert!(answer.get("probe").is_none(), "{answer}");
}

#[test]
fn probe_cause_comes_from_the_failed_checks() {
    covers!("F-SES-01");
    let vulkan = "  Failed to initialize Vulkan: vkCreateDevice failed: ERROR_OUT_OF_DEVICE_MEMORY\n  Ensure Vulkan drivers with video encode support are installed.";
    let skipped = "  Skipped (Vulkan check failed).";
    let cause = |codecs: u32, failed: &[(&str, &str)]| {
        probe::problem(codecs, failed.iter().copied()).map(|p| (p.cause, p.detail))
    };
    // A codec found: no cause, whatever else failed.
    assert_eq!(cause(0x0101, &[("WSI layer", "  missing")]), None);
    // The device could not be created: gpu_device, also when the
    // renderer check names it first and the codec check is skipped.
    for failed in [
        vec![("Vulkan", vulkan), ("Codecs", skipped)],
        vec![
            (
                "Renderer",
                "  vkCreateDevice failed: ERROR_INITIALIZATION_FAILED",
            ),
            ("Vulkan", vulkan),
        ],
    ] {
        let (c, detail) = cause(0, &failed).unwrap();
        assert_eq!(c, ProbeCause::GpuDevice, "{failed:?}");
        assert!(detail.contains("vkCreateDevice failed"), "{detail}");
        assert!(!detail.contains('\n'), "{detail}");
    }
    assert_eq!(
        cause(0, &[("Vulkan", vulkan)]).unwrap().1,
        "Vulkan: Failed to initialize Vulkan: vkCreateDevice failed: ERROR_OUT_OF_DEVICE_MEMORY"
    );
    // Vulkan failed otherwise: failed, with its first line.
    let (c, detail) = cause(
        0,
        &[
            ("Vulkan", "  Failed to initialize Vulkan: no device\n  hint"),
            ("Codecs", skipped),
        ],
    )
    .unwrap();
    assert_eq!(
        (c, detail.as_str()),
        (
            ProbeCause::Failed.into(),
            "Vulkan: Failed to initialize Vulkan: no device"
        )
    );
    // The device opened and no encode profile: no_encoder, also beside
    // a failed check the codec probe does not need.
    let none = "  No video encode codec supported (H.264, HEVC, AV1).";
    for failed in [
        vec![("Codecs", none)],
        vec![("Renderer", "  no EGL"), ("Codecs", none)],
    ] {
        let (c, _) = cause(0, &failed).unwrap();
        assert_eq!(c, ProbeCause::NoEncoder, "{failed:?}");
    }
    assert_eq!(
        cause(0, &[]).unwrap(),
        (ProbeCause::NoEncoder.into(), String::new())
    );
}

fn check(name: &'static str, outcome: CheckOutcome, message: &str) -> CheckResult {
    CheckResult {
        name,
        outcome,
        message: message.to_owned(),
        duration_ms: 0,
    }
}

/// The library's full report with `checks`, on a GPU that encodes `codecs`.
fn report(codecs: u32, checks: Vec<CheckResult>) -> HealthReport {
    HealthReport {
        checks,
        all_fatal_passed: false,
        supported_codecs: codecs,
        hdr_supported: codecs != 0,
        pyrowave_supported: false,
        dma_buf_supported: true,
        gpu_name: "full check".to_owned(),
        duration: std::time::Duration::ZERO,
    }
}

/// Only a failed check of the library's report is a cause: a warning or
/// a passed check with the same name or words is none.
#[test]
fn probe_cause_reads_only_the_failed_checks_of_the_report() {
    covers!("F-SES-01");
    let report = report(
        0,
        vec![
            check("Renderer", CheckOutcome::Warning, "  vkCreateDevice: slow"),
            check("Vulkan", CheckOutcome::Passed, "a GPU"),
            check("Codecs", CheckOutcome::Failed, "  no encode profile"),
            check("Runtime dir", CheckOutcome::Failed, "  not writable"),
        ],
    );
    let failed: Vec<_> = probe::failed(&report).collect();
    assert_eq!(
        failed,
        [
            ("Codecs", "  no encode profile"),
            ("Runtime dir", "  not writable"),
        ]
    );
    let problem = probe::problem(report.supported_codecs, failed).unwrap();
    assert_eq!(problem.cause, ProbeCause::NoEncoder);
    assert_eq!(problem.detail, "Codecs: no encode profile");
}

/// A start whose short probe finds a codec runs no full check, which
/// waits for other programs without a time limit. Without a codec the
/// full check names the cause, and its own answer counts.
#[test]
fn the_full_check_runs_only_without_a_codec() {
    covers!("F-SES-01");
    let short = |codecs| Probed {
        supported_codecs: codecs,
        hdr_supported: false,
        pyrowave_supported: false,
        dma_buf_supported: true,
        gpu_name: "short probe".to_owned(),
    };
    let (probed, problem) = probe::settle(short(0x0101), || panic!("a full check"));
    assert_eq!(probed.supported_codecs, 0x0101);
    assert_eq!(probed.gpu_name, "short probe");
    assert_eq!(problem, None);

    let vulkan = "  vkCreateDevice failed: ERROR_OUT_OF_DEVICE_MEMORY";
    let (probed, problem) = probe::settle(short(0), || {
        report(0, vec![check("Vulkan", CheckOutcome::Failed, vulkan)])
    });
    assert_eq!(probed.supported_codecs, 0);
    assert_eq!(problem.unwrap().cause, ProbeCause::GpuDevice);

    // The GPU had its memory back by then: the start goes on with it.
    let (probed, problem) = probe::settle(short(0), || report(0x0101, Vec::new()));
    assert_eq!(probed.supported_codecs, 0x0101);
    assert!(probed.hdr_supported && probed.dma_buf_supported);
    assert_eq!(problem, None);
}
