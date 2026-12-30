pub mod advisories;
pub mod catalog;
pub mod contracts;
pub mod dev_image;
pub mod embedded;
pub mod features;
pub mod fs_guard;
pub mod gate;
pub mod golden;
pub mod layers;
pub mod lines;
pub mod links;
pub mod names;
pub mod notices;
pub mod routes;
pub mod shellcheck;
pub mod surface;
pub mod tokens;
pub mod tracked;
#[cfg(test)]
pub mod tree;
pub mod walk;
pub mod web;

use std::path::PathBuf;

/// The `--root PATH` of a command that takes no other option: the
/// repository root, `.` without it.
pub fn root_arg(args: &[String]) -> Result<PathBuf, String> {
    options(args, &[]).map(|(root, _)| root)
}

/// The `--root PATH` of a command and which of its switches `flags` were
/// given. Any other argument is an error.
pub fn options<'a>(args: &'a [String], flags: &[&str]) -> Result<(PathBuf, Vec<&'a str>), String> {
    let mut root = PathBuf::from(".");
    let mut given = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(it.next().ok_or("--root needs a path")?),
            flag if flags.contains(&flag) => given.push(flag),
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok((root, given))
}
