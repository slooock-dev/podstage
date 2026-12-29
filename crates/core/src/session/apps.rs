//! What Moonlight sees of the host (0.11 design 6.2): one app per
//! sandbox, titled with the sandbox name, its id computed from that name
//! alone, and the name the host announces itself under.

use podstage_proto::Sid;

/// The name [`safe_name`] gives a name that keeps nothing.
const FALLBACK_NAME: &str = "podstage";

/// The Moonlight app id of `sid`: the CRC32 of the sandbox name, its low
/// 31 bits, 0 read as 1 (Moonlight takes 0 for no app). The same name
/// gives the same id after every restart and on every host, so an app a
/// client saved (a shortcut, a Steam entry) keeps opening that sandbox. A
/// rename gives a new id.
pub fn app_id(sid: &Sid) -> i32 {
    let low = crc32fast::hash(sid.as_str().as_bytes()) & 0x7fff_ffff;
    match i32::try_from(low) {
        Ok(0) | Err(_) => 1,
        Ok(id) => id,
    }
}

/// The sandbox among `sids` whose app id is `app_id`. None for none, and
/// for two of the same id: a launch of either would open a sandbox the
/// person did not pick, so neither is offered ([`listed`]).
pub fn sid_of<'a>(sids: impl IntoIterator<Item = &'a Sid>, app_id: i32) -> Option<Sid> {
    let mut found = sids.into_iter().filter(|s| self::app_id(s) == app_id);
    let first = found.next()?;
    found.next().is_none().then(|| first.clone())
}

/// `sids` with their app ids, in order, without the sandboxes whose id
/// another one shares (each such pair is one warn line: neither shows in
/// Moonlight, silently otherwise).
pub fn listed<'a>(sids: impl IntoIterator<Item = &'a Sid>) -> Vec<(Sid, i32)> {
    let all: Vec<(Sid, i32)> = sids.into_iter().map(|s| (s.clone(), app_id(s))).collect();
    all.iter()
        .filter(|(sid, id)| {
            let twin = all.iter().find(|(other, o)| o == id && other != sid);
            if let Some((other, _)) = twin {
                log::warn!("sandboxes {sid} and {other} share the Moonlight app id {id}: neither is offered; rename one");
            }
            twin.is_none()
        })
        .cloned()
        .collect()
}

/// A name moonlight-qt lists: unicode letters and digits and `-` kept,
/// every other character a `-`, runs of `-` one, none at either end,
/// `podstage` when nothing is left. moonlight-qt drops a host whose mDNS
/// name holds an underscore without a word (moonlight on Android lists
/// it, so a phone proves nothing).
pub fn safe_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        let c = if c.is_alphanumeric() { c } else { '-' };
        if !(c == '-' && out.ends_with('-')) {
            out.push(c);
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        FALLBACK_NAME.to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_safe_name_keeps_letters_digits_and_single_dashes() {
        podstage_testkit::covers!("F-BKD-02");
        assert_eq!(safe_name("podstage"), "podstage");
        assert_eq!(safe_name("my_host"), "my-host");
        assert_eq!(safe_name("a  b--c"), "a-b-c");
        assert_eq!(safe_name("-podstage-2-"), "podstage-2");
        assert_eq!(safe_name("ÄÖÜ host 2"), "ÄÖÜ-host-2");
        assert_eq!(safe_name("___"), "podstage");
        assert_eq!(safe_name(""), "podstage");
    }
}
