//! `cargo xtask tokens [--check]`: generates `web/tokens.css` from
//! `design/tokens.toml`. With `--check` nothing is written; a generated file
//! that differs from the source fails the run and is named. A stale generated
//! file is silent otherwise: the web UI would not follow the source.

use std::path::Path;

const SOURCE: &str = "design/tokens.toml";
const CSS: &str = "web/tokens.css";

/// One `name = value` line of a section.
struct Token {
    section: String,
    key: String,
    /// Value as written: a quoted string keeps its inner text only.
    value: String,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let check = match args {
        [] => false,
        [a] if a == "--check" => true,
        _ => return Err("usage: tokens [--check]".into()),
    };
    if check {
        check_at(Path::new("."))
    } else {
        write_at(Path::new("."))
    }
}

/// The gate step.
pub fn gate_check() -> Result<(), String> {
    check_at(Path::new("."))
}

fn parse(src: &str) -> Result<Vec<Token>, String> {
    let mut out: Vec<Token> = Vec::new();
    let mut section = String::new();
    for (n, raw) in src.lines().enumerate() {
        let line = raw.trim();
        let at = |m: &str| format!("{SOURCE}:{}: {m}", n + 1);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_string();
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| at("expected name = value"))?;
        let (key, value) = (key.trim(), value.trim());
        if section.is_empty() {
            return Err(at("value before the first section"));
        }
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(at("key must be letters, digits or '-'"));
        }
        let value = match value.strip_prefix('"') {
            Some(rest) => rest
                .strip_suffix('"')
                .ok_or_else(|| at("unterminated string"))?,
            None => value,
        };
        let valid = match section.as_str() {
            "color" => {
                value.len() == 7
                    && value.starts_with('#')
                    && value[1..].chars().all(|c| c.is_ascii_hexdigit())
            }
            "font" => !value.is_empty() && !value.contains('"') && !value.contains('\\'),
            _ => value.parse::<u16>().is_ok(),
        };
        if !valid {
            return Err(at(&format!("bad value {value:?} in [{section}]")));
        }
        if out.iter().any(|t| t.section == section && t.key == key) {
            return Err(at("duplicate key"));
        }
        out.push(Token {
            section: section.clone(),
            key: key.to_string(),
            value: value.to_string(),
        });
    }
    Ok(out)
}

const HEADER: &str = "generated from design/tokens.toml by `cargo xtask tokens`; do not edit";

/// The custom properties of the web UI. The `console-*` colours are left
/// out: only the SDL surfaces use them, from the source.
fn css(tokens: &[Token]) -> String {
    let mut s = format!("/* {HEADER} */\n:root {{\n");
    for t in tokens.iter().filter(|t| !t.key.starts_with("console-")) {
        let value = match t.section.as_str() {
            "color" | "font" => t.value.clone(),
            _ => format!("{}px", t.value),
        };
        s.push_str(&format!("  --ps-{}-{}: {value};\n", t.section, t.key));
    }
    s.push_str("}\n");
    s
}

fn generate(root: &Path) -> Result<[(&'static str, String); 1], String> {
    let src = std::fs::read_to_string(root.join(SOURCE)).map_err(|e| format!("{SOURCE}: {e}"))?;
    let tokens = parse(&src)?;
    Ok([(CSS, css(&tokens))])
}

fn write_at(root: &Path) -> Result<(), String> {
    for (rel, content) in generate(root)? {
        let path = root.join(rel);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{rel}: {e}"))?;
        }
        std::fs::write(&path, content).map_err(|e| format!("{rel}: {e}"))?;
    }
    Ok(())
}

fn check_at(root: &Path) -> Result<(), String> {
    let stale: Vec<&str> = generate(root)?
        .into_iter()
        .filter(|(rel, want)| std::fs::read_to_string(root.join(rel)).ok().as_deref() != Some(want))
        .map(|(rel, _)| rel)
        .collect();
    if stale.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "stale generated file(s): {}; run `cargo xtask tokens`",
            stale.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
    }

    #[test]
    fn test_generated_files_are_current() {
        check_at(repo_root()).unwrap();
    }

    #[test]
    fn test_changed_source_value_fails_check_and_names_the_stale_file() {
        let dir = std::env::temp_dir().join(format!("podstage-tokens-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("design")).unwrap();
        let src = std::fs::read_to_string(repo_root().join(SOURCE)).unwrap();
        std::fs::write(dir.join(SOURCE), &src).unwrap();
        write_at(&dir).unwrap();
        check_at(&dir).unwrap();

        std::fs::write(dir.join(SOURCE), src.replace("\"#3d7eff\"", "\"#3d7e00\"")).unwrap();
        let err = check_at(&dir).unwrap_err();
        assert!(err.contains(CSS), "{err}");

        std::fs::write(dir.join(CSS), generate(&dir).unwrap()[0].1.clone()).unwrap();
        check_at(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The `console-*` colours are the SDL surfaces' (crates/sdlui reads
    /// them from the source); no stylesheet uses them.
    #[test]
    fn test_console_colors_stay_out_of_the_css() {
        let tokens = parse("[color]\ncard = \"#1a1d21\"\nconsole-text = \"#f1f3f6\"\n").unwrap();
        let out = css(&tokens);
        assert!(out.contains("  --ps-color-card: #1a1d21;\n"), "{out}");
        assert!(!out.contains("console"), "{out}");
    }

    #[test]
    fn test_malformed_source_is_refused() {
        assert!(parse("[color]\nx = \"red\"\n").is_err());
        assert!(parse("x = 1\n").is_err());
        assert!(parse("[space]\n4 = 4\n4 = 5\n").is_err());
    }
}
