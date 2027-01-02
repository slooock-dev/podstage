//! The update offer among several hosts.

use podstage_proto::api::API_LEVEL;
use podstage_remote::screens::UpdatePhase;

use super::*;

/// A host of `version` with a package.
fn runs(name: &'static str, version: &'static str, api: u32) -> Side {
    Side::with(name, &["stream-a"], move |r| {
        (r.path == "/api/v1/hello").then(|| {
            let mut h = hello();
            h["host"] = json!(name);
            h["version"] = json!(version);
            h["api"] = json!(api);
            h["client"] = json!({"version": version, "sha256": "0".repeat(64), "size": 7});
            ok(h)
        })
    })
}

fn offered(a: &App) -> Option<(String, String)> {
    let Some(Overlay::Update(prompt)) = &a.overlay else {
        return None;
    };
    assert!(!prompt.required);
    let host = a.pcs().iter().find(|pc| pc.key == prompt.host);
    Some((a.pc_name(host.expect("host")), prompt.version.clone()))
}

fn offer(name: &str, version: &str) -> Option<(String, String)> {
    Some((name.to_owned(), version.to_owned()))
}

#[test]
fn test_the_highest_version_of_several_hosts_is_offered_from_its_host() {
    covers!("F-UPD-02", "F-CLT-11");
    let (a, b) = (
        runs("pc-a", "99.1.0", API_LEVEL),
        runs("pc-b", "99.2.0", API_LEVEL),
    );
    let home = Home::new("");
    let data = home.dirs().data;
    std::fs::create_dir_all(&data).expect("data");
    std::fs::write(data.join(podstage_remote::update::CURRENT), "client").expect("client");
    podstage_remote::launchsh::write(&data).expect("launch.sh");
    // The higher one answers late: its offer takes the place of the first.
    b.set(HANGS);
    let mut c = client(&[&a, &b], &home);
    c.until("the first offer", |a| offered(a) == offer("pc-a", "99.1.0"));
    b.set(ANSWERS);
    c.until("the higher one", |a| offered(a) == offer("pc-b", "99.2.0"));
    let (mut c, page) = c.texts();
    let own = podstage_remote::screens::OWN_VERSION;
    let line = format!("pc-b runs podstage 99.2.0; this client is {own}.");
    in_order(&page, &[&line]);
    // Later: neither of them asks again in this run.
    c.app.act(Action::Back);
    c.now += 10_000;
    c.tick(20);
    assert_eq!(offered(&c.app), None);
    c.pick(Pick::Update);
    assert_eq!(offered(&c.app), offer("pc-b", "99.2.0"));
    c.app.act(Action::Confirm);
    c.until("the end of the try", |a| {
        matches!(&a.overlay, Some(Overlay::Update(p)) if matches!(p.phase, UpdatePhase::Failed(_)))
    });
    assert_eq!(b.host.count(podstage_remote::update::PACKAGE_PATH), 1);
    assert_eq!(a.host.count(podstage_remote::update::PACKAGE_PATH), 0);
}

#[test]
fn test_an_older_host_among_several_asks_for_no_update() {
    covers!("F-UPD-02", "F-CLT-11");
    let (a, b) = (
        runs("pc-a", "0.1.0", API_LEVEL),
        runs("pc-b", "0.2.0", API_LEVEL + 1),
    );
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |a| {
        lines(a)[0].is_empty() && a.pcs()[1].hello.is_some()
    });
    let own = podstage_remote::screens::OWN_VERSION;
    let line = format!("This PC runs podstage 0.2.0, which this client ({own}) cannot use.");
    assert_eq!(lines(&c.app)[1], line);
    c.tick(20);
    assert_eq!(offered(&c.app), None);
    c.app.act(Action::Menu);
    let Some(Overlay::Menu(menu)) = &c.app.overlay else {
        panic!("the menu");
    };
    assert!(!menu.picks.contains(&Pick::Update));
    let asked = b.host.count("/api/v1/state");
    c.now += 20_000;
    c.tick(20);
    assert_eq!(b.host.count("/api/v1/state"), asked, "another API");
}

#[test]
fn test_a_host_of_another_api_is_used_once_it_fits() {
    covers!("F-CLT-11");
    let newer = Arc::new(AtomicU8::new(0));
    let level = newer.clone();
    let a = runs("pc-a", "0.1.0", API_LEVEL);
    let b = Side::with("pc-b", &["stream-b"], move |r| {
        (r.path == "/api/v1/hello").then(|| {
            let mut h = hello();
            h["host"] = json!("pc-b");
            h["api"] = json!(API_LEVEL - 1 + u32::from(level.load(Ordering::SeqCst)));
            ok(h)
        })
    });
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    c.until("the line of another API", |a| {
        lines(a)[1].starts_with("This PC runs podstage")
    });
    // The PC is updated while the start page stays open.
    newer.store(1, Ordering::SeqCst);
    c.now += 10_000;
    c.until("its tiles", |a| {
        a.pcs()[1].shown().len() == 1 && lines(a)[1].is_empty()
    });
}
