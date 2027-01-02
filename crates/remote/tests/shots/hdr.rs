//! The Stream screen of a host that offers HDR, on a screen that has it on.

use podstage_remote::stream::Field;

use super::*;

impl Scenes {
    pub fn hdr(&mut self, lang: &'static str) -> Vec<(String, App)> {
        let mut stream = self.tiles();
        let base = stream.host().base.clone();
        stream.state.stream_mut(&base).hdr = true;
        stream.host_mut().hello.as_mut().expect("a hello").lang = Some(lang.to_owned());
        pick(&mut stream, Pick::Stream);
        let Page::Stream(page) = &mut stream.page else {
            panic!("the Stream screen");
        };
        page.hdr = true;
        let at = Field::shown(true).iter().position(|f| *f == Field::Hdr);
        page.focus = at.expect("the HDR row");
        vec![(format!("stream-hdr-{lang}"), stream)]
    }
}
