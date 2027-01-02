//! An update of the client beside what it learns of its hosts meanwhile.

use podstage_core::run::SystemRunner;
use podstage_proto::api::API_LEVEL;
use podstage_remote::{launchsh, update};
use podstage_testkit::wait;
use sha2::{Digest, Sha256};

use super::*;

const PACKAGE: &[u8] = b"#!/bin/sh\necho podstage 99.0.0\n";

/// A podstage with the API over TLS that offers [`PACKAGE`]. While `held` it
/// sends no package, while `silent` it answers nothing.
fn offering(name: &'static str, held: &Arc<AtomicBool>, silent: &Arc<AtomicBool>) -> FakeHost {
    let (held, silent) = (held.clone(), silent.clone());
    let sha256: String = Sha256::digest(PACKAGE)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let host = FakeHost::start(move |r: &Req| {
        if silent.load(Ordering::SeqCst) {
            return Answer {
                status: 0,
                headers: String::new(),
                body: Vec::new(),
            };
        }
        match r.path.as_str() {
            HELLO => {
                let mut h = hello();
                h["host"] = json!(name);
                h["version"] = json!("99.0.0");
                h["api"] = json!(API_LEVEL);
                h["client"] = json!({"version": "99.0.0", "sha256": sha256, "size": PACKAGE.len()});
                h["api_tls"] = json!(true);
                ok(h)
            }
            update::PACKAGE_PATH => {
                while held.load(Ordering::SeqCst) {
                    std::thread::sleep(PAUSE);
                }
                Answer {
                    status: 200,
                    headers: String::new(),
                    body: PACKAGE.to_vec(),
                }
            }
            _ => plain(false)(r),
        }
    });
    host.show(Some(&Arc::new(Identity::new())));
    host
}

/// The update saves the state it began with. A host that came back during
/// the download is pinned by then, and the next client would start without:
/// its token would go out over http again.
#[test]
fn test_an_update_keeps_a_certificate_learned_meanwhile() {
    covers!("F-CLT-12");
    let on = |v| Arc::new(AtomicBool::new(v));
    let (held, silent) = (on(true), on(true));
    let a = offering("pc-a", &held, &on(false));
    let b = offering("pc-b", &on(false), &silent);
    let home = Home::new("");
    let data = home.dirs().data;
    std::fs::create_dir_all(&data).expect("folder");
    std::fs::write(data.join(update::CURRENT), "old client").expect("client");
    launchsh::write(&data).expect("launch.sh");
    let known = |host: &FakeHost, name: &str| Known {
        host: host.base.clone(),
        token: format!("token-{name}"),
        device: "tablet".to_owned(),
        name: name.to_owned(),
        cert: None,
        wake: None,
    };
    drop(client(&[known(&a, "pc-a"), known(&b, "pc-b")], &home));
    let mut env = home.env();
    env.runner = Arc::new(SystemRunner);
    let app = App::new(env, saved(&home), StartMode::Tiles, "", "");
    let mut c = Client { app, now: 0 };
    c.until("the offer", |a| {
        matches!(a.overlay, Some(Overlay::Update(_)))
    });
    c.app.act(Action::Confirm);
    wait::until("the download", || a.count(update::PACKAGE_PATH) > 0);
    silent.store(false, Ordering::SeqCst);
    c.until("the certificate of pc-b", |a| {
        a.state.hosts[0].cert.is_some()
    });
    let pinned = saved(&home).hosts[0].cert;
    assert!(pinned.is_some());
    held.store(false, Ordering::SeqCst);
    c.until("the install", |a| a.exec.is_some());
    let file = saved(&home);
    assert_eq!(file.hosts[0].cert, pinned);
    assert_eq!(file.pending_version, "99.0.0");
}
