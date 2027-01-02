//! The name entry of a new sandbox, on the start page of a device that
//! manages the host.

use podstage_proto::api::SandboxNew;
use podstage_sdlui::tr;

use crate::screens::entry::Field;
use crate::screens::pc::Key;
use crate::screens::{App, Msg, Page};

/// A sandbox name: a unit instance and a folder.
const NAME_MAX: usize = 32;
const NAME_ROWS: [&str; 3] = ["abcdefghijklm", "nopqrstuvwxyz", "0123456789-_"];

/// A name `config` accepts: `[a-z0-9][a-z0-9_-]*`.
fn name_problem(lang: &str, name: &str) -> Option<String> {
    let first = name.chars().next();
    (!first.is_some_and(|c| c.is_ascii_alphanumeric()))
        .then(|| tr(lang, "Start with a letter or digit.", &[]))
}

impl App {
    /// Opens the name entry of a new sandbox on `host`.
    pub(super) fn enter_name(&mut self, host: Key) {
        let lang = self.lang();
        let title = match self.pc(host).filter(|_| self.several()) {
            Some(pc) => tr(
                lang,
                "New sandbox on {host}",
                &[("host", &self.pc_name(pc))],
            ),
            None => tr(lang, "New sandbox", &[]),
        };
        let field = Field::new(title, &NAME_ROWS, NAME_MAX, "");
        let field = field.placeholder(tr(lang, "Type a name", &[]));
        if let Page::Tiles(page) = &mut self.page {
            page.entry = Some((host, field));
            self.generation += 1;
        }
    }

    pub(super) fn create(&mut self, host: Key, name: String) {
        let lang = self.lang().to_owned();
        let client = self.pc(host).and_then(|pc| pc.client.clone());
        let Page::Tiles(page) = &mut self.page else {
            return;
        };
        if let Some(problem) = name_problem(&lang, &name) {
            if let Some((_, field)) = &mut page.entry {
                field.error = problem;
            }
            return;
        }
        let Some(client) = client else { return };
        let request: Result<SandboxNew, _> =
            serde_json::from_value(serde_json::json!({ "name": name }));
        if let Ok(request) = request {
            self.ask(host, move || {
                Msg::Created(client.sandboxes_add(&request).map(|s| s.name))
            });
        }
    }
}
