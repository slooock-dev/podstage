//! The parts of the uninstall as the contract lists them, the option that
//! takes each ([`gated`]), and the sentence of each reason. A detail holds
//! data only (paths, ports, image names, sandbox ids); what a part's state
//! means comes from its state and its reason, so a kept part is never
//! shown under what goes.

use std::path::Path;

use podstage_proto::Sid;
use podstage_proto::api::UninstallKey as K;
use podstage_proto::api::{
    UninstallItem, UninstallKey, UninstallRequest, UninstallState, UninstallWhy,
};

/// The request's option that takes a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opt {
    Sandboxes,
    Shared,
}

impl Opt {
    fn on(self, req: &UninstallRequest) -> bool {
        match self {
            Opt::Sandboxes => req.sandboxes,
            Opt::Shared => req.shared,
        }
    }
}

/// A part: its key, its label (a catalog key), whether the root part
/// removes it, and the option that takes it (None: every uninstall).
#[derive(Debug, Clone, Copy)]
pub(super) struct Part {
    key: UninstallKey,
    label: &'static str,
    root: bool,
    option: Option<Opt>,
}

const fn part(key: UninstallKey, label: &'static str, root: bool, option: Option<Opt>) -> Part {
    Part {
        key,
        label,
        root,
        option,
    }
}

pub(super) const UDEV: Part = part(K::Udev, crate::tr_key!("udev rules"), true, None);
pub(super) const PORTS: Part = part(K::Ports, crate::tr_key!("firewall ports"), true, None);
pub(super) const MDNS: Part = part(
    K::Mdns,
    crate::tr_key!("firewall mDNS service"),
    true,
    Some(Opt::Shared),
);
pub(super) const IMAGES: Part = part(K::Images, crate::tr_key!("session images"), false, None);
pub(super) const UNIT: Part = part(K::Unit, crate::tr_key!("service unit"), false, None);
pub(super) const HEAD: Part = part(K::Head, crate::tr_key!("head container"), false, None);
pub(super) const HOST: Part = part(K::Host, crate::tr_key!("host files"), false, None);
pub(super) const DESKTOP: Part = part(K::Desktop, crate::tr_key!("desktop entries"), false, None);
pub(super) const SANDBOXES: Part = part(
    K::Sandboxes,
    crate::tr_key!("sandboxes"),
    false,
    Some(Opt::Sandboxes),
);
pub(super) const DATA: Part = part(K::Data, crate::tr_key!("runtime data"), false, None);
pub(super) const CONFIG: Part = part(K::Config, crate::tr_key!("configuration"), false, None);

/// The part of `key`: the one table of what each key is.
const fn part_of(key: UninstallKey) -> Part {
    match key {
        K::Udev => UDEV,
        K::Ports => PORTS,
        K::Mdns => MDNS,
        K::Images => IMAGES,
        K::Unit => UNIT,
        K::Head => HEAD,
        K::Host => HOST,
        K::Desktop => DESKTOP,
        K::Sandboxes => SANDBOXES,
        K::Data => DATA,
        // Never removed, as the configuration.
        K::Config | K::Other(_) => CONFIG,
    }
}

/// `req` takes the part of `key`: it has no option, or `req` sets it.
fn takes(req: &UninstallRequest, key: UninstallKey) -> bool {
    part_of(key).option.is_none_or(|o| o.on(req))
}

/// The rows as the uninstall of `req` treats them, the one place the
/// options decide a row: a part `req` does not take is kept for
/// `option_off`, whether it would go or was not looked at; of the
/// sandboxes it takes only those `sandbox_ids` confirms ([`confirmed`],
/// every one without the list); a kept row and every other part `req`
/// takes stay as found. The inventory answers these rows,
/// the run removes exactly those in state removed, and the root steps
/// read them; a second reading of the options anywhere would let the
/// list the person confirms drift from what the run removes, silently.
pub(super) fn gated(rows: Vec<UninstallItem>, req: &UninstallRequest) -> Vec<UninstallItem> {
    rows.into_iter()
        .flat_map(|row| {
            if row.state == UninstallState::Kept {
                return vec![row];
            }
            if !takes(req, row.key) {
                return vec![UninstallItem {
                    state: UninstallState::Kept,
                    why: Some(UninstallWhy::OptionOff),
                    ..row
                }];
            }
            match &req.sandbox_ids {
                Some(list) if row.key == K::Sandboxes && row.state == UninstallState::Removed => {
                    confirmed(row, &list.0)
                }
                _ => vec![row],
            }
        })
        .collect()
}

/// `row` (a sandboxes row) naming `ids`: in `sandboxes` for a reader, and
/// joined in `detail` for a person. The one place the two are set, so
/// they never disagree.
pub(super) fn naming(row: &UninstallItem, ids: &[&str]) -> UninstallItem {
    UninstallItem {
        detail: ids.join(", "),
        sandboxes: ids.iter().map(|id| (*id).to_owned()).collect(),
        ..row.clone()
    }
}

/// The sandboxes row, which names the configured sandboxes, split by the
/// confirmed `ids`: those that go, those kept for `not_confirmed`, and as
/// an absent row the ids that are no sandbox any more.
fn confirmed(row: UninstallItem, ids: &[Sid]) -> Vec<UninstallItem> {
    let configured: Vec<&str> = row.sandboxes.iter().map(String::as_str).collect();
    let is_confirmed = |name: &&str| ids.iter().any(|id| id.as_str() == *name);
    let (going, rest): (Vec<&str>, Vec<&str>) = configured.iter().partition(|n| is_confirmed(n));
    let gone: Vec<&str> = ids
        .iter()
        .map(Sid::as_str)
        .filter(|id| !configured.contains(id))
        .collect();
    let mut out = Vec::new();
    if !going.is_empty() {
        out.push(naming(&row, &going));
    }
    if !rest.is_empty() {
        let kept = kept_as(&row, UninstallWhy::NotConfirmed, String::new());
        out.push(naming(&kept, &rest));
    }
    if !gone.is_empty() {
        let absent = UninstallItem {
            present: false,
            ..row.clone()
        };
        out.push(naming(&absent, &gone));
    }
    if out.is_empty() {
        out.push(row);
    }
    out
}

/// `row` as a piece of its part that stays for `why`, with `detail`.
pub(super) fn kept_as(row: &UninstallItem, why: UninstallWhy, detail: String) -> UninstallItem {
    UninstallItem {
        state: UninstallState::Kept,
        why: Some(why),
        detail,
        ..row.clone()
    }
}

/// `row` as a piece of its part that was not looked at, for `why`.
pub(super) fn unread_as(row: &UninstallItem, why: UninstallWhy, detail: String) -> UninstallItem {
    UninstallItem {
        state: UninstallState::Unread,
        why: Some(why),
        detail,
        present: true,
        ..row.clone()
    }
}

impl Part {
    /// The part goes (when present).
    pub(super) fn removed(self, present: bool, detail: String) -> UninstallItem {
        self.item(present, UninstallState::Removed, None, detail)
    }

    /// The part stays, for `why`.
    pub(super) fn kept(self, present: bool, why: UninstallWhy, detail: String) -> UninstallItem {
        self.item(present, UninstallState::Kept, Some(why), detail)
    }

    /// The part was not looked at: it may be there, so it is present, and
    /// nothing of it is removed.
    pub(super) fn unread(self, why: UninstallWhy, detail: String) -> UninstallItem {
        self.item(true, UninstallState::Unread, Some(why), detail)
    }

    fn item(
        self,
        present: bool,
        state: UninstallState,
        why: Option<UninstallWhy>,
        detail: String,
    ) -> UninstallItem {
        UninstallItem {
            key: self.key,
            label: self.label.to_owned(),
            present,
            state,
            why,
            detail,
            sandboxes: Vec::new(),
            root: self.root,
        }
    }
}

pub(super) fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The sentence of `why`, a catalog key with its German entry; the page
/// shows it from the served catalog.
pub fn why_text(why: UninstallWhy) -> &'static str {
    match why {
        UninstallWhy::SharedFolder => {
            crate::tr_key!("Shared with every instance and the version before; never removed.")
        }
        UninstallWhy::OtherInstall => crate::tr_key!("Starts another podstage install."),
        UninstallWhy::Unjudged => crate::tr_key!("Its launcher cannot be judged."),
        UninstallWhy::ShowsKeptEntry => crate::tr_key!("A kept entry shows it."),
        UninstallWhy::FirewallSilent => {
            crate::tr_key!("The firewall gave no answer; nothing of it is removed.")
        }
        UninstallWhy::FileUnreadable => {
            crate::tr_key!("The file that names it cannot be read; nothing of it is removed.")
        }
        UninstallWhy::NoAnswer => crate::tr_key!("Podman gave no answer; it may still be there."),
        UninstallWhy::DefaultInstance => {
            crate::tr_key!("Belongs to the default instance; its uninstall removes it.")
        }
        UninstallWhy::Failed => crate::tr_key!("Could not be removed; the log names the reason."),
        UninstallWhy::OptionOff => crate::tr_key!("Kept; the option that removes it is off."),
        UninstallWhy::NotConfirmed | UninstallWhy::Other(_) => {
            crate::tr_key!("Kept; its removal was not confirmed.")
        }
    }
}
