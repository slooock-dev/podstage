//! The start page after a PC another one offered was added.

use super::*;

impl Scenes {
    pub fn offered(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let (old, new) = (Arc::new(Identity::new()), Arc::new(Identity::new()));
        let host = |name: &'static str, offers: serde_json::Value| {
            FakeHost::start(move |r| {
                let mut h = hello();
                h["host"] = json!(name);
                h["lang"] = json!(lang);
                h["api_tls"] = json!(true);
                match r.path.as_str() {
                    "/api/v1/hello" => ok(h),
                    "/api/v1/auth/pair" => ok(json!({"token": "new-token"})),
                    "/api/v1/auth/handover/done" => ok(json!({})),
                    "/api/v1/state" if name == "pc-a" => {
                        let own = vec![sandbox("stream-a", true, json!([]))];
                        let mut s = state(vec![], own);
                        s["offers"] = offers.clone();
                        ok(s)
                    }
                    _ => answer(r),
                }
            })
        };
        let b = host("pc-b", json!([]));
        b.show(Some(&new));
        let port: u16 = b.base.rsplit(':').next().unwrap().parse().unwrap();
        let offer = json!({"id": "0a1b2c3d", "host": "pc-b", "address": "127.0.0.1", "port": port,
            "cert": Fingerprint::of(new.der()).to_string(), "code": "c0de".repeat(16)});
        let a = host("pc-a", json!([offer]));
        a.show(Some(&old));
        let known = ClientState {
            host: a.base.clone(),
            token: "test-token".to_owned(),
            device: "tablet".to_owned(),
            cert: Some(Fingerprint::of(old.der())),
            ..ClientState::default()
        };
        let mut app = App::new(self.home.env(), known, StartMode::Tiles, "", "");
        until("the other PC", || {
            self.now += 100;
            app.tick(self.now);
            app.pcs().len() == 2 && app.pcs().iter().all(|pc| pc.state.is_some())
        });
        vec![(format!("several-added-{lang}"), app)]
    }
}
