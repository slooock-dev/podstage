//! The presenter without a window or GPU: the renderer and path choice,
//! how long a picture is held, the fallback to a copy and where it runs,
//! the Vulkan bind per frame and the exported planes.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use podstage_play::present::{
    DRM_FORMAT_GR88, DRM_FORMAT_NV12, DRM_FORMAT_R8, DRM_FORMAT_RG88, Decoded, DrmDesc, DrmLayer,
    DrmObject, DrmPlane, Frame, Layout, Path, Plan, Plane, Presenter, Route, Screen, VkBinds,
    VkSide, nv12_planes, plans,
};
use podstage_play::video::{Decode, Failure, Reading};
use podstage_testkit::covers;

#[test]
fn the_renderer_follows_the_first_hardware_decoder() {
    covers!("F-PLY-09");
    // A renderer named in the environment is the only one: SDL takes it
    // and every picture is copied.
    assert_eq!(plans(true, true, false), [Plan::Sdl]);
    assert_eq!(plans(true, false, true), [Plan::Sdl]);
    // A VAAPI device opens: VAAPI decodes first, its pictures want GLES2
    // on EGL; SDL's own choice if that renderer does not run.
    assert_eq!(plans(false, true, false), [Plan::Egl, Plan::Sdl]);
    assert_eq!(plans(false, true, true), [Plan::Egl, Plan::Sdl]);
    // Without VAAPI, Vulkan decodes first: SDL's Vulkan renderer on its
    // device.
    assert_eq!(plans(false, false, true), [Plan::Vulkan, Plan::Sdl]);
    assert_eq!(plans(false, false, false), [Plan::Sdl]);
    assert_eq!(Plan::Egl.zero_copy(), Some(Path::Egl));
    assert_eq!(Plan::Vulkan.zero_copy(), Some(Path::Vulkan));
    assert_eq!(Plan::Sdl.zero_copy(), None);
}

/// What the fake screen and pictures were asked, and which pictures were
/// dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    Import(u32, Path),
    Bind(u32),
    ReadBack(u32),
    Upload(u32, Layout),
    Drawn,
    Dropped(u32),
    Lost,
    Presented,
}

type Calls = Rc<RefCell<Vec<Call>>>;

struct Pic {
    id: u32,
    frame: Frame,
    calls: Calls,
}

impl Decoded for Pic {
    fn frame(&self) -> Frame {
        self.frame
    }
    fn size(&self) -> (u32, u32) {
        (1280 + self.id, 800)
    }
    fn read_back(&self) -> Result<Pic, String> {
        self.calls.borrow_mut().push(Call::ReadBack(self.id));
        Ok(pic(&self.calls, self.id + 100, Frame::Memory(Layout::Nv12)))
    }
}

impl Drop for Pic {
    fn drop(&mut self) {
        self.calls.borrow_mut().push(Call::Dropped(self.id));
    }
}

fn pic(calls: &Calls, id: u32, frame: Frame) -> Pic {
    Pic {
        id,
        frame,
        calls: calls.clone(),
    }
}

/// Imports fail from the `fail_from`th on, binds from the `bind_fail_from`th
/// on (counted from 0).
struct FakeScreen {
    calls: Calls,
    imports: u32,
    fail_from: u32,
    binds: u32,
    bind_fail_from: u32,
}

impl Screen for FakeScreen {
    type Picture = Pic;
    fn import(&mut self, p: &Pic, path: Path) -> Result<(), String> {
        self.calls.borrow_mut().push(Call::Import(p.id, path));
        self.imports += 1;
        if self.imports > self.fail_from {
            return Err("no dma-buf".to_owned());
        }
        Ok(())
    }
    fn bind(&mut self, p: &Pic) -> Result<(), String> {
        self.calls.borrow_mut().push(Call::Bind(p.id));
        self.binds += 1;
        if self.binds > self.bind_fail_from {
            return Err("fence wait timed out".to_owned());
        }
        Ok(())
    }
    fn upload(&mut self, p: &Pic, layout: Layout) -> Result<(), String> {
        self.calls.borrow_mut().push(Call::Upload(p.id, layout));
        Ok(())
    }
    fn lost(&mut self) {
        self.calls.borrow_mut().push(Call::Lost);
    }
    fn presented(&mut self) {
        self.calls.borrow_mut().push(Call::Presented);
    }
}

fn presenter_on(
    route: &Arc<Route>,
    fail_from: u32,
    bind_fail_from: u32,
) -> (Presenter<FakeScreen>, Calls) {
    let calls = Calls::default();
    let screen = FakeScreen {
        calls: calls.clone(),
        imports: 0,
        fail_from,
        binds: 0,
        bind_fail_from,
    };
    (Presenter::new(screen, route.clone()), calls)
}

fn presenter(import: Option<Path>, fail_from: u32) -> (Presenter<FakeScreen>, Calls) {
    presenter_on(&Arc::new(Route::new(import)), fail_from, u32::MAX)
}

/// A frame that draws: records that it drew.
fn frame(p: &mut Presenter<FakeScreen>, calls: &Calls, visible: bool) {
    p.frame(visible, |_| {
        calls.borrow_mut().push(Call::Drawn);
        Ok(())
    })
    .expect("frame");
}

#[test]
fn each_picture_takes_its_decoders_path() {
    covers!("F-PLY-09");
    let (egl, _) = presenter(Some(Path::Egl), u32::MAX);
    assert_eq!(egl.path(Frame::Vaapi), Path::Egl);
    // A Vulkan picture (VAAPI gave way) cannot reach a GLES2 texture
    // without a copy.
    assert_eq!(egl.path(Frame::Vulkan), Path::Copy);
    assert_eq!(egl.path(Frame::Memory(Layout::Yuv420)), Path::Copy);
    let (vulkan, _) = presenter(Some(Path::Vulkan), u32::MAX);
    assert_eq!(vulkan.path(Frame::Vulkan), Path::Vulkan);
    // A VAAPI picture (Vulkan gave way) on the Vulkan renderer is copied.
    assert_eq!(vulkan.path(Frame::Vaapi), Path::Copy);
    assert_eq!(vulkan.path(Frame::Memory(Layout::Yuv420)), Path::Copy);
    let (sdl, _) = presenter(None, u32::MAX);
    for f in [Frame::Vaapi, Frame::Vulkan, Frame::Memory(Layout::Nv12)] {
        assert_eq!(sdl.path(f), Path::Copy, "{f:?}");
    }
}

#[test]
fn an_imported_picture_is_held_until_the_next_replaced_it() {
    covers!("F-PLY-09");
    let (mut p, calls) = presenter(Some(Path::Egl), u32::MAX);
    p.show(pic(&calls, 1, Frame::Vaapi)).expect("show");
    p.show(pic(&calls, 2, Frame::Vaapi)).expect("show");
    // The first surface is released only after the second is in the
    // texture: the decoder must not write into the shown picture.
    assert_eq!(
        *calls.borrow(),
        [
            Call::Import(1, Path::Egl),
            Call::Import(2, Path::Egl),
            Call::Dropped(1)
        ]
    );
    assert_eq!(p.size(), Some((1282, 800)));
    calls.borrow_mut().clear();
    // A software picture is uploaded; the held surface goes.
    p.show(pic(&calls, 3, Frame::Memory(Layout::Yuv420)))
        .expect("show");
    assert_eq!(
        *calls.borrow(),
        [
            Call::Upload(3, Layout::Yuv420),
            Call::Dropped(2),
            Call::Dropped(3)
        ]
    );
}

#[test]
fn a_failed_import_copies_that_picture_and_every_later_one() {
    covers!("F-PLY-09");
    // The second import fails: the stream goes on by copy, without a gap
    // and without trying the import again.
    let route = Arc::new(Route::new(Some(Path::Egl)));
    let (mut p, calls) = presenter_on(&route, 1, u32::MAX);
    p.show(pic(&calls, 1, Frame::Vaapi)).expect("show");
    assert!(!route.copies(Frame::Vaapi));
    p.show(pic(&calls, 2, Frame::Vaapi)).expect("show");
    assert_eq!(
        *calls.borrow(),
        [
            Call::Import(1, Path::Egl),
            Call::Import(2, Path::Egl),
            Call::ReadBack(2),
            Call::Dropped(2),
            Call::Upload(102, Layout::Nv12),
            Call::Dropped(1),
            Call::Dropped(102),
        ]
    );
    // The decoding thread reads the next pictures back itself.
    assert!(route.copies(Frame::Vaapi));
    assert_eq!(p.path(Frame::Vaapi), Path::Copy);
    calls.borrow_mut().clear();
    // One decoded before that reached the decoding thread is read back
    // here.
    p.show(pic(&calls, 3, Frame::Vaapi)).expect("show");
    assert_eq!(
        *calls.borrow(),
        [
            Call::ReadBack(3),
            Call::Dropped(3),
            Call::Upload(103, Layout::Nv12),
            Call::Dropped(103),
        ]
    );
    assert_eq!(p.size(), Some((1383, 800)));
    calls.borrow_mut().clear();
    // A software picture keeps its upload.
    p.show(pic(&calls, 4, Frame::Memory(Layout::Yuv420)))
        .expect("show");
    assert_eq!(
        *calls.borrow(),
        [Call::Upload(4, Layout::Yuv420), Call::Dropped(4)]
    );
    calls.borrow_mut().clear();
    // A picture no texture takes is skipped; a lost renderer forgets the
    // picture's size.
    p.show(pic(&calls, 5, Frame::Unusable)).expect("show");
    p.lost();
    assert_eq!(*calls.borrow(), [Call::Dropped(5), Call::Lost]);
    assert_eq!(p.size(), None);
}

/// Yields one picture of its frame per unit, numbered from 1.
struct FakeDecoder {
    calls: Calls,
    frame: Frame,
    next: u32,
}

impl Decode for FakeDecoder {
    type Picture = Pic;
    fn decode(&mut self, _: &mut Vec<u8>, _: bool) -> Result<Option<Pic>, Failure> {
        self.next += 1;
        Ok(Some(pic(&self.calls, self.next, self.frame)))
    }
}

fn reading(route: &Arc<Route>, frame: Frame) -> (Reading<FakeDecoder>, Calls) {
    let calls = Calls::default();
    let decoder = FakeDecoder {
        calls: calls.clone(),
        frame,
        next: 0,
    };
    (Reading::new(decoder, route.clone()), calls)
}

fn decoded(d: &mut Reading<FakeDecoder>) -> Frame {
    let p = d.decode(&mut Vec::new(), false).expect("decode");
    p.map(|p| p.frame).expect("picture")
}

#[test]
fn the_decoding_thread_reads_back_what_is_copied() {
    covers!("F-PLY-09");
    let route = Arc::new(Route::new(Some(Path::Egl)));
    let (mut vaapi, calls) = reading(&route, Frame::Vaapi);
    assert_eq!(decoded(&mut vaapi), Frame::Vaapi);
    assert_eq!(*calls.borrow(), [Call::Dropped(1)]);
    calls.borrow_mut().clear();
    // After a failed import the decoder hands over pictures in memory.
    route.fail();
    assert_eq!(decoded(&mut vaapi), Frame::Memory(Layout::Nv12));
    assert_eq!(
        *calls.borrow(),
        [Call::ReadBack(2), Call::Dropped(2), Call::Dropped(102)]
    );
    // Pictures the renderer does not import go by copy from the start;
    // software pictures are never read back.
    let gles2 = Arc::new(Route::new(Some(Path::Egl)));
    let (mut vulkan, _) = reading(&gles2, Frame::Vulkan);
    assert_eq!(decoded(&mut vulkan), Frame::Memory(Layout::Nv12));
    let (mut software, _) = reading(&gles2, Frame::Memory(Layout::Yuv420));
    assert_eq!(decoded(&mut software), Frame::Memory(Layout::Yuv420));
    let sdl = Route::default();
    assert!(sdl.copies(Frame::Vaapi) && sdl.copies(Frame::Vulkan));
    let vk = Route::new(Some(Path::Vulkan));
    assert!(!vk.copies(Frame::Vulkan) && vk.copies(Frame::Vaapi));
}

#[test]
fn a_vulkan_picture_is_bound_for_each_frame_that_draws_it() {
    covers!("F-PLY-09");
    let (mut p, calls) = presenter(Some(Path::Vulkan), u32::MAX);
    p.show(pic(&calls, 1, Frame::Vulkan)).expect("show");
    frame(&mut p, &calls, true);
    // A redraw without a new picture (the overlay) binds it again.
    frame(&mut p, &calls, true);
    p.show(pic(&calls, 2, Frame::Vulkan)).expect("show");
    frame(&mut p, &calls, true);
    assert_eq!(
        *calls.borrow(),
        [
            Call::Import(1, Path::Vulkan),
            Call::Bind(1),
            Call::Drawn,
            Call::Presented,
            Call::Bind(1),
            Call::Drawn,
            Call::Presented,
            Call::Import(2, Path::Vulkan),
            Call::Dropped(1),
            Call::Bind(2),
            Call::Drawn,
            Call::Presented,
        ]
    );
}

#[test]
fn a_hidden_window_binds_no_vulkan_picture() {
    covers!("F-PLY-09");
    // SDL would keep the draws unsubmitted while the release at the
    // present hands the image back: nothing is drawn or bound.
    let (mut p, calls) = presenter(Some(Path::Vulkan), u32::MAX);
    p.show(pic(&calls, 1, Frame::Vulkan)).expect("show");
    frame(&mut p, &calls, false);
    p.show(pic(&calls, 2, Frame::Vulkan)).expect("show");
    frame(&mut p, &calls, false);
    frame(&mut p, &calls, true);
    assert_eq!(
        *calls.borrow(),
        [
            Call::Import(1, Path::Vulkan),
            Call::Presented,
            Call::Import(2, Path::Vulkan),
            Call::Dropped(1),
            Call::Presented,
            Call::Bind(2),
            Call::Drawn,
            Call::Presented,
        ]
    );
}

#[test]
fn a_failed_bind_copies_that_picture_and_every_later_one() {
    covers!("F-PLY-09");
    let route = Arc::new(Route::new(Some(Path::Vulkan)));
    let (mut p, calls) = presenter_on(&route, u32::MAX, 1);
    p.show(pic(&calls, 1, Frame::Vulkan)).expect("show");
    frame(&mut p, &calls, true);
    calls.borrow_mut().clear();
    // The second bind fails: the picture is copied for this frame, the
    // next frames bind nothing.
    frame(&mut p, &calls, true);
    frame(&mut p, &calls, true);
    assert_eq!(
        *calls.borrow(),
        [
            Call::Bind(1),
            Call::ReadBack(1),
            Call::Dropped(1),
            Call::Upload(101, Layout::Nv12),
            Call::Dropped(101),
            Call::Drawn,
            Call::Presented,
            Call::Drawn,
            Call::Presented,
        ]
    );
    assert!(route.copies(Frame::Vulkan));
    assert_eq!(p.size(), Some((1381, 800)));
}

/// What the fake Vulkan side was asked; textures dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Vk {
    Begin(u64),
    Finish,
    Texture(u64),
    Dropped(u64),
}

type VkCalls = Rc<RefCell<Vec<Vk>>>;

struct Tex(u64, VkCalls);

impl Drop for Tex {
    fn drop(&mut self) {
        self.1.borrow_mut().push(Vk::Dropped(self.0));
    }
}

/// Pictures are (image, pool); textures of `refused` fail.
struct Side {
    calls: VkCalls,
    refused: u64,
}

impl VkSide for Side {
    type Picture = (u64, usize);
    type Texture = Tex;
    fn begin(&mut self, p: &(u64, usize)) -> Result<u64, String> {
        self.calls.borrow_mut().push(Vk::Begin(p.0));
        Ok(p.0)
    }
    fn finish(&mut self) {
        self.calls.borrow_mut().push(Vk::Finish);
    }
    fn texture(&mut self, _: &(u64, usize), image: u64) -> Result<Tex, String> {
        if image == self.refused {
            return Err("no view".to_owned());
        }
        self.calls.borrow_mut().push(Vk::Texture(image));
        Ok(Tex(image, self.calls.clone()))
    }
    fn pool(&self, p: &(u64, usize)) -> usize {
        p.1
    }
}

#[test]
fn vulkan_textures_follow_their_images_and_pool() {
    covers!("F-PLY-09");
    let calls = VkCalls::default();
    let mut b = VkBinds::new(Side {
        calls: calls.clone(),
        refused: 9,
    });
    let take = || std::mem::take(&mut *calls.borrow_mut());
    let shown = |b: &VkBinds<Side>| b.shown().map(|t| t.0);
    b.bind(&(1, 7)).expect("bind");
    assert_eq!(shown(&b), Some(1));
    // Released after the present: an image not bound is not drawn.
    b.release();
    assert_eq!(shown(&b), None);
    // Bound again for the next frame: its texture is kept.
    b.bind(&(1, 7)).expect("bind");
    b.bind(&(2, 7)).expect("bind");
    assert_eq!(shown(&b), Some(2));
    assert_eq!(
        take(),
        [
            Vk::Begin(1),
            Vk::Texture(1),
            Vk::Finish,
            Vk::Begin(1),
            Vk::Finish,
            Vk::Begin(2),
            Vk::Texture(2),
        ]
    );
    b.clear();
    let mut cleared = take();
    cleared.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(cleared, [Vk::Dropped(1), Vk::Dropped(2), Vk::Finish]);
    // Another pool (a new stream size) drops the textures of the old one.
    b.bind(&(1, 7)).expect("bind");
    b.bind(&(1, 8)).expect("bind");
    assert_eq!(
        take(),
        [
            Vk::Begin(1),
            Vk::Texture(1),
            Vk::Finish,
            Vk::Begin(1),
            Vk::Dropped(1),
            Vk::Texture(1),
        ]
    );
    // A texture that cannot be made hands the image back at once.
    assert!(b.bind(&(9, 8)).is_err());
    assert_eq!(shown(&b), None);
    assert_eq!(take(), [Vk::Finish, Vk::Begin(9), Vk::Finish]);
}

#[test]
fn exported_planes_become_luma_and_chroma() {
    covers!("F-PLY-09");
    let objects = vec![
        DrmObject {
            fd: 7,
            modifier: 0x0200_0000_0000_0001,
        },
        DrmObject { fd: 8, modifier: 0 },
    ];
    let plane = |object, offset, pitch| DrmPlane {
        object,
        offset,
        pitch,
    };
    // VAAPI's separate layers, one object each.
    let separate = DrmDesc {
        objects: objects.clone(),
        layers: vec![
            DrmLayer {
                format: DRM_FORMAT_R8,
                planes: vec![plane(0, 0, 1280)],
            },
            DrmLayer {
                format: DRM_FORMAT_GR88,
                planes: vec![plane(1, 64, 1280)],
            },
        ],
    };
    let [y, uv] = nv12_planes(&separate, 1280, 801).expect("planes");
    assert_eq!(
        y,
        Plane {
            format: DRM_FORMAT_R8,
            width: 1280,
            height: 801,
            fd: 7,
            offset: 0,
            pitch: 1280,
            modifier: 0x0200_0000_0000_0001,
        }
    );
    assert_eq!(
        (
            uv.format,
            uv.width,
            uv.height,
            uv.fd,
            uv.offset,
            uv.modifier
        ),
        (DRM_FORMAT_GR88, 640, 401, 8, 64, 0)
    );
    // An exporter that names its chroma RG88 keeps that name: its own EGL
    // reads the plane by it.
    let mut swapped = separate.clone();
    swapped.layers[1].format = DRM_FORMAT_RG88;
    let [y, uv] = nv12_planes(&swapped, 1280, 800).expect("planes");
    assert_eq!(
        (y.format, uv.format, uv.fd),
        (DRM_FORMAT_R8, DRM_FORMAT_RG88, 8)
    );
    // One NV12 layer of two planes in one object.
    let composed = DrmDesc {
        objects: objects.clone(),
        layers: vec![DrmLayer {
            format: DRM_FORMAT_NV12,
            planes: vec![plane(0, 0, 1536), plane(0, 1536 * 800, 1536)],
        }],
    };
    let [y, uv] = nv12_planes(&composed, 1280, 800).expect("planes");
    assert_eq!((y.format, y.fd, y.pitch), (DRM_FORMAT_R8, 7, 1536));
    assert_eq!(
        (uv.format, uv.fd, uv.offset, uv.width, uv.height),
        (DRM_FORMAT_GR88, 7, 1536 * 800, 640, 400)
    );
    // Anything else is refused: the picture is copied.
    let mut ten_bit = separate.clone();
    ten_bit.layers[0].format = u32::from_le_bytes(*b"R16 ");
    assert!(nv12_planes(&ten_bit, 1280, 800).is_err());
    let mut stray = separate.clone();
    stray.layers[1].planes[0].object = 2;
    assert!(nv12_planes(&stray, 1280, 800).is_err());
    let mut three = composed.clone();
    three.layers[0].planes.push(plane(0, 0, 0));
    assert!(nv12_planes(&three, 1280, 800).is_err());
    assert!(nv12_planes(&DrmDesc::default(), 1280, 800).is_err());
}
