//! The controller a session sees in place of this device's own, where its
//! user chose one: the client keeps the choice, the player acts on it.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Controller {
    /// The one each pad is.
    #[default]
    Automatic,
    Xbox,
    PlayStation,
}

impl Controller {
    const ALL: [Controller; 3] = [
        Controller::Automatic,
        Controller::Xbox,
        Controller::PlayStation,
    ];

    /// In files and arguments.
    pub fn name(self) -> &'static str {
        match self {
            Controller::Automatic => "automatic",
            Controller::Xbox => "xbox",
            Controller::PlayStation => "playstation",
        }
    }

    pub fn of_name(name: &str) -> Option<Controller> {
        Controller::ALL.into_iter().find(|c| c.name() == name)
    }

    /// The one after or before it, round and round.
    pub fn turned(self, back: bool) -> Controller {
        let (all, by) = (Controller::ALL, if back { 2 } else { 1 });
        all[(self as usize + by) % all.len()]
    }

    pub fn is_automatic(&self) -> bool {
        *self == Controller::Automatic
    }
}
