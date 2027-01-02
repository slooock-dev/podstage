//! `podstage steam` as a process: the list and the orders, without a
//! service to work on them.

mod support;

use std::path::PathBuf;

use podstage_testkit::steam_cache::{App, Cache, Depot, Package};
use podstage_testkit::{covers, put};
use support::{Cli, wait_for};

/// `stream-a` signed in to an account with two games.
fn signed_in(cli: &Cli) {
    cli.config("schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 52000\nsteam = true\n");
    let home = cli.data().join("homes/stream-a");
    put(
        home.join(".local/share/Steam/config/loginusers.vdf"),
        "\"users\"\n{\n\t\"76561190000000001\"\n\t{\n\t\t\"AccountName\"\t\t\"player_one\"\n\
         \t\t\"PersonaName\"\t\t\"Player One\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\
         \t\t\"MostRecent\"\t\t\"1\"\n\t\t\"Timestamp\"\t\t\"1700000000\"\n\t}\n}\n",
    );
    Cache::new()
        .package(Package::new(5, &[1001, 1002]))
        .app(App::game(1001, "Demo Racer", "Demo Racer").depot(Depot::new(6).size(3 << 20)))
        .app(App::game(1002, "Tiles & Co", "Tiles"))
        .write(&home);
}

/// The host's own folder of Steam games with `Demo Racer` in it.
fn installed(cli: &Cli) -> PathBuf {
    let steamapps = cli.data().join("steam-library/steamapps");
    put(steamapps.parent().unwrap().join(".podstage-library"), "");
    put(steamapps.join("common/Demo Racer/game.bin"), [1; 4096]);
    put(
        steamapps.join("appmanifest_1001.acf"),
        "\"AppState\"\n{\n\t\"appid\"\t\t\"1001\"\n\t\"name\"\t\t\"Demo Racer\"\n\
         \t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Demo Racer\"\n\
         \t\"SizeOnDisk\"\t\t\"4096\"\n}\n",
    );
    steamapps
}

#[test]
fn test_without_a_signed_in_sandbox_nothing_is_ordered() {
    covers!("F-CLI-26");
    let cli = Cli::new();
    cli.two();
    assert_eq!(
        cli.ok(&["steam", "list"]).out,
        "No sandbox is signed in to Steam.\n"
    );
    let refused = cli.run(&["steam", "install", "1001"]);
    assert_eq!(refused.code, 1, "{refused:?}");
    assert!(refused.err.contains("no_login"), "{refused:?}");
    assert_eq!(cli.ok(&["steam", "status"]).out, "Nothing is ordered.\n");
    let none = cli.run(&["steam", "cancel", "1001"]);
    assert!(none.code == 1 && none.err.contains("not_found"), "{none:?}");
    assert_eq!(cli.run(&["steam", "install", "racer"]).code, 2);
}

#[test]
fn test_the_list_and_a_remove_without_a_service() {
    covers!("F-CLI-26", "F-STM-03");
    let cli = Cli::new();
    signed_in(&cli);
    let steamapps = installed(&cli);
    let list = cli.ok(&["steam", "list"]).out;
    let rows: Vec<Vec<&str>> = list
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert_eq!(rows[0], ["1001", "4", "KiB", "installed", "Demo", "Racer"]);
    assert_eq!(rows[1], ["1002", "Tiles", "&", "Co"]);
    assert!(
        rows[2]
            .join(" ")
            .starts_with("2 game(s) of sandbox 'stream-a', "),
        "{list}"
    );
    let installed = cli.ok(&["steam", "list", "--installed"]).out;
    assert!(!installed.contains("Tiles"), "{installed}");

    let again = cli.run(&["steam", "install", "1001"]);
    assert!(
        again.code == 1 && again.err.contains("appid: the game is installed already"),
        "{again:?}"
    );
    let removed = cli.ok(&["steam", "remove", "1001"]);
    assert_eq!(removed.out, "removing Demo Racer\nDone.\n", "{removed:?}");
    assert!(!steamapps.join("common/Demo Racer").exists());
    assert!(!steamapps.join("appmanifest_1001.acf").exists());
    assert_eq!(cli.ok(&["steam", "update"]).out, "Nothing to update.\n");
}

/// Without the session image Steam cannot start: the order stays and the
/// command says so.
#[test]
fn test_an_order_that_has_to_wait_stays() {
    covers!("F-CLI-26", "F-STM-03");
    let cli = Cli::new();
    signed_in(&cli);
    let ran = cli.run(&["steam", "install", "1001"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("the order waits"), "{ran:?}");
    let status = cli.ok(&["steam", "status"]).out;
    assert!(
        status.contains("1001  install  Demo Racer: waiting\n"),
        "{status}"
    );
    cli.ok(&["steam", "cancel", "1001"]);
}

/// With a service the command leaves the work to it.
#[test]
fn test_the_service_works_on_an_order() {
    covers!("F-CLI-26", "F-STM-03");
    let cli = Cli::new();
    signed_in(&cli);
    let port = podstage_testkit::net::free_port();
    let config = cli.root().join("cfg/podstage/podstage.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    put(&config, text + &format!("\n[web]\nport = {port}\n"));
    let steamapps = installed(&cli);
    let mut serve = cli
        .command(&["serve"])
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(cli.root().join("serve.log")).unwrap())
        .spawn()
        .unwrap();
    let socket = cli.root().join("run/podstage-api-dev/api.sock");
    wait_for(&mut serve, || {
        std::os::unix::net::UnixStream::connect(&socket).is_ok()
    });
    let ran = cli.run(&["steam", "remove", "1001"]);
    let _ = serve.kill();
    serve.wait().unwrap();
    let said = std::fs::read_to_string(cli.root().join("serve.log")).unwrap();
    assert_eq!(ran.code, 0, "{ran:?}\n{said}");
    assert!(
        ran.out.starts_with("The service works on it") && ran.out.ends_with("Done.\n"),
        "{ran:?}"
    );
    assert!(!steamapps.join("common/Demo Racer").exists(), "{said}");
}
