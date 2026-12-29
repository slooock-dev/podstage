//! The signals the record follows, who may send each, and the streams
//! that deliver them.

use futures_core::Stream;
use zbus::message::Type as MessageType;
use zbus::{Connection, MatchRule, MessageStream};

use super::{DBUS, GROUP, NAME, SERVER};

/// What a signal of the streams means to the record.
pub(super) enum Signal {
    /// `NameOwnerChanged` of avahi's bus name: the old and the new owner,
    /// empty for none.
    AvahiOwner {
        old: String,
        new: String,
    },
    Group(String, i32),
    Server(i32),
}

/// `avahi` is the unique name of the peer that made the live group. A
/// signal counts only from who may say it: the bus daemon for an owner
/// change, avahi for a state.
pub(super) fn classify(msg: &zbus::Message, avahi: Option<&str>) -> Option<Signal> {
    let header = msg.header();
    if header.message_type() != MessageType::Signal {
        return None;
    }
    let from = header.sender().map(|s| s.as_str());
    let (iface, member) = (header.interface()?.as_str(), header.member()?.as_str());
    match (iface, member) {
        (DBUS, "NameOwnerChanged") if from == Some(DBUS) => {
            let (name, old, new): (String, String, String) = msg.body().deserialize().ok()?;
            (name == NAME).then_some(Signal::AvahiOwner { old, new })
        }
        (GROUP, "StateChanged") if from.is_some() && from == avahi => {
            let (state, _error): (i32, String) = msg.body().deserialize().ok()?;
            Some(Signal::Group(header.path()?.as_str().to_owned(), state))
        }
        (SERVER, "StateChanged") if from.is_some() && from == avahi => {
            let (state, _error): (i32, String) = msg.body().deserialize().ok()?;
            Some(Signal::Server(state))
        }
        _ => None,
    }
}

/// A well-known `sender` of avahi is matched by the bus; a peer-to-peer
/// connection does not match it locally, so the tests' fake avahi passes
/// the rules.
pub(super) fn signal_rule(
    sender: Option<&'static str>,
    iface: &'static str,
    member: &'static str,
    arg0: Option<&str>,
) -> zbus::Result<MatchRule<'static>> {
    let mut rule = MatchRule::builder().msg_type(MessageType::Signal);
    if let Some(sender) = sender {
        rule = rule.sender(sender);
    }
    let rule = rule.interface(iface).member(member);
    match arg0 {
        Some(arg) => rule.arg(0, arg.to_owned()).build(),
        None => rule.build(),
    }
}

/// The rule of avahi's `NameOwnerChanged`. On a bus it names the daemon
/// as the sender, which the daemon matches. The daemon's name is matched
/// locally too, and a peer-to-peer connection has no daemon, so off a bus
/// the rule has no sender: `classify` is then the only check, and a test
/// sees it work.
pub(super) fn owner_rule(on_bus: bool) -> zbus::Result<MatchRule<'static>> {
    let daemon = on_bus.then_some(DBUS);
    signal_rule(daemon, DBUS, "NameOwnerChanged", Some(NAME))
}

/// The next message of the stream; never, for a stream that could not be
/// made.
pub(super) async fn next(
    stream: &mut Option<MessageStream>,
) -> Option<zbus::Result<zbus::Message>> {
    match stream {
        Some(stream) => {
            std::future::poll_fn(|cx| std::pin::Pin::new(&mut *stream).poll_next(cx)).await
        }
        None => std::future::pending().await,
    }
}

/// One stream per signal: replies to the publisher's own calls never queue
/// behind them (a connection stops reading at 64 queued messages), and a
/// bus delivers only these. None for a stream that could not be made; the
/// first failure lands in `failed`.
pub(super) async fn watch(
    conn: &Connection,
    rule: zbus::Result<MatchRule<'static>>,
    failed: &mut Option<String>,
) -> Option<MessageStream> {
    let made = match rule {
        Ok(rule) => MessageStream::for_match_rule(rule, conn, None).await,
        Err(e) => Err(e),
    };
    match made {
        Ok(stream) => Some(stream),
        Err(e) => {
            failed.get_or_insert_with(|| e.to_string());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_the_owner_rule_on_a_bus_names_the_daemon() {
        podstage_testkit::covers!("F-SVC-04");
        let on_bus = owner_rule(true).expect("the rule builds");
        assert_eq!(
            on_bus.to_string(),
            "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
             member='NameOwnerChanged',arg0='org.freedesktop.Avahi'"
        );
        let off_bus = owner_rule(false).expect("the rule builds");
        assert!(!off_bus.to_string().contains("sender="), "{off_bus}");
    }
}
