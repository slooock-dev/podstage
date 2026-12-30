//! A ticket for a session whose streamer probed no codec: refused before
//! any prepare, naming the probe's cause.

use podstage_core::ops::play;
use podstage_proto::Code;
use podstage_proto::host::ProbeCause;
use podstage_testkit::covers;
use podstage_testkit::fake_streamer::Options;

use super::scene::*;
use super::{ask, restream, running, signed_in, ticket};

#[test]
fn test_a_ticket_of_a_streamer_without_a_codec_names_the_probe_cause() {
    covers!("F-TKT-07", "F-SES-01");
    let s = running(16000);
    let deck = signed_in(&s, "steamdeck");
    // Without a probe (a streamer before the probe field): the missing
    // encoder, never the vendor gate.
    let streamer = restream(&s, |o| Options { codecs: 0, ..o });
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::GpuUnknown, "{e}");
    assert_eq!(
        e.detail,
        "stream-a cannot stream: the GPU offers no video encoder podstage uses."
    );
    assert_eq!(streamer.requests(), ["hello"]);
    let streamer = restream(&s, |o| Options {
        codecs: 0,
        probe: Some(probe_of(ProbeCause::GpuDevice)),
        ..o
    });
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(e.code, Code::GpuUnknown, "{e}");
    assert_eq!(
        e.detail,
        "stream-a cannot stream: the GPU device could not be opened, another program may hold its memory."
    );
    assert_eq!(e.extra["probe_cause"], "gpu_device");
    assert!(
        e.extra["probe_detail"]
            .as_str()
            .unwrap()
            .contains("vkCreateDevice failed")
    );
    assert_eq!(streamer.requests(), ["hello"]);
    // The device's language: the head words it so for Moonlight.
    assert_eq!(
        play::failure(&e, "de").text,
        "stream-a kann nicht streamen: Das GPU-Gerät ließ sich nicht öffnen, womöglich belegt ein anderes Programm seinen Speicher."
    );
    let failed = restream(&s, |o| Options {
        codecs: 0,
        probe: Some(probe_of(ProbeCause::Failed)),
        ..o
    });
    let e = ticket(&s, &deck, ask("stream-a")).unwrap_err();
    assert_eq!(
        play::failure(&e, "de").text,
        "stream-a kann nicht streamen: Eine GPU-Prüfung seines Streamers ist fehlgeschlagen (Vulkan: Failed to initialize Vulkan: no suitable device)."
    );
    assert_eq!(failed.requests(), ["hello"]);
}
