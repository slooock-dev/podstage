//! `cargo deny check advisories` for the locked crates: vulnerable, unsound,
//! unmaintained and yanked ones fail unless `deny.toml` ignores them.

use std::process::Command;

/// The only commands that need the network: the RustSec database, and the
/// crates.io index entries that carry the yanked flag. `cargo deny fetch
/// index` keeps an entry that is already cached, `cargo update` asks for
/// each one again.
const FETCH: &[&[&str]] = &[
    &["deny", "fetch", "db"],
    &["update", "--dry-run", "--quiet"],
];
/// Offline, so that a failure here is a finding and never the network. An
/// index entry that cannot be read is only a warning by default, which
/// would pass a yanked crate.
const CHECK: &[&str] = &[
    "deny",
    "--offline",
    "check",
    "--deny",
    "index-failure",
    "advisories",
];

pub fn run_gate() -> Result<(), String> {
    check(|args| {
        Command::new("cargo")
            .args(args)
            .status()
            .map(|status| status.success())
            .map_err(|e| format!("cannot start cargo: {e}"))
    })
}

/// `cargo` runs one cargo command and tells whether it succeeded. A failed
/// fetch fails the check: a cached database would pass what it predates.
fn check(mut cargo: impl FnMut(&[&str]) -> Result<bool, String>) -> Result<(), String> {
    for fetch in FETCH {
        if !cargo(fetch)? {
            return Err(format!(
                "cargo {} failed (needs network; cargo's error is above): \
                 advisories are not checked, every other step passed",
                fetch.join(" ")
            ));
        }
    }
    if !cargo(CHECK)? {
        return Err("update the crate, or ignore the finding with its reason \
                    under [advisories] in deny.toml"
            .to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs [`check`] with the given results and returns the commands it ran.
    fn run(results: &[bool]) -> (Result<(), String>, Vec<String>) {
        let mut ran = Vec::new();
        let result = check(|args| {
            ran.push(args.join(" "));
            Ok(results[ran.len() - 1])
        });
        (result, ran)
    }

    #[test]
    fn test_advisories_refreshes_the_index_and_then_checks_offline() {
        let (result, ran) = run(&[true, true, true]);
        assert_eq!(result, Ok(()));
        assert_eq!(
            ran,
            [
                "deny fetch db",
                "update --dry-run --quiet",
                "deny --offline check --deny index-failure advisories",
            ]
        );
    }

    #[test]
    fn test_advisories_without_network_fail_and_say_unchecked() {
        for results in [&[false][..], &[true, false]] {
            let (result, ran) = run(results);
            let err = result.unwrap_err();
            assert!(err.contains("network"), "{err}");
            assert!(err.contains("not checked"), "{err}");
            assert_eq!(
                ran.len(),
                results.len(),
                "a cached state must not be checked"
            );
        }
    }

    #[test]
    fn test_advisories_finding_fails_and_names_the_ignore_list() {
        let (result, _) = run(&[true, true, false]);
        let err = result.unwrap_err();
        assert!(err.contains("deny.toml"), "{err}");
    }
}
