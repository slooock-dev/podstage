//! *Update this PC*: the question, the reason there is none, the job, the
//! wait and both ends.

use podstage_proto::api::UpdateInfo;
use podstage_remote::screens::{HostUpdate, HostUpdatePhase as Phase};

use super::*;

impl Scenes {
    pub fn host_update(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let up = FakeHost::start(move |r| {
            let mut h = hello();
            (h["host"], h["lang"]) = (json!("pc-a"), json!(lang));
            if r.path == "/api/v1/hello" {
                ok(h)
            } else {
                answer(r)
            }
        });
        let info = |install: bool, why: Option<&str>| UpdateInfo {
            current: "0.14.0".to_owned(),
            latest: "0.15.0".to_owned(),
            newer: true,
            url: String::new(),
            image_rebuild: install,
            install,
            why: why.map(str::to_owned),
        };
        let failed = [
            tr(
                lang,
                "podstage did not change to version {version}.",
                &[("version", "0.15.0")],
            ),
            tr(
                lang,
                "It did not answer. The version before runs again, with its settings and devices.",
                &[],
            ),
        ];
        let folder = "podstage cannot put a new file into the folder of its AppImage.";
        let all = [
            ("ask", Phase::Found(info(true, None))),
            ("why", Phase::Found(info(false, Some(folder)))),
            (
                "works",
                Phase::Working("Downloading the new version …".to_owned()),
            ),
            ("waits", Phase::Waiting),
            ("done", Phase::Done("0.15.0".to_owned())),
            ("failed", Phase::Failed(failed.join(" "))),
        ];
        let mut named = |(name, phase)| {
            let mut app = self.app(StartMode::Tiles, &up.base);
            until("the state", || {
                self.now += 100;
                app.tick(self.now);
                app.host().state.is_some() && app.host().hello.is_some()
            });
            app.host_mut().previews.insert(sid("stream-a"), preview());
            app.overlay = Some(Overlay::HostUpdate(HostUpdate::new(app.host().key, phase)));
            (format!("host-update-{name}-{lang}"), app)
        };
        all.into_iter().map(&mut named).collect()
    }
}
