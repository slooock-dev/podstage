//! A PC that sleeps and can be woken: the page of a single one and the
//! group of one among several, each with its wait and after one in vain.

use super::*;

impl Scenes {
    pub fn sleeping(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let up = FakeHost::start(move |r| {
            let mut h = hello();
            (h["host"], h["lang"]) = (json!("pc-a"), json!(lang));
            if r.path == "/api/v1/hello" {
                ok(h)
            } else {
                answer(r)
            }
        });
        let known = |base: &str, name: &str, wake: Option<&str>| Known {
            host: base.to_owned(),
            token: "test-token".to_owned(),
            device: "tablet".to_owned(),
            name: name.to_owned(),
            cert: None,
            wake: wake.and_then(|w| w.parse().ok()),
        };
        let asleep = known(&self.down.base, "pc-b", Some("02:00:5e:10:00:0f"));
        let mut app = |several: bool, presses: bool, wait_ms: u64| {
            let mut state = ClientState::default();
            state.use_first(asleep.clone(), None);
            if several {
                state.use_first(known(&up.base, "pc-a", None), Some("pc-b"));
            }
            let mut env = self.home.env();
            env.lang = lang.to_owned();
            let mut app = App::new(env, state, StartMode::Tiles, "", "");
            let away = tr(lang, "Not reachable", &[]);
            until("the silent PC", || {
                self.now += 100;
                app.tick(self.now);
                let pcs = app.pcs();
                let line = |pc| app.pc_line(pc).map(|(text, _)| text);
                if several {
                    line(&pcs[1]).as_ref() == Some(&away) && pcs[0].state.is_some()
                } else {
                    app.overlay.is_some()
                }
            });
            if several {
                app.host_mut().previews.insert(sid("stream-a"), preview());
            }
            app.act(Action::Move(Dir::Down));
            if presses {
                app.act(Action::Confirm);
                assert!(matches!(app.overlay, Some(Overlay::Wake(_))));
                self.now += wait_ms;
                app.tick(self.now);
            }
            app
        };
        let all = [
            ("offered", false, false, 0),
            ("waits", false, true, 17_500),
            ("in-vain", false, true, 60_000),
            ("several-offered", true, false, 0),
            ("several-waits", true, true, 17_500),
            ("several-in-vain", true, true, 60_000),
        ];
        let named = |(name, several, presses, wait)| {
            (format!("wake-{name}-{lang}"), app(several, presses, wait))
        };
        all.into_iter().map(named).collect()
    }
}
