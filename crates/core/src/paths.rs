//! Where podstage keeps its files and what it names outside of them.
//!
//! The only reader of the process environment in the core. One value per
//! process, resolved at start and passed down; tests and isolated runs
//! build their own with [`Paths::under`] or [`Paths::from_vars`].

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use podstage_proto::i18n::env_lang;
use podstage_proto::{Code, Sid};

use crate::error::{Error, Result};
use crate::fsx;

/// The variable that names the GPU vendor in place of detection
/// ([`Paths::gpu_vendor_override`]); messages name it from here.
pub const GPU_VENDOR_VAR: &str = "PODSTAGE_GPU_VENDOR";

/// The certificate of the host identity in [`Paths::identity_dir`], as
/// `podstage-host identity new` writes it: its presence is the identity's.
pub const IDENTITY_CERT: &str = "cert.pem";

/// Steam's layout below a HOME, relative to it: where the Steam of a
/// sandbox keeps its data, and where the desktop's keeps it by default.
pub mod steam_home {
    /// Steam's folder.
    pub const ROOT: &str = ".local/share/Steam";
    /// The `steamapps` of its own library.
    pub const STEAMAPPS: &str = ".local/share/Steam/steamapps";
    /// Its per-app compat data; a proton prefix is `<COMPATDATA>/<appid>`.
    pub const COMPATDATA: &str = ".local/share/Steam/steamapps/compatdata";
    /// Its settings, the compat tool mappings among them.
    pub const CONFIG: &str = ".local/share/Steam/config/config.vdf";
    /// Its custom compat tools.
    pub const TOOLS: &str = ".local/share/Steam/compatibilitytools.d";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// `$XDG_CONFIG_HOME/podstage`.
    pub config_dir: PathBuf,
    /// `$XDG_DATA_HOME/podstage`. Holds data of 0.10 too (overlays, saves,
    /// games, own copies, prefix locks): their layout is shared with it.
    pub data_dir: PathBuf,
    /// `$XDG_RUNTIME_DIR`, None when unset.
    pub runtime_dir: Option<PathBuf>,
    /// Empty by default. Suffixes every name outside the data folders
    /// (containers, network, unit, desktop entry, runtime folders), so a
    /// development run beside an installed podstage shares none of them.
    pub instance: String,
    /// `PODSTAGE_GPU_VENDOR`, lowercased; None when unset or empty.
    pub gpu_vendor_override: Option<String>,
    /// The user's home directory: `HOME` when it is absolute, else None.
    /// Expands the `~` forms of the config ([`Paths::expand_home`]).
    pub home: Option<PathBuf>,
    /// The running program's executable; None when it cannot be told. In
    /// an AppImage this lies in its mount, which is gone after the exit:
    /// [`Paths::appimage`] is the file to name then.
    pub exe: Option<PathBuf>,
    /// `APPIMAGE` when it is absolute: the AppImage file this program runs
    /// from, not its mount. None outside an AppImage.
    pub appimage: Option<PathBuf>,
    /// `INVOCATION_ID` is set: this process runs as a systemd unit, whose
    /// stop kills every process of its cgroup. A session start then runs
    /// podman in a scope of its own (R-RUN-18).
    pub under_unit: bool,
    /// The environment's language ([`env_lang`]): the PC's, where the
    /// config says `auto` and no device is asked.
    pub lang: &'static str,
}

/// Longest instance name. It ends up in unit, container and file names.
const INSTANCE_MAX: usize = 32;

impl Paths {
    /// Resolves from the process environment: `XDG_CONFIG_HOME`,
    /// `XDG_DATA_HOME`, `XDG_RUNTIME_DIR`, `PODSTAGE_INSTANCE`,
    /// `PODSTAGE_GPU_VENDOR`, `APPIMAGE`, `INVOCATION_ID`, the variables of
    /// the language, the home
    /// directory for the XDG defaults and [`Paths::home`], and the running
    /// executable.
    pub fn from_env() -> Result<Paths> {
        let mut paths = Paths::from_vars(|name| match name {
            "HOME" => std::env::home_dir().map(PathBuf::into_os_string),
            _ => std::env::var_os(name),
        })?;
        paths.exe = std::env::current_exe().ok();
        Ok(paths)
    }

    /// [`Paths::from_env`] over a given lookup. An XDG value that is empty
    /// or relative is ignored, as the XDG spec says, and so is such a
    /// HOME; a relative one would resolve against whatever folder each
    /// process starts in. Refused: no home directory where an XDG default
    /// needs it, and an instance name outside `[a-z0-9][a-z0-9-]*` of at
    /// most 32 bytes. [`Paths::exe`] stays None: it is no variable.
    pub fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Result<Paths> {
        let absolute = |name: &str| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = || {
            absolute("HOME").ok_or_else(|| {
                Error::new(
                    Code::Invalid,
                    "no home directory: set HOME, or XDG_CONFIG_HOME and XDG_DATA_HOME",
                )
            })
        };
        let config_base = match absolute("XDG_CONFIG_HOME") {
            Some(dir) => dir,
            None => home()?.join(".config"),
        };
        let data_base = match absolute("XDG_DATA_HOME") {
            Some(dir) => dir,
            None => home()?.join(".local/share"),
        };
        let instance = var("PODSTAGE_INSTANCE")
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !instance.is_empty() && !valid_instance(&instance) {
            return Err(Error::new(
                Code::Invalid,
                format!(
                    "PODSTAGE_INSTANCE {instance:?} is not [a-z0-9][a-z0-9-]* of at most {INSTANCE_MAX} bytes"
                ),
            ));
        }
        let gpu_vendor_override = var(GPU_VENDOR_VAR)
            .map(|v| v.to_string_lossy().trim().to_lowercase())
            .filter(|v| !v.is_empty());
        Ok(Paths {
            config_dir: config_base.join("podstage"),
            data_dir: data_base.join("podstage"),
            runtime_dir: absolute("XDG_RUNTIME_DIR"),
            instance,
            gpu_vendor_override,
            home: absolute("HOME"),
            exe: None,
            appimage: absolute("APPIMAGE"),
            under_unit: var("INVOCATION_ID").is_some_and(|v| !v.is_empty()),
            lang: env_lang(|name| var(name).map(|v| v.to_string_lossy().into_owned())),
        })
    }

    /// Everything under `root`: `config/`, `data/`, `runtime/`, the home
    /// `home/`; no instance, no known executable, no AppImage, no unit,
    /// English.
    pub fn under(root: &Path) -> Paths {
        Paths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            runtime_dir: Some(root.join("runtime")),
            instance: String::new(),
            gpu_vendor_override: None,
            home: Some(root.join("home")),
            exe: None,
            appimage: None,
            under_unit: false,
            lang: "en",
        }
    }

    /// A config path with its `~` form expanded: `~` is [`Paths::home`],
    /// `~/rest` is `rest` below it (`~//srv` is `<home>/srv`, never
    /// `/srv`). Any other path comes back as written. `Code::Invalid` for
    /// a `..` component after `~/`, which would name a folder outside the
    /// home, and for a `~` form while no home is known. Neither error
    /// carries the path.
    pub fn expand_home(&self, path: &str) -> Result<PathBuf> {
        let rest = match path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => rest,
            _ => return Ok(PathBuf::from(path)),
        };
        let mut parts = Vec::new();
        for part in Path::new(rest).components() {
            match part {
                Component::Normal(name) => parts.push(name),
                Component::ParentDir => {
                    return Err(Error::new(
                        Code::Invalid,
                        "a path after ~/ must not contain ..",
                    ));
                }
                Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
            }
        }
        let mut out = self.home.clone().ok_or_else(|| {
            Error::new(
                Code::Invalid,
                "no home directory to expand ~ in: set HOME to an absolute path",
            )
        })?;
        out.extend(parts);
        Ok(out)
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("podstage.toml")
    }

    /// The config file of 0.10 and older. Never read; only its existence is
    /// noticed.
    pub fn old_config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    /// The folder of the sandbox HOMEs while `app.sandbox_root` is empty
    /// (`Config::sandbox_root`).
    pub fn default_sandbox_root(&self) -> PathBuf {
        self.data_dir.join("homes")
    }

    /// The folder of this host's own Steam library while
    /// `host.steam_library` is not set (`steam::shared::place`).
    pub fn default_steam_library(&self) -> PathBuf {
        self.data_dir.join("steam-library")
    }

    /// State of this program, apart from everything an older version wrote.
    pub fn state_dir(&self) -> PathBuf {
        self.data_dir.join("state")
    }

    /// The notes a person dismissed (`ops::settings::dismiss_hint`).
    pub fn hints_file(&self) -> PathBuf {
        self.state_dir().join("hints.json")
    }

    /// The Steam leases, one lock file per sandbox.
    pub fn leases_dir(&self) -> PathBuf {
        self.state_dir().join("leases")
    }

    /// The records of sandbox renames and root moves under way.
    pub fn moves_dir(&self) -> PathBuf {
        self.state_dir().join("moves")
    }

    /// The record that saves of sandbox `sid` did not reach the host
    /// (`saves::pending`). Filed by sandbox, as the HOME it guards.
    pub fn saves_pending(&self, sid: &Sid) -> PathBuf {
        self.state_dir()
            .join("saves-pending")
            .join(format!("{sid}.json"))
    }

    /// The state of one session (its state file).
    pub fn session_dir(&self, sid: &Sid) -> PathBuf {
        self.state_dir().join("sessions").join(sid.as_str())
    }

    /// The folder bound into the session container of `sid`:
    /// `runtime_dir/podstage-sessions/<sid>`, without a runtime dir
    /// `state/share/<sid>`. Never inside `runtime_dir/podstage` or
    /// `data_dir/runtime/podstage`, which 0.10 binds writable into its
    /// container.
    pub fn share_dir(&self, sid: &Sid) -> PathBuf {
        self.shares_dir().join(sid.as_str())
    }

    /// The folder of every session's [`Paths::share_dir`]. A session's app
    /// sees its own share dir read-only but for its `app` folder; no row or
    /// bind may mount this folder (`places::Guards`).
    pub fn shares_dir(&self) -> PathBuf {
        match &self.runtime_dir {
            Some(rt) => rt.join(self.suffixed("podstage-sessions")),
            None => self.state_dir().join("share"),
        }
    }

    /// The API socket: `runtime_dir/podstage-api/api.sock`, without a
    /// runtime dir `state/api/api.sock`. Never in a folder bound into a
    /// container: whoever reaches it has every route without a token.
    pub fn api_socket(&self) -> PathBuf {
        match &self.runtime_dir {
            Some(rt) => rt.join(self.suffixed("podstage-api")),
            None => self.state_dir().join("api"),
        }
        .join("api.sock")
    }

    /// The head's socket: `runtime_dir/podstage-host<suffix>/head.sock`,
    /// without a runtime dir `state/head<suffix>/head.sock`. Its folder is
    /// bound into the head container only: whoever reaches the socket pairs
    /// devices and answers launches. The folder carries the instance in
    /// both places: `data_dir` is shared by every instance, and the
    /// uninstall of one removes its folder.
    pub fn head_socket(&self) -> PathBuf {
        match &self.runtime_dir {
            Some(rt) => rt.join(self.suffixed("podstage-host")),
            None => self.state_dir().join(self.suffixed("head")),
        }
        .join(podstage_proto::host::HEAD_SOCKET)
    }

    /// The host's files: `data_dir/host`, with the identity
    /// ([`Paths::identity_dir`]), the caps file ([`Paths::caps_file`]) and
    /// the stream page's certificate ([`Paths::stream_page_file`]).
    pub fn host_dir(&self) -> PathBuf {
        self.data_dir.join("host")
    }

    /// The host identity devices pair with: certificate
    /// ([`IDENTITY_CERT`]), key, unique id.
    pub fn identity_dir(&self) -> PathBuf {
        self.host_dir().join("identity")
    }

    /// What the GPU encodes, as `podstage-host caps` wrote it.
    pub fn caps_file(&self) -> PathBuf {
        self.host_dir().join("caps.json")
    }

    /// The key and certificate the service serves the stream page with. A
    /// browser keeps its exception by the certificate: a file made anew asks
    /// every browser again.
    pub fn stream_page_file(&self) -> PathBuf {
        self.host_dir().join("stream-page.json")
    }

    /// The binary every session runs from outside its HOME:
    /// `data_dir/bin/podstage`, bound read-only into each session. A
    /// session that could write it would choose what the host's `podman
    /// exec` runs in every later session.
    pub fn session_binary(&self) -> PathBuf {
        self.data_dir.join("bin").join("podstage")
    }

    /// This program's folders, as named (not resolved): the data and the
    /// config folder, and below the runtime folder the API socket's folder,
    /// the head socket's folder and [`Paths::shares_dir`]. The one list of
    /// both fences (the own-file fence, the browse rules). The rest of the
    /// runtime folder is not this program's: a game folder on a gvfs mount
    /// lies there, and fencing it refuses that game's MO2 starts and own
    /// files.
    pub fn program_folders(&self) -> Vec<PathBuf> {
        let mut out = vec![self.data_dir.clone(), self.config_dir.clone()];
        out.extend(self.api_socket().parent().map(Path::to_path_buf));
        out.extend(self.head_socket().parent().map(Path::to_path_buf));
        out.push(self.shares_dir());
        out
    }

    pub fn overlays_dir(&self) -> PathBuf {
        self.data_dir.join("overlays")
    }

    pub fn saves_dir(&self) -> PathBuf {
        self.data_dir.join("saves")
    }

    pub fn games_dir(&self) -> PathBuf {
        self.data_dir.join("games")
    }

    pub fn own_dir(&self) -> PathBuf {
        self.data_dir.join("own")
    }

    /// Prefix locks, the folder 0.10 locks in: a prefix held by either
    /// version is held for both.
    pub fn locks_dir(&self) -> PathBuf {
        self.data_dir.join("locks")
    }

    pub fn art_dir(&self) -> PathBuf {
        self.data_dir.join("art")
    }

    /// `podstage-session-<sid>`, `podstage-session-_runtime` for
    /// [`Sid::RUNTIME`].
    pub fn container_name(&self, sid: &Sid) -> String {
        self.suffixed(&format!("podstage-session-{sid}"))
    }

    /// The session image this program builds and runs:
    /// `localhost/podstage-session[-<instance>]:latest`.
    pub fn session_image(&self) -> String {
        self.image_tag("latest")
    }

    /// The image that was active before: the way back of the AppImage
    /// before (`podman::image`).
    pub fn previous_image(&self) -> String {
        self.image_tag("previous")
    }

    /// The tag of a build until its check passed. Nothing starts from it.
    pub fn next_image(&self) -> String {
        self.image_tag("next")
    }

    fn image_tag(&self, tag: &str) -> String {
        format!("localhost/{}:{tag}", self.suffixed("podstage-session"))
    }

    /// The head container: `podstage-host<suffix>`, the session image in
    /// mode `head`.
    pub fn head_container(&self) -> String {
        self.suffixed("podstage-host")
    }

    /// The switch of the LAN between the sessions: `podstage-lan<suffix>`.
    /// Not `podstage-session-…`: a listing of the sessions leaves it out.
    pub fn lan_container(&self) -> String {
        self.suffixed("podstage-lan")
    }

    /// The range of the LAN between the sessions and each sandbox's address
    /// in it (`session::lifecycle`).
    pub fn lan_file(&self) -> PathBuf {
        self.state_dir().join("lan.json")
    }

    pub fn unit_name(&self) -> String {
        format!("{}.service", self.suffixed("podstage"))
    }

    pub fn desktop_entry_name(&self) -> String {
        format!("{}.desktop", self.suffixed("podstage"))
    }

    /// The icon name of the menu and autostart entries, also the file name
    /// of the icon without `.svg`.
    pub fn icon_name(&self) -> String {
        self.suffixed("podstage")
    }

    /// The icon name of the tray's monochrome mark, which a panel
    /// recolours, also its file name without `.svg`.
    pub fn symbolic_icon_name(&self) -> String {
        format!("{}-symbolic", self.icon_name())
    }

    /// [`Paths::symbolic_icon_name`] of the mark that leaves a badge room.
    pub fn badged_icon_name(&self) -> String {
        format!("{}-badged-symbolic", self.icon_name())
    }

    /// The transient unit that runs an uninstall the service hands off.
    pub fn uninstall_unit_name(&self) -> String {
        self.suffixed("podstage-uninstall")
    }

    /// The transient unit that changes the version of podstage and watches
    /// over the new one (`setup::selfupdate`).
    pub fn update_unit_name(&self) -> String {
        self.suffixed("podstage-update")
    }

    /// The transient unit that runs the Steam of a host login the service
    /// starts: `podstage-login-<sid>`.
    pub fn host_login_unit_name(&self, sid: &Sid) -> String {
        self.suffixed(&format!("podstage-login-{sid}"))
    }

    /// `name`, or `name-<instance>` when an instance is set.
    fn suffixed(&self, name: &str) -> String {
        if self.instance.is_empty() {
            name.to_owned()
        } else {
            format!("{name}-{}", self.instance)
        }
    }
}

/// `path` with `.` components and repeated slashes dropped and each `..`
/// taking away the component before it, lexically: nothing on disk is
/// looked at. An absolute path never climbs above `/`. The one fold,
/// [`fsx::fold`].
pub fn normalize(path: &Path) -> PathBuf {
    fsx::fold(path)
}

/// `path` with every symbolic link resolved as far as the path exists and
/// the rest taken lexically: POSIX `realpath` without `strict`, what
/// Python's `Path.resolve()` answers. A link that leads nowhere is
/// followed to its target. A component that cannot be looked at counts as
/// no link, and past [`fsx::LINKS_MAX`] links one is taken as it stands.
/// Creates nothing. A relative `path` comes back [`normalize`]d, never
/// joined to the working folder.
///
/// The rule of names taken from a path: the overlay key of a sandbox HOME
/// and the prefix lock's name are hashed from this spelling, as 0.10
/// hashed them; another rule orphans the overlay storage and splits the
/// prefix lock of every path that holds a link, silently. Besides that it
/// is the second spelling of a guard ([`crate::config::folders::spellings`])
/// and tells where a link leads, a dangling one too. A comparison of two
/// paths that needs neither uses [`fsx::canonicalize_lax`].
pub fn resolve(path: &Path) -> PathBuf {
    if !path.is_absolute() {
        return normalize(path);
    }
    let mut out = PathBuf::from("/");
    let mut todo: Vec<OsString> = Vec::new();
    push_parts(&mut todo, path);
    let mut links = 0;
    while let Some(part) = todo.pop() {
        if part == ".." {
            out.pop();
            continue;
        }
        let next = out.join(&part);
        let is_link = std::fs::symlink_metadata(&next).is_ok_and(|m| m.file_type().is_symlink());
        if is_link
            && links < fsx::LINKS_MAX
            && let Ok(target) = std::fs::read_link(&next)
        {
            links += 1;
            if target.is_absolute() {
                out = PathBuf::from("/");
            }
            push_parts(&mut todo, &target);
            continue;
        }
        out = next;
    }
    out
}

/// `paths`, then the canonical spelling ([`std::fs::canonicalize`], one
/// call each) of every one that resolves: a comparison against the list
/// meets a folder in either spelling, whatever links lie on its way. One
/// that does not resolve (gone, unreadable) keeps its written spelling
/// only. Each path is resolved as often as it is listed: the caller
/// removes repeats first where it counts the calls.
pub fn with_canonical(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let resolved: Vec<PathBuf> = paths
        .iter()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .collect();
    paths.extend(resolved);
    paths
}

/// The names and `..` of `path`, last first, onto the stack `todo`.
pub(crate) fn push_parts(todo: &mut Vec<OsString>, path: &Path) {
    let parts: Vec<OsString> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => Some(name.to_owned()),
            Component::ParentDir => Some(OsString::from("..")),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => None,
        })
        .collect();
    todo.extend(parts.into_iter().rev());
}

fn valid_instance(s: &str) -> bool {
    let b = s.as_bytes();
    let ok = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    b.len() <= INSTANCE_MAX && b.first().is_some_and(ok) && b.iter().all(|c| ok(c) || *c == b'-')
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Paths, steam_home};

    #[test]
    fn test_steam_home_paths_lie_in_its_root() {
        let root = format!("{}/", steam_home::ROOT);
        for rel in [
            steam_home::STEAMAPPS,
            steam_home::COMPATDATA,
            steam_home::CONFIG,
            steam_home::TOOLS,
        ] {
            assert!(rel.starts_with(&root), "{rel}");
        }
        let apps = format!("{}/", steam_home::STEAMAPPS);
        assert!(steam_home::COMPATDATA.starts_with(&apps));
    }

    #[test]
    fn test_session_image_carries_the_instance() {
        let mut paths = Paths::under(Path::new("/scratch"));
        assert_eq!(paths.session_image(), "localhost/podstage-session:latest");
        paths.instance = "dev".into();
        assert_eq!(
            paths.session_image(),
            "localhost/podstage-session-dev:latest"
        );
    }
}
