//! The question before a session is restarted: over its page, with the codec
//! or the other settings that do not fit, a known game and none.

use podstage_remote::flow::Status;
use podstage_remote::screens::Restart;
use podstage_remote::stream::Codec;

use super::*;

impl Scenes {
    pub fn restarts(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let all = [
            ("codec", Status::CodecLocked(Codec::Av1), Some("Game A")),
            ("settings", Status::ResumeRefused, None),
            ("hdr", Status::OtherRange, Some("Game A")),
        ];
        let mut app = |why: Status, game: Option<&str>| {
            let mut app = self.session("stream-a");
            let hello = app.host_mut().hello.as_mut().expect("a hello");
            hello.lang = Some(lang.to_owned());
            let (reply, _) = mpsc::channel();
            let question = Restart::new(why, game.map(str::to_owned), reply);
            app.overlay = Some(Overlay::Ask(Ask::Restart(question)));
            app
        };
        all.into_iter()
            .map(|(name, why, game)| (format!("restart-{name}-{lang}"), app(why, game)))
            .collect()
    }
}
