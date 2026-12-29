//! What the tray says in the log when there is no session bus. This binary
//! installs its own logger to count the lines.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Request, local, opts, start_with};
use podstage_service::ServeOpts;
use podstage_service::server::Bus;
use podstage_service::tray::TrayOpts;
use podstage_service::tray::run::Checked;
use podstage_testkit::{World, covers, logs};

/// The lines about the tray at the level the product's logger shows.
fn tray() -> Vec<String> {
    logs::lines()
        .iter()
        .filter(|l| l.contains("tray") && !l.starts_with("DEBUG") && !l.starts_with("TRACE"))
        .cloned()
        .collect()
}

#[test]
fn test_no_bus_is_one_line() {
    covers!("T-TRY-03");
    logs::capture();
    let world = World::new();
    world.config("schema = 1\n");
    let missing = world.root().join("no-bus");
    let svc = start_with(
        &world,
        ServeOpts {
            tray: Some(TrayOpts {
                bus: Bus::Address(format!("unix:path={}", missing.display())),
                lang: "en".to_owned(),
                doctor: Arc::new(|_| Checked::default()),
            }),
            ..opts()
        },
    );
    let end = podstage_testkit::wait::deadline();
    while tray().is_empty() {
        assert!(Instant::now() < end, "no line about the missing bus");
        std::thread::sleep(Duration::from_millis(10));
    }
    // No retry: the line stays alone, and the service serves.
    std::thread::sleep(Duration::from_millis(300));
    let lines = tray();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("INFO: no tray: the session bus is not available"),
        "{lines:?}"
    );
    assert_eq!(local(&svc, &Request::get("/api/v1/hello")).status, 200);
    svc.stop().unwrap();
}
