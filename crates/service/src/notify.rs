//! Desktop notices through `org.freedesktop.Notifications`.
//!
//! The connection is a parameter: the tray passes its session bus, a test
//! one end of a peer-to-peer pair. A host without a notification daemon
//! answers with an error; the caller logs it and goes on: a missing notice
//! is never a failure of the service.

use std::collections::HashMap;

use futures_core::Stream;
use zbus::{Connection, MatchRule, MessageStream, Variant};

use crate::tray::notices::Notice;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// How long a notice stays, in milliseconds.
pub const EXPIRE_MS: i32 = 8000;

/// Markup characters escaped: some servers render a body or a tooltip as
/// markup, and a name a remote device chose must not become tags.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// The key of the action a click on the notice itself sends.
const DEFAULT_ACTION: &str = "default";

/// Shows `notice`; the server's id of it. A notice with a page offers the
/// default action, so a click on it reaches [`Clicks`]; one without offers
/// none, and a click only closes it.
pub async fn send(conn: &Connection, notice: &Notice) -> zbus::Result<u32> {
    let hints: HashMap<&str, Variant<'_>> = HashMap::new();
    let actions: Vec<&str> = match notice.page {
        Some(_) => vec![DEFAULT_ACTION, "podstage"],
        None => Vec::new(),
    };
    let reply = conn
        .call_method(
            conn.is_bus().then_some(NAME),
            PATH,
            Some(NAME),
            "Notify",
            &(
                "podstage",
                0u32,
                "",
                escape(&notice.summary),
                escape(&notice.body),
                actions,
                hints,
                EXPIRE_MS,
            ),
        )
        .await?;
    reply.body().deserialize::<u32>()
}

/// Clicks on notices: `ActionInvoked` with the default action. Any peer on
/// the session bus can send the signal; the caller acts only on the ids of
/// its own notices, and the worst a forged one does is open a page of the
/// web UI.
pub struct Clicks {
    stream: MessageStream,
}

impl Clicks {
    /// The id of the next notice clicked; None once the connection ends.
    pub async fn next(&mut self) -> Option<u32> {
        loop {
            let message =
                std::future::poll_fn(|cx| std::pin::Pin::new(&mut self.stream).poll_next(cx))
                    .await?;
            let Ok(message) = message else { continue };
            let Ok((id, key)) = message.body().deserialize::<(u32, String)>() else {
                continue;
            };
            if key == DEFAULT_ACTION {
                return Some(id);
            }
        }
    }
}

/// Starts listening for clicks on `conn`.
pub async fn clicks(conn: &Connection) -> zbus::Result<Clicks> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(NAME)
        .member("ActionInvoked")
        .path(PATH)
        .build()?;
    let stream = MessageStream::for_match_rule(rule, conn, None).await?;
    Ok(Clicks { stream })
}
