//! Properties over generated documents: text VDF splices, hostile bytes,
//! and the binary writer over built trees. Configuration in
//! [`vdf_gen::config`].

use podstage_core::steam::binvdf::{self, BinDoc, Field, Value};
use podstage_core::steam::vdf;
use podstage_proto::Code;
use proptest::prelude::*;
use proptest::sample::Index;

use super::recordings::text;
use super::vdf_gen::{
    self, Pair, decode, eol_near, escape, inserted, line_end, line_start, render, styles, trees,
};

type Check = Result<(), TestCaseError>;

fn fail(e: impl std::fmt::Display) -> TestCaseError {
    TestCaseError::fail(e.to_string())
}

/// Unchanged when the old value already reads as `value`, else the bytes
/// between the quotes replaced by `value` escaped.
fn value_set(bytes: &[u8], pair: &Pair, value: &str) -> Vec<u8> {
    match pair.raw.as_deref().and_then(decode) {
        Some(old) if old == value => bytes.to_vec(),
        _ => [&bytes[..=pair.open], &escape(value), &bytes[pair.close..]].concat(),
    }
}

fn refs(path: &[String]) -> Vec<&str> {
    path.iter().map(String::as_str).collect()
}

/// `path` in capitals when `shout`: keys match without regard to case.
fn spelled(path: &[String], shout: bool) -> Vec<String> {
    let case = |k: &String| {
        if shout {
            k.to_ascii_uppercase()
        } else {
            k.clone()
        }
    };
    path.iter().map(case).collect()
}

fn same_path(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// Every generated value other than those under `skip` reads the same.
fn others_unchanged(pairs: &[Pair], skip: &[String], before: &vdf::Doc, after: &vdf::Doc) -> Check {
    for p in pairs.iter().filter(|p| p.raw.is_some()) {
        if p.path.len() >= skip.len() && same_path(&p.path[..skip.len()], skip) {
            continue;
        }
        prop_assert_eq!(
            after.get(&refs(&p.path)),
            before.get(&refs(&p.path)),
            "{:?}",
            p.path
        );
    }
    Ok(())
}

fn reparse(bytes: &[u8]) -> Result<vdf::Doc, TestCaseError> {
    vdf::Doc::parse(bytes).map_err(|e| TestCaseError::fail(format!("{e}\n{}", text(bytes))))
}

/// The lines `set` added at `at` for the new key `"fresh"` in the block of
/// the pair `parent` (the top level for None). Their key line is indented
/// like the key lines of the block, else one step deeper than the block's
/// own line (the document's step, a tab where no block shows one). Every
/// line break they hold is the one of the line they join: the last
/// sibling of their kind, else the block's opening brace, else on top the
/// first pair.
fn new_lines_fit(
    bytes: &[u8],
    out: &[u8],
    pairs: &[Pair],
    parent: Option<usize>,
    block: bool,
    unit: &str,
    at: usize,
) -> Check {
    let siblings: Vec<&Pair> = pairs.iter().filter(|q| q.parent == parent).collect();
    let indent_of = |p: &Pair| text(&bytes[line_start(bytes, p.start)..p.start]);
    let want = match (siblings.first(), parent) {
        (Some(first), _) => indent_of(first),
        (None, Some(i)) => {
            let step = if pairs.iter().any(|q| q.parent.is_some()) {
                unit
            } else {
                "\t"
            };
            indent_of(&pairs[i]) + step
        }
        (None, None) => String::new(),
    };
    let key = out.windows(7).position(|w| w == b"\"fresh\"").unwrap();
    prop_assert_eq!(text(&out[line_start(out, key)..key]), want, "{}", text(out));

    let anchor = siblings.iter().rev().find(|q| q.raw.is_none() == block);
    let joins = match (anchor, parent) {
        (Some(sibling), _) => sibling.end,
        (None, Some(i)) => pairs[i].open,
        (None, None) => pairs[0].start,
    };
    let eol = eol_near(bytes, joins);
    // Counted, as the span can shift by bytes that repeat its neighbours.
    let added = &out[at..at + out.len() - bytes.len()];
    let lf = added.iter().filter(|&&c| c == b'\n').count();
    let cr = added.iter().filter(|&&c| c == b'\r').count();
    let want_cr = if eol == "\r\n" { lf } else { 0 };
    prop_assert!(lf >= 1 && cr == want_cr, "{eol:?}\n{}", text(out));
    Ok(())
}

fn holds_nul(fields: &[Field]) -> bool {
    fields.iter().any(|f| {
        f.key.contains(&0)
            || match &f.value {
                Value::Map(inner) => holds_nul(inner),
                Value::Str(s) => s.contains(&0),
                _ => false,
            }
    })
}

proptest! {
    #![proptest_config(vdf_gen::config())]

    #[test]
    fn prop_set_changes_only_the_target_span(
        trees in trees(),
        style in styles(),
        pick in any::<Index>(),
        what in 0..3usize,
        value in vdf_gen::new_values(),
        shout in any::<bool>(),
    ) {
        let (bytes, pairs) = render(&trees, &style);
        let before = reparse(&bytes)?;
        // Of duplicate keys a lookup reaches the first; set changes that one.
        let leaves: Vec<&Pair> = pairs.iter().filter(|p| p.raw.is_some() && !p.shadowed).collect();
        let (path, out) = if what == 0 && !leaves.is_empty() {
            // An existing value: only the bytes between its quotes change.
            let pair = *pick.get(&leaves);
            let out = before.set(&refs(&spelled(&pair.path, shout)), &value).map_err(fail)?;
            let want = value_set(&bytes, pair, &value);
            prop_assert!(out == want, "{}\n---\n{}", text(&out), text(&want));
            (pair.path.clone(), out)
        } else {
            // A new key, alone or two blocks down, in a block or on top:
            // one insertion between the braces, outside every sibling. The
            // new keys are written as the caller spells them.
            let blocks = pairs.iter().enumerate().filter(|(_, p)| p.raw.is_none() && !p.shadowed);
            let parents: Vec<Option<usize>> =
                std::iter::once(None).chain(blocks.map(|(i, _)| Some(i))).collect();
            let parent = *pick.get(&parents);
            let block = parent.map(|i| &pairs[i]);
            let base = block.map_or_else(Vec::new, |p| p.path.clone());
            let fresh: &[&str] = if what == 1 { &["fresh"] } else { &["fresh", "Deeper", "leaf"] };
            let fresh = fresh.iter().map(|k| k.to_string());
            let path: Vec<String> = base.iter().cloned().chain(fresh.clone()).collect();
            let call: Vec<String> = spelled(&base, shout).into_iter().chain(fresh).collect();
            let out = before.set(&refs(&call), &value).map_err(fail)?;
            let Some((lo, hi)) = inserted(&bytes, &out) else {
                return Err(TestCaseError::fail(format!("not one insertion:\n{}", text(&out))));
            };
            let siblings: Vec<&Pair> = pairs.iter().filter(|q| q.parent == parent).collect();
            let fits = |at: usize| {
                block.is_none_or(|p| p.open < at && at <= p.close)
                    && siblings.iter().all(|q| at <= q.start || at >= q.end)
            };
            prop_assert!((lo..=hi).any(fits), "{lo}..={hi}\n{}", text(&out));
            new_lines_fit(&bytes, &out, &pairs, parent, path.len() > base.len() + 1, style.unit, lo)?;
            // The block gains the one key; the others keep their order.
            let after = reparse(&out)?;
            let mut keys = after.keys(&refs(&base)).unwrap();
            let new = keys.iter().position(|k| *k == "fresh").unwrap();
            keys.remove(new);
            prop_assert_eq!(Some(keys), before.keys(&refs(&base)));
            (path, out)
        };
        let after = reparse(&out)?;
        prop_assert_eq!(after.get(&refs(&path)), Some(value.as_str()));
        others_unchanged(&pairs, &path, &before, &after)?;
    }

    #[test]
    fn prop_remove_changes_only_the_target_lines(
        trees in trees(),
        style in styles(),
        pick in any::<Index>(),
        shout in any::<bool>(),
    ) {
        let (bytes, pairs) = render(&trees, &style);
        let before = reparse(&bytes)?;
        let reachable: Vec<&Pair> = pairs.iter().filter(|p| !p.shadowed).collect();
        let pair = *pick.get(&reachable);
        let path = refs(&pair.path);
        let out = before.remove(&refs(&spelled(&pair.path, shout)));
        // Every key of the block that matches goes with its own lines (the
        // generator writes each pair on lines of its own); nothing else.
        let matches: Vec<&Pair> = pairs
            .iter()
            .filter(|q| q.parent == pair.parent && q.key().eq_ignore_ascii_case(pair.key()))
            .collect();
        let mut want = bytes.clone();
        for q in matches.iter().rev() {
            want.drain(line_start(&bytes, q.start)..line_end(&bytes, q.end));
        }
        prop_assert!(out == want, "{}\n---\n{}", text(&out), text(&want));
        let after = reparse(&out)?;
        prop_assert!(after.get(&path).is_none() && after.keys(&path).is_none());
        others_unchanged(&pairs, &pair.path, &before, &after)?;
    }

    #[test]
    fn prop_hostile_bytes_parse_or_refuse(
        text_bytes in vdf_gen::soup(b"\"{}\\/\n\r\t a\xff"),
        binary in vdf_gen::soup(b"\x00\x01\x02\x03\x07\x08\x0a\x05a"),
    ) {
        // Never a panic; what parses takes edits that parse again, or
        // refuses them.
        if let Ok(doc) = vdf::Doc::parse(&text_bytes) {
            for set in [doc.set(&["a", "b", "c"], "v\""), doc.set(&["a"], "v")] {
                match set {
                    Ok(out) => drop(reparse(&out)?),
                    Err(e) => prop_assert_eq!(e.code, Code::Invalid),
                }
            }
            reparse(&doc.remove(&["a"]))?;
        }
        if let Ok(doc) = binvdf::parse(&binary) {
            prop_assert_eq!(doc.to_bytes().map_err(fail)?, binary);
        }
    }

    #[test]
    fn prop_built_binvdf_writes_what_parse_reads(root in vdf_gen::bin_fields()) {
        let doc = BinDoc { root };
        match doc.to_bytes() {
            Ok(bytes) => {
                prop_assert!(!holds_nul(&doc.root));
                prop_assert_eq!(binvdf::parse(&bytes).map_err(fail)?, doc);
            }
            Err(e) => {
                prop_assert_eq!(e.code, Code::Invalid);
                prop_assert!(holds_nul(&doc.root), "{}", e);
            }
        }
    }
}
