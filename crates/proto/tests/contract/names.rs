//! Names the contract and its types never carry.

use super::{CONTRACT, contract};

/// Source files of the level 2 types.
const SOURCES: &[(&str, &str)] = &[
    ("codes.rs", include_str!("../../src/codes.rs")),
    ("api/mod.rs", include_str!("../../src/api/mod.rs")),
    ("api/routes.rs", include_str!("../../src/api/routes.rs")),
    ("api/jobs.rs", include_str!("../../src/api/jobs.rs")),
    ("api/open.rs", include_str!("../../src/api/open.rs")),
    ("api/auth.rs", include_str!("../../src/api/auth.rs")),
    ("api/devices.rs", include_str!("../../src/api/devices.rs")),
    ("api/play.rs", include_str!("../../src/api/play.rs")),
    (
        "api/sandboxes.rs",
        include_str!("../../src/api/sandboxes.rs"),
    ),
    ("api/games.rs", include_str!("../../src/api/games.rs")),
    (
        "api/games_sources.rs",
        include_str!("../../src/api/games_sources.rs"),
    ),
    (
        "api/games_files.rs",
        include_str!("../../src/api/games_files.rs"),
    ),
    ("api/saves.rs", include_str!("../../src/api/saves.rs")),
    ("api/setup.rs", include_str!("../../src/api/setup.rs")),
    ("api/settings.rs", include_str!("../../src/api/settings.rs")),
    ("api/steam.rs", include_str!("../../src/api/steam.rs")),
];

#[test]
fn test_no_stream_implementation_names() {
    let banned: Vec<String> = ["sun", "moon"]
        .iter()
        .map(|p| format!("{p}shine"))
        .collect();
    let mut texts = vec![("client-v2.json", CONTRACT)];
    texts.extend_from_slice(SOURCES);
    for (file, text) in texts {
        let low = text.to_lowercase();
        for b in &banned {
            assert!(!low.contains(b.as_str()), "{file} names {b}");
        }
    }
    // Fields that only described the stream server are not carried.
    let gone = [
        "backend",
        "pin",
        "paired",
        "pairings",
        "quality",
        "credentials",
        "web_port",
        "stream_name",
        "stream_port",
        "mo2_window",
    ];
    let c = contract();
    for (name, o) in &c.objects {
        for f in o.fields.keys() {
            // The head's PIN pairing carries one; a session's quality is
            // the streamer's figures.
            let pin = name == "PinRequest" && f == "pin";
            let figures = name == "SessionEntry" && f == "quality";
            assert!(pin || figures || !gone.contains(&f.as_str()), "{name}.{f}");
        }
    }
    for r in &c.routes {
        for g in ["pair", "connect", "quality", "credentials", "gamepad"] {
            // play.connect: what Moonlight adds and opens (design 6.16).
            let kept = ["auth.pair", "devices.pair", "play.connect"].contains(&r.id.as_str());
            let hit = r.path.split('/').any(|s| s.contains(g)) && !kept;
            assert!(!hit, "{} {}", r.id, r.path);
        }
    }
}
