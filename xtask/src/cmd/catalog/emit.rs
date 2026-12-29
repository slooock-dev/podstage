//! The generated half of `cargo xtask catalog`: `web/i18n/<lang>.json` from
//! `de.toml` and `codes.toml`, and the check that the committed files match.

use std::fs;
use std::path::Path;

use super::CATALOG;

const CODES: &str = "i18n/codes.toml";
const WEB_CATALOGS: &str = "web/i18n";

/// The catalogs as `--emit` writes them: `(file name, text)`.
fn emitted(root: &Path) -> Result<Vec<(String, String)>, String> {
    let texts = read_table(&root.join(CATALOG), CATALOG)?;
    let codes = read_table(&root.join(CODES), CODES)?;
    let section = |name: &str| -> Result<serde_json::Value, String> {
        let table = codes
            .get(name)
            .and_then(toml::Value::as_table)
            .ok_or_else(|| format!("{CODES}: no [{name}] table"))?;
        serde_json::to_value(table).map_err(|e| format!("{CODES}: {e}"))
    };
    let mut out = Vec::new();
    for (lang, texts) in [("de", Some(&texts)), ("en", None)] {
        let texts = match texts {
            Some(table) => serde_json::to_value(table).map_err(|e| format!("{CATALOG}: {e}"))?,
            None => serde_json::json!({}),
        };
        let data = serde_json::json!({
            "lang": lang,
            "texts": texts,
            "codes": section("codes")?,
            "blocker_labels": section("blocker_labels")?,
            "why": section("why")?,
            "game_status": section("game_status")?,
            "game_kind": section("game_kind")?,
        });
        let mut text = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
        text.push('\n');
        out.push((format!("{lang}.json"), text));
    }
    Ok(out)
}

/// Writes the web catalogs.
pub fn emit(root: &Path) -> Result<(), String> {
    let dir = root.join(WEB_CATALOGS);
    fs::create_dir_all(&dir).map_err(|e| format!("cannot make {WEB_CATALOGS}: {e}"))?;
    for (name, text) in emitted(root)? {
        fs::write(dir.join(&name), text)
            .map_err(|e| format!("cannot write {WEB_CATALOGS}/{name}: {e}"))?;
    }
    Ok(())
}

/// Fails on a generated catalog that differs from the sources.
pub fn check_emitted(root: &Path) -> Result<(), String> {
    for (name, text) in emitted(root)? {
        let found = fs::read_to_string(root.join(WEB_CATALOGS).join(&name)).unwrap_or_default();
        if found != text {
            return Err(format!(
                "{WEB_CATALOGS}/{name} differs from the sources; run cargo xtask catalog --emit"
            ));
        }
    }
    Ok(())
}

fn read_table(path: &Path, shown: &str) -> Result<toml::Table, String> {
    fs::read_to_string(path)
        .map_err(|e| format!("cannot read {shown}: {e}"))?
        .parse()
        .map_err(|e| format!("{shown} does not parse: {e}"))
}

/// The sentences of `codes.toml`, none when there is no such file.
pub(super) fn code_sentences(root: &Path) -> Result<Vec<String>, String> {
    let path = root.join(CODES);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let table = read_table(&path, CODES)?;
    Ok(table
        .values()
        .filter_map(toml::Value::as_table)
        .flat_map(|t| t.values().filter_map(toml::Value::as_str))
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::super::check;
    use super::super::tests::base;
    use super::*;

    #[test]
    fn test_emit_writes_the_web_catalogs_and_the_gate_sees_a_stale_one() {
        podstage_testkit::covers!("F-WEB-14");
        let t = base("emit");
        t.put(
            "i18n/codes.toml",
            "[codes]\nbusy = \"Start\"\n[blocker_labels]\n[why]\n[game_status]\n[game_kind]\n",
        );
        assert!(check_emitted(&t.0).unwrap_err().contains("--emit"));
        emit(&t.0).unwrap();
        check_emitted(&t.0).unwrap();
        let de: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(t.0.join("web/i18n/de.json")).unwrap())
                .unwrap();
        assert_eq!(de["texts"]["Start"], "Starten");
        assert_eq!(de["codes"]["busy"], "Start");
        t.put(
            "i18n/de.toml",
            "\"Start\" = \"Los\"\n\"Hello {name}\" = \"H {name}\"\n",
        );
        assert!(check_emitted(&t.0).unwrap_err().contains("de.json"));
    }

    #[test]
    fn test_a_code_sentence_needs_its_entry() {
        let t = base("codes-missing");
        t.put(
            "i18n/codes.toml",
            "[codes]\nbusy = \"Not in the catalog\"\n",
        );
        assert!(check(&t.0).unwrap_err().contains("Not in the catalog"));
    }

    #[test]
    fn test_every_uninstall_reason_has_a_sentence() {
        podstage_testkit::covers!("F-UI-09");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let codes = read_table(&root.join("i18n/codes.toml"), "codes").unwrap();
        let sentences = codes["why"].as_table().unwrap();
        let contract: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(root.join("contracts/client-v2.json")).unwrap(),
        )
        .unwrap();
        let whys = contract["enums"]["UninstallWhy"].as_array().unwrap();
        for why in whys {
            assert!(sentences.contains_key(why.as_str().unwrap()), "{why}");
        }
        assert_eq!(sentences.len(), whys.len());
    }

    #[test]
    fn test_every_blocker_code_has_a_sentence() {
        podstage_testkit::covers!("R-UI-11");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let codes = read_table(&root.join("i18n/codes.toml"), "codes").unwrap();
        let sentences = codes["codes"].as_table().unwrap();
        let contract: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(root.join("contracts/client-v2.json")).unwrap(),
        )
        .unwrap();
        let blockers = contract["blocker_codes"].as_object().unwrap();
        for code in blockers.keys() {
            assert!(sentences.contains_key(code), "no sentence for {code}");
        }
        // Beyond the blockers only codes of the contract: a refusal a
        // surface words itself.
        for code in sentences.keys() {
            assert!(contract["codes"].get(code).is_some(), "{code} is no code");
        }
    }
}
