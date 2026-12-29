//! The boxes over the home screen: a title, lines, a column of buttons and
//! at most one destructive action on a hold button. Every overlay, the
//! running game's two included, is one [`Panel`].

use podstage_proto::GameId;
use podstage_proto::api::Side;
use podstage_sdlui::chrome::Dialog;
use podstage_sdlui::widgets::{Button, Frame, Image, Kind as Look, color};
use podstage_sdlui::{Dir, tr};

/// What a button or the hold of a panel does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Back,
    ShowPodstage,
    EndGame,
    OpenMenu,
    Close,
    Conflicts,
    Volume,
    About,
    EndSession,
    ConfirmEndSession,
    Cancel,
    Pick(GameId),
    Keep(GameId, Side),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Starting,
    Running,
    Menu,
    About,
    Conflicts,
    Question,
    Busy,
    Details,
}

/// The first id of a panel's buttons, above every id of the home screen.
pub const FIRST_ID: usize = 10_000;

#[derive(Debug, Clone)]
pub struct Panel {
    pub kind: Kind,
    pub title: String,
    pub lines: Vec<(String, color::Color)>,
    pub buttons: Vec<(String, Choice)>,
    pub focus: usize,
    /// The destructive action: Y or the pointer held.
    pub hold: Option<(String, Choice)>,
    pub picture: Option<Image>,
    /// Lines of a log below the rest, one row each; such a panel is wide.
    pub log: Vec<String>,
}

impl Panel {
    pub fn new(kind: Kind, title: String) -> Panel {
        Panel {
            kind,
            title,
            lines: Vec::new(),
            buttons: Vec::new(),
            focus: 0,
            hold: None,
            picture: None,
            log: Vec::new(),
        }
    }

    pub fn line(mut self, text: impl Into<String>, color: color::Color) -> Panel {
        self.lines.push((text.into(), color));
        self
    }

    pub fn button(mut self, label: String, choice: Choice) -> Panel {
        self.buttons.push((label, choice));
        self
    }

    pub fn hold(mut self, label: String, choice: Choice) -> Panel {
        self.hold = Some((label, choice));
        self
    }

    /// Up and down move; false when nothing did.
    pub fn go(&mut self, dir: Dir) -> bool {
        let to = match dir {
            Dir::Up => self.focus.checked_sub(1),
            Dir::Down => Some(self.focus + 1).filter(|&f| f < self.buttons.len()),
            Dir::Left | Dir::Right => None,
        };
        to.inspect(|&f| self.focus = f).is_some()
    }

    pub fn focused(&self) -> Option<&Choice> {
        self.buttons.get(self.focus).map(|(_, c)| c)
    }

    /// The box on a panel over the scrim. The way back is the primary of
    /// the running game's panels; an action that ends the session is
    /// destructive.
    pub fn view(&self, f: &mut Frame) {
        let primary = matches!(self.kind, Kind::Running | Kind::Starting);
        let buttons: Vec<Button> = self
            .buttons
            .iter()
            .enumerate()
            .map(|(i, (label, choice))| {
                let look = match choice {
                    Choice::EndSession | Choice::ConfirmEndSession => Look::Destructive,
                    _ if primary && i == 0 => Look::Primary,
                    _ => Look::Secondary,
                };
                Button::new(&**label).focused(i == self.focus).kind(look)
            })
            .collect();
        f.dialog(&Dialog {
            title: &self.title,
            lines: &self.lines,
            picture: self.picture.as_ref(),
            buttons: &buttons,
            first: FIRST_ID,
            hold: self.hold.as_ref().map(|(label, _)| label.as_str()),
            log: &self.log,
            wide: !self.log.is_empty(),
            ..Dialog::default()
        });
    }
}

/// "Starting" until the game's window maps; past the slow limit, a way
/// back and End game.
pub fn starting(lang: &str, name: &str, slow: bool) -> Panel {
    let p = Panel::new(
        Kind::Starting,
        tr(lang, "Starting {name} …", &[("name", name)]),
    );
    if !slow {
        return p;
    }
    p.line(
        tr(lang, "No window yet. A first start can take a minute.", &[]),
        color::SECONDARY,
    )
    .button(tr(lang, "Show podstage", &[]), Choice::ShowPodstage)
    .hold(tr(lang, "End game", &[]), Choice::EndGame)
}

/// Over the running game, opened by Guide.
pub fn running(lang: &str, name: &str) -> Panel {
    Panel::new(
        Kind::Running,
        tr(lang, "{name} is running.", &[("name", name)]),
    )
    .button(tr(lang, "Back to the game", &[]), Choice::Back)
    .button(tr(lang, "Menu", &[]), Choice::OpenMenu)
    .hold(tr(lang, "End game", &[]), Choice::EndGame)
}

/// The panel of an End game in progress: nothing to press.
pub fn ending(lang: &str, kind: Kind, name: &str) -> Panel {
    Panel::new(kind, tr(lang, "Ending {name} …", &[("name", name)]))
}
