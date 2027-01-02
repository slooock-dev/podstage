//! `HelloAnswer.probe`: why a streamer's capability probe found no codec,
//! the samples of `ProbeProblem` and how a hello reads it.

use podstage_proto::host::{Capabilities, HelloAnswer, Mode, Open, ProbeCause, ProbeProblem};
use podstage_testkit::covers;
use serde_json::json;

use super::{Sample, contract, hello_answer, mode, sample};

/// The full sample of `Mode`: a rate that is no whole one.
pub(crate) fn exact_mode() -> Mode {
    Mode {
        fps_millihz: Some(59_940),
        ..mode()
    }
}

/// The probe's failed check as the streamer names it when the GPU device
/// could not be created.
pub(crate) fn device_failed() -> ProbeProblem {
    ProbeProblem {
        cause: ProbeCause::GpuDevice.into(),
        detail:
            "Vulkan: Failed to initialize Vulkan: vkCreateDevice failed: ERROR_OUT_OF_DEVICE_MEMORY"
                .into(),
    }
}

/// `ProbeProblem`: the device that could not be created, and a probe
/// without a failed check.
pub(crate) fn sample_problem() -> Sample {
    sample(
        "ProbeProblem",
        device_failed(),
        ProbeProblem {
            cause: ProbeCause::NoEncoder.into(),
            detail: String::new(),
        },
    )
}

/// A streamer whose probe found no codec: codecs 0 and the probe's cause.
pub(crate) fn hello_no_codec() -> HelloAnswer {
    HelloAnswer {
        capabilities: Capabilities {
            codecs: 0,
            hdr: false,
            pyrowave: false,
            fps_millihz: false,
            own_guide: false,
            sealed: false,
            beside: false,
        },
        probe: Some(device_failed()),
        ..hello_answer()
    }
}

#[test]
fn test_hello_probe_names_the_cause_and_reads_leniently() {
    covers!("R-HST-01");
    let c = contract();
    let causes: Vec<&str> = ProbeCause::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(c.enums["ProbeCause"], causes);
    // The streamer sends probe only with codecs 0; the head never.
    let line = serde_json::to_value(hello_no_codec()).unwrap();
    assert_eq!(line["capabilities"]["codecs"], 0);
    assert_eq!(line["probe"]["cause"], "gpu_device");
    assert!(
        line["probe"]["detail"]
            .as_str()
            .unwrap()
            .contains("vkCreateDevice")
    );
    let plain = serde_json::to_value(hello_answer()).unwrap();
    assert!(plain.get("probe").is_none(), "{plain}");
    // An older streamer sends no probe: none, the hello still reads.
    let read: HelloAnswer = serde_json::from_value(plain).unwrap();
    assert_eq!(read.probe, None);
    // A cause a newer streamer added reads as unknown, a missing detail
    // as empty: neither fails the hello, and with it the start.
    let mut newer = line.clone();
    newer["probe"] = json!({"cause": "gpu_lost"});
    let read: HelloAnswer = serde_json::from_value(newer).unwrap();
    let probe = read.probe.unwrap();
    assert_eq!(probe.cause, Open::Unknown("gpu_lost".to_owned()));
    assert_eq!(probe.detail, "");
}
