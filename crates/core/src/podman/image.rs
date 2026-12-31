//! The session image: its sources, its labels, the stale check and the
//! build (F-RUN-05). The prune of superseded builds lives in `prune` and
//! is re-exported here.
//!
//! The recipe (`containers/session`) and the source bundle its Rust stage
//! compiles (`bundle`, below [`BUNDLE_DIR`]) are built into the binary and
//! staged under `data_dir/setup/image/` for `podman build`: an install path
//! may be root-owned or a FUSE mount that podman cannot read (F-CFG-12).
//! The source hash is taken over the same embedded files, so a binary and
//! the folder it staged never disagree about what an image was built from,
//! and a changed patch, lock or source of a crate the image builds marks
//! the image stale.
//! Documentation and the development recipe are no inputs (see
//! [`source_hash`]).
//!
//! The files the recipe would compile may have come with the program
//! (`prebuilt`): they derive from the hashed sources and are no input of
//! their own, so an image built either way is current.
//!
//! Labels on the image: [`SRC_HASH_LABEL`] (from the Containerfile, its
//! value passed as `SRC_HASH`), [`HOST_BUILD_LABEL`] (the same with
//! `HOST_BUILD`), [`CONTRACT_LABEL`] (the host contract its streamer
//! speaks), [`IMAGE_LABEL`] (the image name, set by the build; it marks
//! what this program built for this instance), and on a development variant
//! [`DEV_VARIANT_LABEL`].

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use include_dir::{Dir, include_dir};
use podstage_proto::Code;
use sha2::{Digest, Sha256};

pub use super::prune::{KeptImage, KeptWhy, Pruned, prune};
pub use facts::{CONTRACT_LABEL, Cache, FACTS_AGE, Facts, facts, id, labels, other_contract};
pub(crate) use facts::{ImageRow, images, images_cmd};
pub use prebuilt::{HostBuild, PREBUILT, SOURCE};

mod bundle;
mod facts;
mod prebuilt;

use super::calls::failure;
use crate::error::{Error, Result};
use crate::fsx;
use crate::locks;
use crate::run::{Cmd, Ctx, Outcome, Progress};

/// sha256 of the sources an image was built from.
pub const SRC_HASH_LABEL: &str = "io.podstage.src-hash";

/// How the stream host got into the image: [`PREBUILT`] or [`SOURCE`].
pub const HOST_BUILD_LABEL: &str = "io.podstage.host-build";

/// Set by the recipe itself, so a build outside [`build`] carries it too.
/// Every recipe of this and later versions has it; an image with the
/// source-hash label and without it is an older version's.
pub const RECIPE_LABEL: &str = "io.podstage.recipe";

/// The image name a build of this program was tagged with
/// (`Paths::session_image`). Prune removes nothing without it.
pub const IMAGE_LABEL: &str = "io.podstage.image";

/// A development variant (`Containerfile.fake`): never current, never
/// pruned.
pub const DEV_VARIANT_LABEL: &str = "io.podstage.dev-variant";

/// The recipe of the session image, embedded at compile time. `build.rs`
/// makes an added or removed file rebuild the crate.
static RECIPE: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../../containers/session");

/// The stage's folder of the source bundle, next to the recipe. The
/// recipe's Rust stage copies it; another name breaks the build.
pub const BUNDLE_DIR: &str = "source";

/// Documentation is no image input: an edit of it must not mark the image
/// stale.
const DOC_SUFFIX: &str = ".md";

/// The development recipe, built by `xtask dev-image` from the checkout,
/// never from the stage. Inside the hash it would mark every user's
/// production image stale when only the development recipe changed.
const DEV_RECIPE: &str = "Containerfile.fake";

/// Name endings of editor and patch leftovers in an embedded folder: a
/// backup, a vim swap file (it holds the user, the host and the full path),
/// a `.orig`/`.rej` of a patch run. `include_dir!` embeds them like any
/// file; [`walk`] skips them and every name that starts with a dot, so none
/// is staged, hashed or built. `xtask embedded` refuses any untracked file
/// in an embedded folder before it reaches a binary.
const LEFTOVER_ENDINGS: &[&str] = &["~", ".swp", ".swo", ".orig", ".rej"];

/// Lines of the build output an error carries, the last ones.
const TAIL_LINES: usize = 12;

/// How a line of the recipe's own scripts starts that tells the person what
/// went wrong (`arch-install.sh`); the error of a failed build starts with
/// the last one.
const SAID: &str = "podstage: ";

/// Characters kept of each of those lines. A podman error line fits; a
/// longer line is a step's command or a tool's log line, whose start says
/// what it is, and 12 lines this wide stay readable in a dialog.
const TAIL_WIDTH: usize = 200;

/// What a build's outcome keeps of each stream: the output goes through
/// the line callback, an error takes its tail from there.
const BUILD_KEPT: usize = 64 * 1024;

/// A build downloads and installs the whole userspace.
const BUILD_TIMEOUT: Duration = Duration::from_secs(7200);

/// sha256 (hex) over the embedded image inputs: per file, in byte order
/// of the paths relative to the stage, the path's length and bytes, then
/// the content's length and bytes. The recipe's documentation (`.md`) and
/// its development recipe (`Containerfile.fake`) are left out; every file
/// of the source bundle counts.
// Every edit of crates/core/src marks the image stale: the host links podstage-core.
pub fn source_hash() -> String {
    hash_of(&inputs())
}

/// A label of the local image `image`: None when the image is missing,
/// `Some("")` when it lacks the label. `Code::NoAnswer` when podman is
/// silent; a failing podman is an error, never "missing".
pub fn label(ctx: &Ctx, image: &str, key: &str) -> Result<Option<String>> {
    Ok(labels(ctx, image)?.map(|mut all| all.remove(key).unwrap_or_default()))
}

/// Whether the session image of this instance needs a build: it is missing
/// or not [`is_current`].
pub fn is_stale(ctx: &Ctx) -> Result<bool> {
    let labels = labels(ctx, &ctx.paths.session_image())?;
    Ok(!labels.is_some_and(|labels| is_current(&labels)))
}

/// Whether an image with `labels` is built from the embedded sources: its
/// source hash is theirs, and it is no development variant.
pub fn is_current(labels: &HashMap<String, String>) -> bool {
    let built_from = labels.get(SRC_HASH_LABEL).map_or("", String::as_str);
    !labels.contains_key(DEV_VARIANT_LABEL) && !built_from.is_empty() && built_from == source_hash()
}

/// Stages the embedded sources under `data_dir/setup/image/` (a file is
/// written only when it differs, a file that is no source is removed),
/// with the files that came prebuilt if [`HostBuild`] takes them, then
/// `podman build -t <image> --build-arg SRC_HASH=<hash> --build-arg
/// HOST_BUILD=<prebuilt|source> --label io.podstage.image=<image> <staged
/// folder>`. `progress` gets the way taken first, then each progress line of
/// the build (see [`Steps`]) while it runs; on a failure the error carries
/// what the recipe said last ([`SAID`]) and the last 12 lines of podman's
/// output, each cut to 200 characters. Holds the image
/// lock (`data_dir/setup/image.lock`, no wait): instances share the stage,
/// and a stage rewritten during a build gives an image whose hash names
/// other sources, silently. `Code::Busy` while another build or prune
/// holds it. `data_dir/setup` or its `image` folder as a link or a file is
/// refused before anything is written there.
pub fn build(ctx: &Ctx, progress: &dyn Progress) -> Result<()> {
    let _image = image_lock(ctx)?;
    let host = HostBuild::of(&ctx.paths, &source_hash());
    progress.step(&host.line());
    stage(&stage_dir(ctx), &host)?;
    let cmd = build_cmd(ctx, &host);
    let mut steps = Steps::default();
    let mut said = String::new();
    let mut tail = VecDeque::with_capacity(TAIL_LINES);
    let outcome = ctx.run.run_lines(&cmd, &mut |_, line| {
        let line = String::from_utf8_lossy(line);
        let line = line.trim_end();
        if line.trim().is_empty() {
            return;
        }
        let mut kept: String = line.chars().take(TAIL_WIDTH).collect();
        if kept.len() < line.len() {
            kept.push_str("...");
        }
        if let Some(text) = kept.strip_prefix(SAID) {
            said = format!("{text}\n");
        } else {
            if tail.len() == TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(kept);
        }
        if let Some(step) = steps.feed(line) {
            progress.step(&step);
        }
    });
    match outcome {
        Outcome::Ran { status: 0, .. } => Ok(()),
        Outcome::Ran { status, .. } => {
            let tail: Vec<String> = tail.into();
            Err(Error::new(
                Code::Internal,
                format!(
                    "{said}{} failed (exit {status}):\n{}",
                    cmd.display(),
                    tail.join("\n")
                ),
            ))
        }
        other => Err(failure(&cmd, other)),
    }
}

/// The `podman build` of [`build`] over the staged folder.
fn build_cmd(ctx: &Ctx, host: &HostBuild) -> Cmd {
    let image = ctx.paths.session_image();
    Cmd::new("podman")
        .args(["build", "-t", &image, "--build-arg"])
        .arg(format!("SRC_HASH={}", source_hash()))
        .arg("--build-arg")
        .arg(format!("HOST_BUILD={}", host.stage()))
        .arg("--label")
        .arg(format!("{IMAGE_LABEL}={image}"))
        .arg(stage_dir(ctx))
        .timeout(BUILD_TIMEOUT)
        .max_output(BUILD_KEPT)
}

/// The command [`build`] would run now, for a setup plan.
pub(crate) fn planned(ctx: &Ctx) -> String {
    build_cmd(ctx, &HostBuild::of(&ctx.paths, &source_hash())).display()
}

/// Writes what [`build`] stages into `dir`, a new or an empty folder, for a
/// build outside this program (`tools/build_appimage.sh`). Returns the
/// source hash and the way [`build`] would take.
pub fn write_recipe(ctx: &Ctx, dir: &Path) -> Result<(String, HostBuild)> {
    let empty = match fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_none(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(e) => return Err(Error::io("list", dir, &e)),
    };
    // The stage removes every file that is no input.
    if !empty {
        return Err(Error::new(
            Code::Invalid,
            format!("{} is not empty", dir.display()),
        ));
    }
    let hash = source_hash();
    let host = HostBuild::of(&ctx.paths, &hash);
    stage(dir, &host)?;
    Ok((hash, host))
}

/// Picks the progress lines out of the output of `podman build`, from
/// either stream: `STEP n/m: <text>`, and once a step was seen `-->
/// Using cache ...` (the step came from the cache) and `COMMIT ...` (the
/// image is written). A multi-stage build puts the stage, `[k/K] `, before
/// its step and commit lines; the progress line keeps it. After such a
/// step a `STEP` line without a stage is the output of a `RUN` command. A
/// line goes on trimmed, its white space runs after the stage collapsed to
/// one space, otherwise whole: a front end elides it to its width. Every
/// other line is no progress line.
#[derive(Default)]
struct Steps {
    seen: bool,
    staged: bool,
}

impl Steps {
    fn feed(&mut self, line: &str) -> Option<String> {
        let text = line.trim();
        let (stage, rest) = split_stage(text);
        if let Some(step) = step_line(rest) {
            if stage.is_empty() && self.staged {
                return None;
            }
            self.seen = true;
            self.staged = !stage.is_empty();
            return Some(format!("{stage}{step}"));
        }
        let cached = text
            .strip_prefix("-->")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .is_some_and(|rest| word_at(rest.trim_start(), "Using cache"));
        (self.seen && (cached || word_at(rest, "COMMIT")))
            .then(|| format!("{stage}{}", collapse(rest)))
    }
}

/// `text` as its stage prefix `[<digits>/<digits>] ` and the rest; the
/// prefix is empty when `text` starts with none.
fn split_stage(text: &str) -> (&str, &str) {
    let staged = text
        .strip_prefix('[')
        .and_then(|inner| inner.split_once("] "))
        .filter(|(count, _)| is_count(count));
    match staged {
        Some((_, rest)) => text.split_at(text.len() - rest.len()),
        None => ("", text),
    }
}

/// `<digits>/<digits>`.
fn is_count(text: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    text.split_once('/')
        .is_some_and(|(n, m)| digits(n) && digits(m))
}

/// `STEP <digits>/<digits>:<text>` as `STEP n/m: <text>`.
fn step_line(text: &str) -> Option<String> {
    let (count, rest) = text.strip_prefix("STEP ")?.split_once(':')?;
    if !is_count(count) {
        return None;
    }
    let rest = collapse(rest);
    Some(if rest.is_empty() {
        format!("STEP {count}:")
    } else {
        format!("STEP {count}: {rest}")
    })
}

/// `text` starts with the word(s) `word`, not with a longer word.
fn word_at(text: &str, word: &str) -> bool {
    text.strip_prefix(word)
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The image lock, `data_dir/setup/image.lock`, once `data_dir/setup` is
/// a real folder or absent.
pub(super) fn image_lock(ctx: &Ctx) -> Result<locks::FileGuard> {
    let setup = ctx.paths.data_dir.join("setup");
    real_dir(&setup)?;
    locks::file_lock(&setup.join("image.lock"), Duration::ZERO)
}

/// Ok when `path` is a folder (not a link to one) or absent. A link there
/// would carry the stage's writes and deletes to its target.
fn real_dir(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(Error::new(
            Code::Internal,
            format!(
                "{} is no folder (a link or a file); move it away",
                path.display()
            ),
        )
        .with("path", path.to_string_lossy().into_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io("read", path, &e)),
    }
}

/// Every file of the embedded recipe as (path relative to its folder,
/// bytes).
fn recipe() -> Vec<(PathBuf, &'static [u8])> {
    walk(&RECIPE)
}

/// Every file of an embedded folder as (path relative to it, bytes), the
/// leftovers out: a name that starts with a dot, at any level, or ends in
/// one of [`LEFTOVER_ENDINGS`].
fn walk(root: &'static Dir<'static>) -> Vec<(PathBuf, &'static [u8])> {
    let mut files = Vec::new();
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        files.extend(
            dir.files()
                .filter(|f| shipped(f.path()))
                .map(|f| (f.path().to_path_buf(), f.contents())),
        );
        dirs.extend(dir.dirs().filter(|d| shipped(d.path())));
    }
    files
}

/// Whether a path of an embedded folder ships: no part of it starts with a
/// dot, its name ends in none of [`LEFTOVER_ENDINGS`].
fn shipped(path: &Path) -> bool {
    let hidden = path
        .components()
        .any(|part| part.as_os_str().as_bytes().starts_with(b"."));
    let name = path.as_os_str().as_bytes();
    let leftover = LEFTOVER_ENDINGS
        .iter()
        .any(|ending| name.ends_with(ending.as_bytes()));
    !hidden && !leftover
}

/// The image inputs among the recipe's `files`: documentation and the
/// development recipe left out.
fn recipe_inputs<B>(mut files: Vec<(PathBuf, B)>) -> Vec<(PathBuf, B)> {
    files.retain(|(path, _)| {
        let name = path.as_os_str().as_bytes();
        !name.ends_with(DOC_SUFFIX.as_bytes()) && name != DEV_RECIPE.as_bytes()
    });
    files
}

/// Every image input as (path relative to the stage, bytes), sorted by the
/// bytes of the path: the recipe's inputs and the source bundle below
/// [`BUNDLE_DIR`].
fn inputs() -> Vec<(PathBuf, &'static [u8])> {
    let mut files = recipe_inputs(recipe());
    files.extend(
        bundle::files()
            .into_iter()
            .map(|(path, bytes)| (Path::new(BUNDLE_DIR).join(path), bytes)),
    );
    files.sort_by(|a, b| a.0.as_os_str().as_bytes().cmp(b.0.as_os_str().as_bytes()));
    files
}

fn hash_of<P: AsRef<Path>, B: AsRef<[u8]>>(inputs: &[(P, B)]) -> String {
    let mut h = Sha256::new();
    for (path, bytes) in inputs {
        let (name, bytes) = (path.as_ref().as_os_str().as_bytes(), bytes.as_ref());
        h.update((name.len() as u64).to_le_bytes());
        h.update(name);
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    }
    fsx::hex(&h.finalize())
}

/// The build context: `data_dir/setup/image`.
fn stage_dir(ctx: &Ctx) -> PathBuf {
    ctx.paths.data_dir.join("setup").join("image")
}

/// Writes the image inputs and the prebuilt files of `host` to `dir` and
/// removes every other file there. A file that holds its content already is
/// not written. Every folder an input lies in is checked first and refused
/// as a link or a file, before anything is written.
fn stage(dir: &Path, host: &HostBuild) -> Result<()> {
    real_dir(dir)?;
    let mut inputs: Vec<(PathBuf, &[u8])> = inputs();
    if let HostBuild::Prebuilt(files) = host {
        let staged = Path::new(prebuilt::STAGED_DIR);
        inputs.extend(files.iter().map(|(p, b)| (staged.join(p), b.as_slice())));
    }
    let folders: BTreeSet<&Path> = inputs
        .iter()
        .flat_map(|(path, _)| path.ancestors().skip(1))
        .filter(|folder| !folder.as_os_str().is_empty())
        .collect();
    for folder in folders {
        real_dir(&dir.join(folder))?;
    }
    for (path, bytes) in &inputs {
        fsx::write_if_changed(&dir.join(path), bytes)?;
    }
    let keep: Vec<&Path> = inputs.iter().map(|(path, _)| path.as_path()).collect();
    remove_others(dir, &keep)
}

/// Removes every file below `dir` whose path relative to it is not in
/// `keep`. Folders stay.
fn remove_others(dir: &Path, keep: &[&Path]) -> Result<()> {
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let entries = fs::read_dir(&folder).map_err(|e| Error::io("list", &folder, &e))?;
        for entry in entries {
            let entry = entry.map_err(|e| Error::io("list", &folder, &e))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|e| Error::io("read", &path, &e))?;
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            let rel = path.strip_prefix(dir).unwrap_or(&path);
            if !keep.contains(&rel) {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(Error::io("remove", &path, &e)),
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
