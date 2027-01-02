//! The session page of a sandbox another device plays: before this one asks
//! to join, while its player is asked, and after a no.

use podstage_proto::host::{Over, Sends};
use podstage_remote::flow::{Note, Status};
use podstage_remote::screens::Row;

use super::*;

impl Scenes {
    pub(super) fn beside(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let host = FakeHost::start(move |r: &Req| match r.path.as_str() {
            "/api/v1/hello" => {
                let mut h = hello();
                h["lang"] = json!(lang);
                ok(h)
            }
            "/api/v1/state" => {
                let read = serde_json::from_slice(&answer(r).body);
                let mut st: serde_json::Value = read.expect("state");
                st["sessions"][0]["stream"] = json!({
                    "state": "streaming", "device": "Tablet", "since": 1,
                    "mode": null, "codec": null, "can_join": true,
                });
                ok(st)
            }
            _ => answer(r),
        });
        let device = || "Tablet".to_owned();
        let lines = [
            ("offer", None),
            ("declined", Some(Note::Declined(device()))),
            ("player", Some(Note::Over(Some(Over::Player), device()))),
        ];
        let mut page = |note: Option<Note>| {
            let mut app = self.app(StartMode::Tiles, &host.base.clone());
            until("the state", || {
                self.now += 100;
                app.tick(self.now);
                app.host().state.is_some() && app.host().hello.is_some()
            });
            app.host_mut().previews.insert(sid("stream-a"), preview());
            let sid = sid("stream-a");
            let rows = app.rows(&sid);
            let watch = rows.iter().position(|r| *r == Row::Beside(Sends::Watch));
            let mut page = Session::new(app.host().key, sid.clone());
            page.focus = watch.expect("the way to watch");
            app.page = Page::Session(page);
            if let Some(note) = note {
                let local = app.host_mut().local.entry(sid).or_default();
                local.status = Some(Status::Beside(note));
            }
            app
        };
        let named = lines.map(|(name, note)| (format!("beside-{name}-{lang}"), page(note)));
        named.into_iter().collect()
    }
}
