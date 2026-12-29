//! The client names the core only for the paths and the runner.

use std::fs;
use std::path::Path;

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `line` without its `//` comment; a `//` inside a string literal stays.
fn code_of(line: &str) -> String {
    let (mut out, mut in_str, mut escaped) = (String::new(), false, false);
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            break;
        }
        out.push(c);
        i += 1;
    }
    out
}

#[test]
fn test_the_scan_reads_strings_and_whole_segments() {
    assert_eq!(
        code_of(r#"let u = "http://x"; // podstage_core::bad"#),
        r#"let u = "http://x"; "#
    );
    assert!(!code_of("// podstage_core::x").contains("podstage_core"));
    assert!(code_of(r#"let s = "// podstage_core::x";"#).contains("podstage_core"));
}

#[test]
fn test_the_client_names_only_core_paths_and_run() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    assert!(files.len() >= 4);
    let mut named = 0;
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        for (n, line) in text.lines().enumerate() {
            let code = code_of(line);
            let mut rest = code.as_str();
            while let Some(at) = rest.find("podstage_core") {
                rest = &rest[at + "podstage_core".len()..];
                named += 1;
                let segment = |name: &str| {
                    rest.strip_prefix("::")
                        .and_then(|r| r.strip_prefix(name))
                        .is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
                };
                assert!(
                    segment("paths") || segment("run"),
                    "{}:{} names the core outside paths and run: {line}",
                    file.display(),
                    n + 1
                );
            }
        }
    }
    assert!(named > 0, "the scan found no use of the core at all");
}
