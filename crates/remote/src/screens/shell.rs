//! The router's screen: the shared [`App`].

use std::cell::RefCell;
use std::rc::Rc;

use podstage_sdlui::{Action, Frame, Hints, Id, Next, Screen};

use super::App;

/// One per page or overlay, see the module of [`App`].
pub struct Shell(Rc<RefCell<App>>);

impl Shell {
    pub fn new(app: Rc<RefCell<App>>) -> Shell {
        Shell(app)
    }

    fn after(&self, before: u64, changed: bool) -> Next {
        let app = self.0.borrow();
        if app.quit {
            Next::Quit
        } else if app.generation != before {
            Next::Replace(Box::new(Shell(self.0.clone())))
        } else if changed {
            Next::Redraw
        } else {
            Next::Stay
        }
    }
}

impl Screen for Shell {
    fn view(&self, f: &mut Frame) {
        self.0.borrow().view(f);
    }

    fn on(&mut self, a: Action) -> Next {
        let before = self.0.borrow().generation;
        self.0.borrow_mut().act(a);
        self.after(before, true)
    }

    fn point(&mut self, id: Id) {
        self.0.borrow_mut().point(id);
    }

    fn tick(&mut self, now_ms: u64) -> Next {
        let before = self.0.borrow().generation;
        let changed = self.0.borrow_mut().tick(now_ms);
        self.after(before, changed)
    }

    fn takes_text(&self) -> bool {
        self.0.borrow().takes_text()
    }

    fn hints(&self) -> Option<Hints> {
        Some(self.0.borrow().hints())
    }
}
