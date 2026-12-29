//! `healthcheck.sh`: the Vulkan report behind `bwrap`, which hides the
//! display nodes, and the probes of the stream host's needs: kcmp, the
//! nested sandbox and the encoder line; the sound probe in [`sound`].

use super::*;

#[path = "healthcheck_sound.rs"]
mod sound;

/// vulkaninfo text output, trimmed to the parts the report reads plus the
/// sections before the devices that name them in other forms. GPU0 has an
/// encode queue and three codec extensions, GPU1 codec extensions without an
/// encode queue, GPU2 is the CPU fallback.
const VULKANINFO: &str = "\
==========
VULKANINFO
==========

Vulkan Instance Version: 1.4.335

VK_LAYER_MESA_device_select (Linux device selection layer) Vulkan version 1.4.303, layer version 1:
\tLayer Extensions: count = 0
\tDevices: count = 3
\t\tGPU id = 0 (Example GPU 9000)
\t\tLayer-Device Extensions: count = 0

Device Groups:
==============
Group 0:
\tProperties:
\t\tphysicalDevices: count = 1
\t\t\tExample GPU 9000 (ID: 0)

Device Properties and Extensions:
=================================
GPU0:
VkPhysicalDeviceProperties:
---------------------------
\tapiVersion        = 1.4.321 (4211009)
\tdeviceType        = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU
\tdeviceName        = Example GPU 9000
\tpipelineCacheUUID = 00000000-0000-0000-0000-000000000000

VkPhysicalDeviceLayeredApiPropertiesListKHR:
--------------------------------------------
\tlayeredApiCount = 1
\t\tdeviceName = Example Layered Name

Device Extensions: count = 4
\tVK_KHR_video_encode_av1                      : extension revision 1
\tVK_KHR_video_encode_h264                     : extension revision 14
\tVK_KHR_video_encode_h265                     : extension revision 14
\tVK_KHR_video_encode_queue                    : extension revision 12

VkQueueFamilyProperties:
========================
\tqueueProperties[0]:
\t-------------------
\t\tqueueFlags                  = QUEUE_GRAPHICS_BIT | QUEUE_COMPUTE_BIT | QUEUE_TRANSFER_BIT
\tqueueProperties[1]:
\t-------------------
\t\tqueueFlags                  = QUEUE_TRANSFER_BIT | QUEUE_VIDEO_ENCODE_BIT_KHR

GPU1:
VkPhysicalDeviceProperties:
---------------------------
\tdeviceType        = PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU
\tdeviceName        = Example iGPU

Device Extensions: count = 1
\tVK_KHR_video_encode_h264                     : extension revision 14

VkQueueFamilyProperties:
========================
\tqueueProperties[0]:
\t-------------------
\t\tqueueFlags                  = QUEUE_GRAPHICS_BIT | QUEUE_VIDEO_DECODE_BIT_KHR

GPU2:
VkPhysicalDeviceProperties:
---------------------------
\tdeviceType        = PHYSICAL_DEVICE_TYPE_CPU
\tdeviceName        = llvmpipe (LLVM 23.1.5, 256 bits)

VkQueueFamilyProperties:
========================
\tqueueProperties[0]:
\t-------------------
\t\tqueueFlags                  = QUEUE_GRAPHICS_BIT | QUEUE_COMPUTE_BIT
";

/// What the stream host's `caps` prints in these tests.
const CAPS: &str = "{\"codecs\":65793,\"hdr\":true,\"pyrowave\":false}";

/// The probe lines of a machine where every probe passes.
const PROBES_OK: &str = "\
kcmp\tok\tkcmp(2) answers\n\
sandbox\tok\tbwrap nests a sandbox in a sandbox\n\
audio\tok\tpipewire and wireplumber start with D-Bus disabled\n";

impl Scene {
    /// A `bwrap` that appends its arguments as one line to
    /// `record/bwrap.calls` and runs the command after the first `--`. With
    /// `record/bwrap.nest-fails` present a call that starts a user
    /// namespace (the nested-sandbox probe) fails as bwrap does.
    fn bwrap(&self) {
        let rec = self.path("record");
        self.exe(
            "bin/bwrap",
            &format!(
                "printf '%s\\n' \"$*\" >> '{rec}/bwrap.calls'\n\
                 if [ \"$1\" = --unshare-user ] && [ -e '{rec}/bwrap.nest-fails' ]; then\n\
                 echo 'bwrap: setting up uid map: Permission denied' >&2; exit 1\n\
                 fi\n\
                 while [ \"$#\" -gt 0 ] && [ \"$1\" != -- ]; do shift; done\n\
                 shift\n\
                 exec \"$@\"\n",
                rec = rec.display()
            ),
        );
    }

    /// The arguments of the `bwrap` call that ran `program`, split at
    /// spaces (no argument here holds one).
    fn bwrap_args(&self, program: &str) -> Vec<String> {
        let calls = fs::read_to_string(self.path("record/bwrap.calls")).expect("bwrap ran");
        let line = calls
            .lines()
            .find(|l| l.ends_with(&format!("-- {program}")))
            .unwrap_or_else(|| panic!("no bwrap call of {program}: {calls}"));
        line.split(' ').map(String::from).collect()
    }

    /// `pipewire` and `wireplumber`: each records its environment, its pid
    /// and its config drop-ins, and both run until killed. `pipewire` binds
    /// its socket in the runtime folder, and the Pulse socket when a
    /// drop-in loads the Pulse module.
    fn audio(&self) {
        let rec = self.path("record");
        let rec = rec.display();
        let note = |tag: &str| {
            format!(
                "echo \"$XDG_RUNTIME_DIR $PIPEWIRE_RUNTIME_DIR $DBUS_SESSION_BUS_ADDRESS \
                 $XDG_CONFIG_HOME $XDG_STATE_HOME $PIPEWIRE_LOG_SYSTEMD\" \
                 >> '{rec}/{tag}.calls'\n\
                 echo $$ >> '{rec}/{tag}.pids'\n\
                 cat \"$XDG_CONFIG_HOME\"/{tag}/{tag}.conf.d/*.conf > '{rec}/{tag}.conf' \
                 2>/dev/null\n"
            )
        };
        self.exe(
            "bin/pipewire",
            &format!(
                "{}exec /usr/bin/python3 -c 'import os, socket, sys, time\n\
                 os.chdir(os.environ[\"XDG_RUNTIME_DIR\"])\n\
                 names = [\"pipewire-0\"]\n\
                 if \"libpipewire-module-protocol-pulse\" in open(sys.argv[1]).read():\n\
                 \x20   os.makedirs(\"pulse\", exist_ok=True)\n\
                 \x20   names.append(\"pulse/native\")\n\
                 held = [socket.socket(socket.AF_UNIX) for _ in names]\n\
                 [s.bind(n) for s, n in zip(held, names)]\n\
                 time.sleep(60)' '{rec}/pipewire.conf'\n",
                note("pipewire")
            ),
        );
        self.exe(
            "bin/wireplumber",
            &format!("{}exec sleep 60\n", note("wireplumber")),
        );
    }

    /// Stand-ins for the probes: the sound daemons, `python3` answers the kcmp probe with
    /// `kcmp`, the stream host prints [`CAPS`].
    fn probes(&self, kcmp: &str) {
        self.audio();
        self.exe("bin/python3", &format!("echo '{kcmp}'\n"));
        self.exe(
            HOST,
            &format!("[ \"$1\" = caps ] || exit 9\necho 'probe diagnostics' >&2\necho '{CAPS}'\n"),
        );
    }
}

/// The healthcheck's lines of one kind.
fn lines_of<'a>(out: &'a str, kind: &str) -> Vec<&'a str> {
    out.lines()
        .filter(|l| l.split('\t').next() == Some(kind))
        .collect()
}

#[test]
fn test_vulkan_report_lists_each_device_with_its_encode_codecs() {
    let scene = Scene::new();
    scene.bwrap();
    scene.probes("ok");
    fs::write(scene.path("vulkaninfo.txt"), VULKANINFO).expect("fixture");
    scene.exe(
        "bin/vulkaninfo",
        &format!(
            "echo 'WARNING: [Loader Message] Code 0 : noise' >&2\ncat '{}'\n",
            scene.path("vulkaninfo.txt").display()
        ),
    );
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(run.code, Some(0), "{}", run.stdout);
    assert_eq!(
        run.stdout,
        format!(
            "device\t0\tdiscrete\th264,h265,av1\tExample GPU 9000\n\
             device\t1\tintegrated\tnone\tExample iGPU\n\
             device\t2\tcpu\tnone\tllvmpipe (LLVM 23.1.5, 256 bits)\n\
             {PROBES_OK}\
             encoder\tvulkan-video\t{CAPS}\n"
        )
    );
}

#[test]
fn test_vulkan_report_fails_with_the_vulkaninfo_error() {
    let scene = Scene::new();
    scene.bwrap();
    scene.probes("ok");
    scene.exe(
        "bin/vulkaninfo",
        "echo 'Cannot create Vulkan instance.' >&2\n\
         echo 'ERROR at vulkaninfo.h:573:vkCreateInstance failed with ERROR_INCOMPATIBLE_DRIVER' >&2\n\
         echo >&2\n\
         exit 1\n",
    );
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(run.code, Some(1));
    // The probes report after a failed Vulkan report too.
    assert_eq!(
        run.stdout,
        format!(
            "error\tvulkaninfo exited with 1: ERROR at vulkaninfo.h:573:\
             vkCreateInstance failed with ERROR_INCOMPATIBLE_DRIVER\n\
             {PROBES_OK}\
             encoder\tvulkan-video\t{CAPS}\n"
        )
    );

    let scene = Scene::new();
    scene.bwrap();
    scene.probes("ok");
    scene.exe("bin/vulkaninfo", "echo 'Devices:'\n");
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(run.code, Some(1));
    assert_eq!(
        lines_of(&run.stdout, "error"),
        ["error\tvulkaninfo listed no device"]
    );
    assert_eq!(lines_of(&run.stdout, "device"), Vec::<&str>::new());
}

#[test]
fn test_vulkan_report_hides_display_nodes_from_vulkaninfo() {
    let base = ["--dev-bind", "/", "/"];
    let render = [
        "--tmpfs",
        "/dev/dri",
        "--dev-bind",
        "/dev/dri/renderD128",
        "/dev/dri/renderD128",
        "--dev-bind",
        "/dev/dri/renderD129",
        "/dev/dri/renderD129",
    ];
    let modeset = ["--dev-bind", "/dev/null", "/dev/nvidia-modeset"];
    // (render nodes and cards, nvidia-modeset node, expected masks)
    let cases: [(bool, bool, Vec<&str>); 4] = [
        (true, true, [&render[..], &modeset[..]].concat()),
        (true, false, render.to_vec()),
        (false, true, modeset.to_vec()),
        (false, false, vec![]),
    ];
    for (dri, nvidia, masks) in cases {
        let scene = Scene::new();
        scene.bwrap();
        scene.probes("ok");
        scene.exe(
            "bin/vulkaninfo",
            "printf 'GPU0:\\n\\tdeviceType = PHYSICAL_DEVICE_TYPE_CPU\\n'\n",
        );
        if dri {
            fs::create_dir_all(scene.path("root/dev/dri/by-path")).expect("dri");
            for node in ["card0", "card1", "renderD128", "renderD129"] {
                fs::write(scene.path("root/dev/dri").join(node), "").expect("node");
            }
        }
        if nvidia {
            fs::create_dir_all(scene.path("root/dev")).expect("dev");
            fs::write(scene.path("root/dev/nvidia-modeset"), "").expect("node");
        }
        let run = scene.run("healthcheck.sh", &[]);
        assert_eq!(run.code, Some(0), "{dri} {nvidia}: {}", run.stdout);
        // vulkaninfo and the stream host's probe both open the GPU: the
        // same masks for both.
        let host = scene.path(HOST).display().to_string();
        for program in ["vulkaninfo".to_owned(), format!("{host} caps")] {
            let tail: Vec<&str> = ["--die-with-parent", "--"]
                .into_iter()
                .chain(program.split(' '))
                .collect();
            let want = [&base[..], &masks[..], &tail[..]].concat();
            assert_eq!(
                scene.bwrap_args(&program),
                want,
                "{program}: dri {dri}, nvidia {nvidia}"
            );
        }
    }
}

#[test]
fn test_vulkan_report_fails_with_the_bwrap_error_and_never_runs_unmasked() {
    let scene = Scene::new();
    scene.exe(
        "bin/bwrap",
        "echo 'bwrap: No permissions to create a new namespace' >&2\nexit 1\n",
    );
    scene.recorder("bin/vulkaninfo", "vulkaninfo", 0);
    scene.exe("bin/python3", "echo ok\n");
    scene.recorder(HOST, "host", 0);
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(run.code, Some(1));
    assert_eq!(
        lines_of(&run.stdout, "error"),
        ["error\tbwrap: No permissions to create a new namespace"]
    );
    assert!(scene.recorded("vulkaninfo").is_none(), "no unmasked run");
    assert!(scene.recorded("host").is_none(), "no unmasked run");
    let sandbox = lines_of(&run.stdout, "sandbox");
    assert_eq!(sandbox.len(), 1, "{}", run.stdout);
    assert!(sandbox[0].starts_with("sandbox\tfail\t"), "{}", sandbox[0]);
    assert!(sandbox[0].contains("No permissions"), "{}", sandbox[0]);
    let encoder = lines_of(&run.stdout, "encoder");
    assert_eq!(encoder.len(), 1, "{}", run.stdout);
    assert!(encoder[0].starts_with("encoder\terror\t"), "{}", encoder[0]);
    assert!(encoder[0].contains("No permissions"), "{}", encoder[0]);
}

/// A machine whose Vulkan report passes: its exit status is the report's,
/// whatever the probes find.
fn passing_report(scene: &Scene) {
    scene.bwrap();
    scene.exe(
        "bin/vulkaninfo",
        "printf 'GPU0:\\n\\tdeviceType = PHYSICAL_DEVICE_TYPE_CPU\\n'\n",
    );
}

#[test]
fn test_healthcheck_prints_kcmp_and_nested_sandbox_lines() {
    podstage_testkit::covers!("F-DOC-07");
    // (answer of the kcmp probe, expected status, a word of the detail)
    let kcmp = [
        ("ok", "ok", "answers"),
        ("errno 1", "warn", "seccomp"),
        ("errno 38", "warn", "kernel"),
        ("errno 22", "fail", "errno 22"),
        ("garbage", "fail", "garbage"),
    ];
    for (answer, status, word) in kcmp {
        let scene = Scene::new();
        passing_report(&scene);
        scene.probes(answer);
        let run = scene.run("healthcheck.sh", &[]);
        assert_eq!(run.code, Some(0), "{answer}: {}", run.stdout);
        let lines = lines_of(&run.stdout, "kcmp");
        assert_eq!(lines.len(), 1, "{answer}: {}", run.stdout);
        let fields: Vec<&str> = lines[0].splitn(3, '\t').collect();
        assert_eq!(fields[1], status, "{answer}: {}", lines[0]);
        assert!(fields[2].contains(word), "{answer}: {}", lines[0]);
    }

    // A probe that cannot run fails with its last error line.
    let scene = Scene::new();
    passing_report(&scene);
    scene.probes("ok");
    scene.exe(
        "bin/python3",
        "echo 'Traceback (most recent call last):' >&2\necho 'OSError: no libc' >&2\nexit 1\n",
    );
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(run.code, Some(0));
    let line = lines_of(&run.stdout, "kcmp")[0];
    assert!(line.starts_with("kcmp\tfail\t"), "{line}");
    assert!(line.contains("OSError: no libc"), "{line}");

    // kcmp's number is the x86_64 one: elsewhere the probe does not guess.
    let scene = Scene::new();
    passing_report(&scene);
    scene.probes("ok");
    scene.exe("bin/uname", "echo aarch64\n");
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(
        lines_of(&run.stdout, "kcmp"),
        ["kcmp\tinfo\tnot checked on aarch64"]
    );

    // The nested sandbox: bwrap in bwrap, as every app of a stream runs.
    let scene = Scene::new();
    passing_report(&scene);
    scene.probes("ok");
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(
        lines_of(&run.stdout, "sandbox"),
        ["sandbox\tok\tbwrap nests a sandbox in a sandbox"]
    );
    let calls = fs::read_to_string(scene.path("record/bwrap.calls")).expect("bwrap ran");
    assert!(
        calls.lines().any(|l| l
            == "--unshare-user --unshare-pid --bind / / --dev /dev --proc /proc -- \
                bwrap --unshare-user --dev-bind / / -- true"),
        "{calls}"
    );
    fs::write(scene.path("record/bwrap.nest-fails"), "").expect("mark");
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(run.code, Some(0), "the report's status: {}", run.stdout);
    let line = lines_of(&run.stdout, "sandbox")[0];
    assert!(line.starts_with("sandbox\tfail\t"), "{line}");
    assert!(line.contains("Permission denied"), "{line}");
}

/// The real probe under the machine's `python3`: it runs and answers,
/// whatever this machine's kernel and seccomp allow.
#[test]
fn test_kcmp_probe_runs_under_python() {
    let scene = Scene::new();
    passing_report(&scene);
    scene.recorder(HOST, "host", 0);
    let run = scene.run("healthcheck.sh", &[]);
    let line = lines_of(&run.stdout, "kcmp");
    assert_eq!(line.len(), 1, "{}", run.stdout);
    let fields: Vec<&str> = line[0].splitn(3, '\t').collect();
    assert!(
        ["ok", "warn", "info"].contains(&fields[1]) || fields[2].starts_with("kcmp(2) fails"),
        "the probe itself ran: {}",
        line[0]
    );
}

#[test]
fn test_healthcheck_prints_the_encoder_line() {
    podstage_testkit::covers!("F-DOC-07");
    let scene = Scene::new();
    passing_report(&scene);
    scene.probes("ok");
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(
        lines_of(&run.stdout, "encoder"),
        [format!("encoder\tvulkan-video\t{CAPS}")]
    );

    // No stream host: the image is of an older recipe.
    fs::remove_file(scene.path(HOST)).expect("remove host");
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(run.code, Some(0));
    let line = lines_of(&run.stdout, "encoder")[0];
    assert!(line.starts_with("encoder\terror\t"), "{line}");
    assert!(
        line.contains(&scene.path(HOST).display().to_string()),
        "{line}"
    );

    // A failing probe: its exit status and its last error line.
    scene.exe(HOST, "echo 'ERROR no Vulkan device' >&2\nexit 3\n");
    let run = scene.run("healthcheck.sh", &[]);
    assert_eq!(run.code, Some(0));
    let line = lines_of(&run.stdout, "encoder")[0];
    assert!(line.starts_with("encoder\terror\t"), "{line}");
    assert!(line.contains("exited with 3"), "{line}");
    assert!(line.contains("ERROR no Vulkan device"), "{line}");
}
