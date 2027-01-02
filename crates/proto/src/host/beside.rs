//! A device that streams beside the one that plays: what the service says of
//! it to the streamer, what the stream state says of it, and what the
//! streamer and the podstage client say to each other about it on the
//! stream's control stream ([`ToClient`], [`ToHost`]).
//!
//! The control messages are JSON bodies under the key of the client they go
//! to or come from. The streamer sends them to a client that said
//! [`PrepareRequest::lets_in`](super::PrepareRequest::lets_in) and to a device
//! beside it, so Moonlight and an older client never see one. A body the
//! reader does not know is passed over: [`read`] answers none.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{Open, wire_enum};

wire_enum! {
    /// What a device that streams beside the one that plays may send.
    Sends {
        Watch = "watch",
        Pads = "pads",
    }
}

impl Sends {
    /// Whether a yes to this one covers `other`.
    pub fn covers(self, other: Sends) -> bool {
        self == other || self == Sends::Pads
    }
}

wire_enum! {
    /// Why the stream of a device beside the one that plays ends. `player`:
    /// the player ended it. `left`: the player's own stream is over.
    /// `taken`: another device plays now. `right`: the device may no longer
    /// open the sandbox. `ended`: the session ends.
    Over {
        Player = "player",
        Left = "left",
        Taken = "taken",
        Right = "right",
        Ended = "ended",
    }
}

/// A device that wants to stream beside the one that plays: its name as the
/// player reads it in the question, and what it may send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Beside {
    pub name: String,
    pub sends: Sends,
}

/// The device beside the one that plays, in the stream state: its identity
/// as `prepare` named it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guest {
    pub device: String,
    pub sends: Open<Sends>,
}

/// The control message of a [`ToClient`] and of a [`ToHost`].
pub const TO_CLIENT: u16 = 0x5570;
pub const TO_HOST: u16 = 0x5571;

/// How long the player has to answer a question, in seconds.
pub const ASK_S: u64 = 45;

/// What the streamer tells a podstage client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToClient {
    /// To the one that plays: may this device stream beside it?
    Ask { id: u64, name: String, sends: Sends },
    /// To the one that plays: who streams beside it, nobody any more with
    /// none.
    Beside(Option<Beside>),
    /// To a device beside it, before its stream ends.
    Over(Over),
}

/// What the client that plays tells the streamer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToHost {
    Answer {
        id: u64,
        allow: bool,
    },
    /// Ends the stream beside it.
    End,
}

/// The body of `message`.
pub fn body(message: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(message).unwrap_or_default()
}

/// The message of `body`; none for one this build does not know.
pub fn read<T: DeserializeOwned>(body: &[u8]) -> Option<T> {
    serde_json::from_slice(body).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both sides are updated apart: a changed word leaves the player without
    /// the question, silently.
    #[test]
    fn test_the_control_messages_keep_their_words() {
        let name = || "Phone".to_owned();
        let to_client = [
            (
                ToClient::Ask {
                    id: 7,
                    name: name(),
                    sends: Sends::Pads,
                },
                r#"{"ask":{"id":7,"name":"Phone","sends":"pads"}}"#,
            ),
            (
                ToClient::Beside(Some(Beside {
                    name: name(),
                    sends: Sends::Watch,
                })),
                r#"{"beside":{"name":"Phone","sends":"watch"}}"#,
            ),
            (ToClient::Beside(None), r#"{"beside":null}"#),
            (ToClient::Over(Over::Left), r#"{"over":"left"}"#),
        ];
        for (message, text) in to_client {
            assert_eq!(body(&message), text.as_bytes());
            assert_eq!(read(text.as_bytes()), Some(message));
        }
        let answer = ToHost::Answer { id: 7, allow: true };
        for (message, text) in [
            (answer, r#"{"answer":{"id":7,"allow":true}}"#),
            (ToHost::End, r#""end""#),
        ] {
            assert_eq!(body(&message), text.as_bytes());
            assert_eq!(read(text.as_bytes()), Some(message));
        }
        for unknown in [r#"{"over":"later"}"#, r#"{"new":1}"#, "{}", ""] {
            assert_eq!(read::<ToClient>(unknown.as_bytes()), None, "{unknown}");
        }
    }

    #[test]
    fn test_a_yes_to_pads_covers_watching_and_not_the_other_way() {
        assert!(Sends::Pads.covers(Sends::Watch) && Sends::Pads.covers(Sends::Pads));
        assert!(Sends::Watch.covers(Sends::Watch) && !Sends::Watch.covers(Sends::Pads));
    }
}
