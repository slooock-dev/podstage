//! Builds moonlight-common-c with its submodules enet and nanors from
//! `vendor/src` into static libraries (no system package carries it, so the
//! client links exactly the pinned protocol), the log shim of `c/log.c`, and
//! the Rust bindings of moonlight-common-c, opus and FFmpeg
//! (`c/bindings.h`, included by `src/ffi.rs`).
//!
//! libcrypto, expat, opus and FFmpeg come from pkg-config: the development
//! image's packages for the workspace, the static builds of
//! `tools/build_play.sh` for the shipped binary (`PKG_CONFIG_ALL_STATIC`).

use std::path::{Path, PathBuf};

/// The library functions the crate calls; bindgen pulls their types.
const FUNCTIONS: &str = "Li(StartConnection|StopConnection|InterruptConnection|SetLoggingCallback\
    |GetStageName|GetEstimatedRttInfo|GetMicroseconds|GetHdrMetadata|SendExtensionMessage\
    |Initialize(ServerInformation|StreamConfiguration|VideoCallbacks|AudioCallbacks|ConnectionCallbacks)\
    |Send(KeyboardEvent|Utf8TextEvent|MouseMoveEvent|MousePositionEvent|MouseButtonEvent|HighResScrollEvent\
    |HighResHScrollEvent|ControllerArrivalEvent|MultiControllerEvent|TouchEvent|ControllerTouchEvent2|ControllerMotionEvent))\
    |opus_multistream_decoder_(create|destroy)|opus_multistream_decode\
    |avcodec_(find_decoder|find_decoder_by_name|alloc_context3|open2|free_context|send_packet|receive_frame|get_hw_config)\
    |av_(hwdevice_ctx_create|buffer_ref|buffer_unref|packet_alloc|packet_free|frame_alloc|frame_free\
    |frame_unref|frame_move_ref|hwframe_transfer_data|hwframe_map|log_set_level|dict_set|dict_free)";

const TYPES: &str = "SERVER_INFORMATION|SS_HDR_METADATA|STREAM_CONFIGURATION|DECODER_RENDERER_CALLBACKS|AUDIO_RENDERER_CALLBACKS\
    |CONNECTION_LISTENER_CALLBACKS|AVCodecHWConfig|AVHWFramesContext|AVDRMFrameDescriptor\
    |AVHWDeviceContext|AVVulkanDeviceContext|AVVulkanFramesContext|AVVkFrame\
    |Vk(SubmitInfo|TimelineSemaphoreSubmitInfo|ImageMemoryBarrier|CommandPoolCreateInfo\
    |CommandBufferAllocateInfo|CommandBufferBeginInfo|FenceCreateInfo|StructureType|ImageLayout\
    |PipelineStageFlagBits|AccessFlagBits|QueueFlagBits|Format|ImageAspectFlagBits\
    |CommandPoolCreateFlagBits|CommandBufferLevel|CommandBufferUsageFlagBits|Result)\
    |PFN_vk(GetDeviceProcAddr|GetDeviceQueue|CreateCommandPool|DestroyCommandPool\
    |AllocateCommandBuffers|BeginCommandBuffer|EndCommandBuffer|CmdPipelineBarrier|QueueSubmit\
    |CreateFence|DestroyFence|WaitForFences|ResetFences|GetPhysicalDeviceSurface(Support|Formats)KHR)";

/// Constants of `#define`s and anonymous enums.
const CONSTANTS: &str = "VIDEO_FORMAT_.*|SCM_.*|DR_OK|DR_NEED_IDR|FRAME_TYPE_IDR|CAPABILITY_DIRECT_SUBMIT\
    |CAPABILITY_REFERENCE_FRAME_INVALIDATION_(AVC|HEVC|AV1)\
    |ML_ERROR_GRACEFUL_TERMINATION|ENCFLG_(AUDIO|VIDEO)|STAGE_RTSP_HANDSHAKE|COLORSPACE_REC_709|COLOR_RANGE_LIMITED\
    |STREAM_CFG_(LOCAL|REMOTE)|KEY_ACTION_(DOWN|UP)|BUTTON_ACTION_(PRESS|RELEASE)|MODIFIER_.*\
    |LI_ERR_UNSUPPORTED|LI_TOUCH_EVENT_.*|LI_ROT_UNKNOWN|LI_MOTION_TYPE_.*|LI_CTYPE_.*|LI_CCAP_.*|CONN_STATUS_POOR\
    |AV_CODEC_FLAG_LOW_DELAY|AV_CODEC_FLAG2_SHOW_ALL|AV_EF_EXPLODE|AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX\
    |AV_PKT_FLAG_KEY|AV_LOG_WARNING|AV_INPUT_BUFFER_PADDING_SIZE|FF_THREAD_SLICE|AV_HWFRAME_MAP_READ";

fn main() {
    if let Err(e) = build() {
        eprintln!("podstage-play: {e}");
        std::process::exit(1);
    }
}

fn build() -> Result<(), String> {
    let manifest = PathBuf::from(var("CARGO_MANIFEST_DIR")?);
    let vendor = manifest.join("../../vendor/src");
    let (mlcc, enet, nanors) = (
        vendor.join("moonlight-common-c"),
        vendor.join("enet"),
        vendor.join("nanors"),
    );
    for tree in [&mlcc, &enet, &nanors] {
        let stamp = tree.join(".podstage-applied");
        if !stamp.is_file() {
            return Err(format!(
                "{} is not fetched: run tools/fetch_vendor.sh",
                tree.display()
            ));
        }
        println!("cargo::rerun-if-changed={}", stamp.display());
    }
    println!("cargo::rerun-if-changed=c");

    let mut system = Vec::new();
    for lib in ["libcrypto", "expat", "opus", "libavcodec", "libavutil"] {
        let found = pkg_config::Config::new()
            .probe(lib)
            .map_err(|e| format!("{lib}: {e}"))?;
        system.extend(found.include_paths);
    }

    // moonlight-common-c before enet: it uses enet.
    let mut sources = c_files(&mlcc.join("src"))?;
    sources.extend(
        ["rs.c", "deps/obl/oblas_common.c", "deps/obl/oblas_lite.c"].map(|f| nanors.join(f)),
    );
    cc::Build::new()
        .std("gnu11")
        .files(sources)
        .includes([mlcc.join("src"), enet.join("include")])
        .includes([nanors.clone(), nanors.join("deps"), nanors.join("deps/obl")])
        .includes(&system)
        .define("HAS_SOCKLEN_T", None)
        .define("NDEBUG", None)
        .warnings(false)
        .cargo_warnings(false)
        .try_compile("moonlight-common-c")
        .map_err(|e| e.to_string())?;
    // The checks enet's CMake runs, as glibc answers them.
    let mut b = cc::Build::new();
    for def in [
        "HAS_FCNTL",
        "HAS_IOCTL",
        "HAS_POLL",
        "HAS_GETADDRINFO",
        "HAS_GETNAMEINFO",
        "HAS_GETHOSTBYNAME_R",
        "HAS_GETHOSTBYADDR_R",
        "HAS_INET_PTON",
        "HAS_INET_NTOP",
        "HAS_MSGHDR_FLAGS",
        "HAS_SOCKLEN_T",
    ] {
        b.define(def, Some("1"));
    }
    let enet_sources = [
        "callbacks.c",
        "compress.c",
        "host.c",
        "list.c",
        "packet.c",
        "peer.c",
        "protocol.c",
        "unix.c",
    ];
    b.files(enet_sources.map(|f| enet.join(f)))
        .include(enet.join("include"))
        .warnings(false)
        .cargo_warnings(false)
        .try_compile("enet")
        .map_err(|e| e.to_string())?;
    cc::Build::new()
        .file(manifest.join("c/log.c"))
        .try_compile("playlog")
        .map_err(|e| e.to_string())?;

    let mut b = bindgen::Builder::default()
        .header(path_str(&manifest.join("c/bindings.h"))?)
        .clang_arg(format!("-I{}", path_str(&mlcc.join("src"))?))
        .rust_edition(bindgen::RustEdition::Edition2024)
        .prepend_enum_name(false)
        .derive_default(true)
        .layout_tests(false)
        .generate_comments(false)
        .allowlist_function(FUNCTIONS)
        .allowlist_type(TYPES)
        .allowlist_var(CONSTANTS);
    for dir in &system {
        b = b.clang_arg(format!("-I{}", path_str(dir)?));
    }
    let out = PathBuf::from(var("OUT_DIR")?).join("bindings.rs");
    b.generate()
        .map_err(|e| format!("bindgen: {e}"))?
        .write_to_file(&out)
        .map_err(|e| format!("{}: {e}", out.display()))
}

fn var(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|e| format!("{name}: {e}"))
}

fn path_str(p: &Path) -> Result<&str, String> {
    p.to_str()
        .ok_or_else(|| format!("{} is not UTF-8", p.display()))
}

/// The `.c` files of `dir`, sorted, so the build does not depend on the
/// order the file system lists them in.
fn c_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "c"))
        .collect();
    files.sort();
    Ok(files)
}
