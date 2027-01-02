//! Which decoder takes the stream: the order, the fallback and what each one
//! repairs after a loss. No GPU is needed.

use std::cell::RefCell;
use std::rc::Rc;

use podstage_play::events::Codec;
use podstage_play::ffi::AvDecoder;
use podstage_play::present::Decoded;
use podstage_play::video::{
    AV1_PICTURE, Chain, Decode, Failure, GIVE_WAY_AFTER, Kind, Open, Step, automatic, decoder_name,
    invalidation_codecs,
};
use podstage_testkit::covers;

/// How each fake decoder kind behaves.
#[derive(Clone, Copy)]
enum Fake {
    NoOpen,
    Fails,
    Works,
    /// Refuses the stream, as a GPU without its decoder.
    Refuses,
    /// One picture, then refusals.
    Once,
}

struct FakeOpen {
    kinds: [Fake; 3],
    opened: Rc<RefCell<Vec<Kind>>>,
}

struct FakeDecoder(Fake, u32);

impl Decode for FakeDecoder {
    type Picture = u32;
    fn decode(&mut self, data: &mut Vec<u8>, _idr: bool) -> Result<Option<u32>, Failure> {
        self.1 += 1;
        match (self.0, self.1) {
            (Fake::Works, _) | (Fake::Once, 1) => Ok(Some(data.len() as u32)),
            (Fake::Refuses | Fake::Once, _) => Err(Failure {
                text: "no such decoder".to_owned(),
                refused: true,
            }),
            _ => Err("cannot decode".to_owned().into()),
        }
    }
}

impl Open for FakeOpen {
    type Decoder = FakeDecoder;
    fn open(&self, _codec: Codec, kind: Kind) -> Result<FakeDecoder, String> {
        let at = Kind::ORDER.iter().position(|k| *k == kind).expect("kind");
        match self.kinds[at] {
            Fake::NoOpen => Err(format!("no {kind:?}")),
            f => {
                self.opened.borrow_mut().push(kind);
                Ok(FakeDecoder(f, 0))
            }
        }
    }
}

fn chain(kinds: [Fake; 3]) -> (Option<Chain<FakeOpen>>, Rc<RefCell<Vec<Kind>>>) {
    chain_of(Codec::Hevc, kinds)
}

fn chain_of(codec: Codec, kinds: [Fake; 3]) -> (Option<Chain<FakeOpen>>, Rc<RefCell<Vec<Kind>>>) {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let open = FakeOpen {
        kinds,
        opened: opened.clone(),
    };
    (Chain::new(open, codec), opened)
}

#[test]
fn every_decoder_invalidates_hevc_and_av1_only() {
    covers!("F-PLY-04");
    for kind in Kind::ORDER {
        assert!(!kind.invalidates(Codec::H264), "{kind:?}");
        assert!(kind.invalidates(Codec::Hevc), "{kind:?}");
        assert!(kind.invalidates(Codec::Av1), "{kind:?}");
    }
    assert_eq!(
        invalidation_codecs().collect::<Vec<_>>(),
        [Codec::Hevc, Codec::Av1]
    );
}

#[test]
fn av1_in_hardware_is_ffmpegs_own_decoder() {
    covers!("F-PLY-04");
    for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
        for kind in Kind::ORDER {
            let own = codec == Codec::Av1 && kind != Kind::Software;
            assert_eq!(
                decoder_name(codec, kind),
                own.then_some(c"av1"),
                "{codec:?} {kind:?}"
            );
        }
    }
}

#[test]
fn only_enosys_from_send_packet_is_a_refusal() {
    covers!("F-PLY-04");
    assert!(Failure::send_packet(-38).refused);
    for code in [-5, -11, -22, -0x4144_4E49] {
        assert!(!Failure::send_packet(code).refused, "{code}");
    }
}

/// Whether the GPU decodes AV1 shows at the first key frame only.
#[test]
fn av1_hardware_that_refuses_the_stream_gives_way_at_once() {
    covers!("F-PLY-04");
    let (c, opened) = chain_of(Codec::Av1, [Fake::Refuses, Fake::Refuses, Fake::Works]);
    let mut c = c.expect("chain");
    for next in [Kind::Vulkan, Kind::Software] {
        assert!(matches!(c.submit(&mut vec![1], true), Step::NeedIdr));
        assert_eq!(c.kind(), next);
    }
    assert!(matches!(c.submit(&mut vec![1], true), Step::Picture(1)));
    assert_eq!(*opened.borrow(), Kind::ORDER);

    // H.264 and HEVC wait for GIVE_WAY_AFTER failures.
    for codec in [Codec::H264, Codec::Hevc] {
        let (c, _) = chain_of(codec, [Fake::Refuses, Fake::Works, Fake::Works]);
        let mut c = c.expect("chain");
        c.submit(&mut vec![1], true);
        assert_eq!(c.kind(), Kind::Vaapi, "{codec:?}");
    }
}

/// Any other failure may pass: a capable GPU keeps the stream.
#[test]
fn av1_hardware_that_fails_otherwise_waits_for_the_limit() {
    covers!("F-PLY-04");
    let (c, _) = chain_of(Codec::Av1, [Fake::Fails, Fake::Works, Fake::Works]);
    let mut c = c.expect("chain");
    for _ in 1..GIVE_WAY_AFTER {
        c.submit(&mut vec![1], true);
    }
    assert_eq!(c.kind(), Kind::Vaapi);
    c.submit(&mut vec![1], true);
    assert_eq!(c.kind(), Kind::Vulkan);
}

/// Once a picture came out the GPU decodes the stream: a later refusal is
/// an ordinary failure. The next kind has yielded none, so its refusal
/// counts at once.
#[test]
fn a_picture_holds_the_place_of_its_own_decoder_only() {
    covers!("F-PLY-04");
    let (c, _) = chain_of(Codec::Av1, [Fake::Once, Fake::Refuses, Fake::Works]);
    let mut c = c.expect("chain");
    assert!(matches!(c.submit(&mut vec![1], true), Step::Picture(1)));
    for _ in 1..GIVE_WAY_AFTER {
        c.submit(&mut vec![1], true);
    }
    assert_eq!(c.kind(), Kind::Vaapi);
    c.submit(&mut vec![1], true);
    assert_eq!(c.kind(), Kind::Vulkan);
    c.submit(&mut vec![1], true);
    assert_eq!(c.kind(), Kind::Software);
}

/// The software decoder, the one kind that needs no device.
struct SoftwareOnly;

impl Open for SoftwareOnly {
    type Decoder = AvDecoder;
    fn open(&self, codec: Codec, _: Kind) -> Result<AvDecoder, String> {
        AvDecoder::open(codec, Kind::Software, None)
    }
}

/// An IDR slice of a picture parameter set the stream never sent: FFmpeg
/// drops it in silence unless it is told to fail.
#[test]
fn a_frame_the_decoder_drops_asks_for_a_key_frame() {
    covers!("F-PLY-04");
    let mut chain = Chain::new(SoftwareOnly, Codec::Hevc).expect("a decoder");
    let mut unit = vec![0, 0, 0, 1, 0x26, 0x01, 0xaf, 0x08, 0x80];
    assert!(matches!(chain.submit(&mut unit, true), Step::NeedIdr));
}

#[test]
fn decoder_order_falls_back() {
    covers!("F-PLY-04");
    assert_eq!(Kind::ORDER, [Kind::Vaapi, Kind::Vulkan, Kind::Software]);
    // VAAPI works: it is taken.
    let (c, _) = chain([Fake::Works, Fake::Works, Fake::Works]);
    assert_eq!(c.expect("chain").kind(), Kind::Vaapi);

    // VAAPI does not open, Vulkan opens but decodes nothing: software
    // takes over after GIVE_WAY_AFTER failed units in a row.
    let (c, opened) = chain([Fake::NoOpen, Fake::Fails, Fake::Works]);
    let mut c = c.expect("chain");
    assert_eq!(c.kind(), Kind::Vulkan);
    for _ in 0..GIVE_WAY_AFTER {
        assert!(matches!(c.submit(&mut vec![1, 2, 3], false), Step::NeedIdr));
    }
    assert_eq!(c.kind(), Kind::Software);
    assert_eq!(*opened.borrow(), [Kind::Vulkan, Kind::Software]);
    assert!(matches!(
        c.submit(&mut vec![1, 2, 3], true),
        Step::Picture(3)
    ));

    // Nothing opens: no chain.
    let (c, _) = chain([Fake::NoOpen; 3]);
    assert!(c.is_none());

    // Software is the last: its failures end the stream.
    let (c, _) = chain([Fake::NoOpen, Fake::NoOpen, Fake::Fails]);
    let mut c = c.expect("chain");
    let mut steps = Vec::new();
    for _ in 0..GIVE_WAY_AFTER {
        steps.push(c.submit(&mut vec![1], false));
    }
    assert!(
        steps[..steps.len() - 1]
            .iter()
            .all(|s| matches!(s, Step::NeedIdr))
    );
    assert!(matches!(steps.last(), Some(Step::Exhausted(_))));
}

#[test]
fn a_decoder_that_recovers_keeps_its_place() {
    covers!("F-PLY-04");
    struct Flaky(u32);
    impl Decode for Flaky {
        type Picture = ();
        fn decode(&mut self, _: &mut Vec<u8>, _: bool) -> Result<Option<()>, Failure> {
            self.0 += 1;
            if self.0.is_multiple_of(2) {
                Ok(Some(()))
            } else {
                Err("loss".to_owned().into())
            }
        }
    }
    struct OpenFlaky;
    impl Open for OpenFlaky {
        type Decoder = Flaky;
        fn open(&self, _: Codec, _: Kind) -> Result<Flaky, String> {
            Ok(Flaky(0))
        }
    }
    let mut c = Chain::new(OpenFlaky, Codec::H264).expect("chain");
    for _ in 0..GIVE_WAY_AFTER * 4 {
        c.submit(&mut vec![0], false);
    }
    assert_eq!(
        c.kind(),
        Kind::Vaapi,
        "errors between pictures are loss, not a broken decoder"
    );
}

/// Automatic takes AV1 only from a host that encodes it and where a hardware
/// decoder here shows the picture it is given; the software decoder, which
/// comes after them, does not count.
#[test]
fn automatic_takes_av1_from_hardware_to_hardware_alone() {
    covers!("F-PLY-04", "F-PLY-10");
    use podstage_proto::api::{SCM_AV1_MAIN8 as AV1, SCM_H264, SCM_HEVC};
    let all = AV1 | SCM_H264 | SCM_HEVC;
    let takes = |host: u32, kinds: [Fake; 3]| {
        let opened = Rc::default();
        automatic(&FakeOpen { kinds, opened }, host)
    };
    let none = [Fake::Refuses, Fake::Refuses, Fake::Works];
    assert_eq!(
        takes(all, [Fake::Works, Fake::Works, Fake::Works]),
        Some(Codec::Av1)
    );
    assert_eq!(
        takes(all, [Fake::Refuses, Fake::Works, Fake::Works]),
        Some(Codec::Av1)
    );
    assert_eq!(takes(all, none), None);
    assert_eq!(
        takes(SCM_H264 | SCM_HEVC, [Fake::Works, Fake::Works, Fake::Works]),
        None
    );
}

/// The picture the hardware is tried with is one: FFmpeg's software decoder
/// shows it. What an encoder of whole blocks adds at its edges is cut off.
#[test]
fn the_trial_picture_decodes_and_its_edge_is_cut() {
    covers!("F-PLY-04");
    let mut software = AvDecoder::open(Codec::Av1, Kind::Software, None).expect("a decoder");
    let picture = software.decode(&mut AV1_PICTURE.to_vec(), true);
    let mut picture = picture.ok().flatten().expect("a picture");
    assert_eq!(picture.size(), (256, 256));
    // Larger by a block or more, or smaller: another picture, left alone.
    for (w, h) in [(192, 240), (300, 300), (256, 256)] {
        picture.cut(w, h);
        assert_eq!(picture.size(), (256, 256), "{w}x{h}");
    }
    picture.cut(250, 248);
    assert_eq!(picture.size(), (250, 248));
}
