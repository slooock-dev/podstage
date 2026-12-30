//! The client's rule of `cargo xtask layers`: `crates/client/src`, its
//! binaries under `src/bin` included, names `podstage_core` only as
//! `podstage_core::paths` and `podstage_core::run`. A group import
//! (`podstage_core::{..}`) or another path fails. Comments and string
//! literals are skipped.

use std::fs;
use std::path::Path;

use crate::cmd::walk::{self, Skip};
use crate::rustlex::{Tok, lex};

const SRC: &str = "crates/client/src";
/// The core modules the client may name.
const ALLOWED: [&str; 2] = ["paths", "run"];

/// Fails on each name of the core outside [`ALLOWED`], and when the scan
/// reads no use of the core at all: a moved folder would pass silently.
pub fn check(root: &Path) -> Result<(), String> {
    let mut named = 0;
    let mut errors = Vec::new();
    let src = root.join(SRC);
    for path in walk::files(&src, &["rs"], Skip::NOTHING)? {
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let toks = lex(&text);
        for (i, t) in toks.iter().enumerate() {
            if t.tok != Tok::Ident("podstage_core".to_owned()) {
                continue;
            }
            named += 1;
            let next = |n: usize| toks.get(i + n).map(|t| &t.tok);
            let allowed = match (next(1), next(2)) {
                (Some(Tok::PathSep), Some(Tok::Ident(m))) => ALLOWED.contains(&m.as_str()),
                _ => false,
            };
            if !allowed {
                let rel = path.strip_prefix(root).unwrap_or(&path);
                errors.push(format!("{}:{}", rel.display(), t.line));
            }
        }
    }
    if named == 0 {
        return Err(format!("{SRC}: the scan found no use of the core at all"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the client names the core outside paths and run:\n  {}",
            errors.join("\n  ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::tree::Root;

    #[test]
    fn test_the_client_names_only_core_paths_and_run() {
        let root = Root::new("layers-client");
        assert!(check(&root).unwrap_err().contains("no use of the core"));
        let lib = "use podstage_core::paths::Paths; // podstage_core::bad\n\
                   /* podstage_core::bad */ let u = \"http://x podstage_core::bad\";\n\
                   pub use podstage_core::run::{Runner, SystemRunner};\n";
        root.put("crates/client/src/lib.rs", lib);
        check(&root).unwrap();
        for bad in [
            "use podstage_core::error::Result;\n",
            "use podstage_core::{paths, run};\n",
            "use podstage_core::paths_more::X;\n",
            "use podstage_core as core;\n",
        ] {
            root.put("crates/client/src/more/x.rs", &format!("\n{bad}"));
            let err = check(&root).unwrap_err();
            assert!(
                err.contains("crates/client/src/more/x.rs:2"),
                "{bad}: {err}"
            );
        }
        // A binary below src/bin is the client too.
        root.put("crates/client/src/more/x.rs", "");
        root.put(
            "crates/client/src/bin/x.rs",
            "\nuse podstage_core::sys::Procs;\n",
        );
        let err = check(&root).unwrap_err();
        assert!(err.contains("crates/client/src/bin/x.rs:2"), "{err}");
    }
}
