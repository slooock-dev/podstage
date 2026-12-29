//! Which routes a test calls. A test declares them with [`calls!`];
//! `xtask contracts` reads the ids from the source and fails for a
//! contract route no test declares. The declaration is checked: the test
//! fails when it did not send one of its routes, so an id cannot stay
//! behind a removed request.

use std::cell::RefCell;
use std::collections::BTreeSet;

use podstage_service::routes::{self, Found};

thread_local! {
    /// The routes this thread sent since its last declaration.
    static SENT: RefCell<BTreeSet<&'static str>> = const { RefCell::new(BTreeSet::new()) };
}

/// Declares the routes the rest of the block calls; see the module.
#[macro_export]
macro_rules! calls {
    ($($id:literal),+ $(,)?) => {
        let _calls = $crate::common::calls::Declared::new(&[$($id),+]);
    };
}

/// Notes the route of a request that is about to be sent.
pub fn sent(method: &str, target: &str) {
    thread_local! {
        static ROUTER: routes::Router = routes::table().expect("the route table");
    }
    let path = target.split('?').next().unwrap_or(target);
    ROUTER.with(|router| {
        if let Found::Route { route, .. } = router.find(method, path) {
            SENT.with_borrow_mut(|sent| sent.insert(route.id));
        }
    });
}

/// Fails the test at the end of the block for a declared route that was not
/// sent on this thread.
pub struct Declared(&'static [&'static str]);

impl Declared {
    pub fn new(ids: &'static [&'static str]) -> Declared {
        SENT.with_borrow_mut(BTreeSet::clear);
        Declared(ids)
    }
}

impl Drop for Declared {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let missing: Vec<&str> = SENT.with_borrow(|sent| {
            self.0
                .iter()
                .filter(|id| !sent.contains(*id))
                .copied()
                .collect()
        });
        assert!(missing.is_empty(), "declared and never sent: {missing:?}");
    }
}
