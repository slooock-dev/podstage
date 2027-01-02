//! The stream library's session side, relayed: Moonlight's launch, resume
//! and cancel become `head.launch`, `head.resume` and `head.cancel` to the
//! subscribed service, whose answer (an RTSP port or a refusal) goes back
//! to Moonlight. The rights are checked here first: a forbidden app never
//! reaches the service.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use moonshine::webserver::{
    BoxFuture, ClientApplication, LaunchRequest, ResumeRequest, SessionBackend,
};
use podstage_proto::host::{
    Audio, HeadCall, HeadCancel, HeadLaunch, HeadResume, Keys, Mode, Peer, PrepareAnswer,
};
use podstage_proto::stream::AudioLayout;

use super::apps;
use super::link::{CallError, Hub};

/// How long Moonlight's request waits for the service. moonlight-qt gives
/// up at 120 s; the service answers within `LAUNCH_ANSWER_S` (110 s).
pub const CALL_WAIT: Duration = Duration::from_secs(120);

/// The longest a `/cancel` answer waits for the app list to name no
/// stream of the device ([`Relay::cleared`]).
pub const CANCEL_CLEAR_WAIT: Duration = Duration::from_secs(5);

/// What Moonlight shows when no service is subscribed.
pub const NOT_RUNNING: &str = "podstage is not running on the host.";

/// The length of GameStream's input key (`rikey`) in bytes.
const KEY_BYTES: usize = 16;

pub struct Relay {
    hub: Arc<Hub>,
}

impl Relay {
    pub fn new(hub: Arc<Hub>) -> Relay {
        Relay { hub }
    }

    /// The app `device` streams now, if it may still open it.
    fn streamed_by(&self, device: &str) -> Option<i32> {
        self.hub
            .apps
            .streamed_by(device)
            .filter(|app_id| self.hub.register.allows(device, *app_id))
    }

    /// Waits until the app list names no stream of `device`, at most
    /// [`CANCEL_CLEAR_WAIT`]. moonlight-qt reads `serverinfo` right after
    /// its `/cancel` answer; a `currentgame` that still names the app reads
    /// to it as an app another PC started, and it says so although the quit
    /// worked. The service pushes the list a moment after its answer. Past
    /// the bound the answer goes out as it is.
    async fn cleared(&self, device: &str) {
        let deadline = tokio::time::Instant::now() + CANCEL_CLEAR_WAIT;
        loop {
            let changed = self.hub.apps.changed().notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.streamed_by(device).is_none() {
                return;
            }
            if tokio::time::timeout_at(deadline, changed).await.is_err() {
                tracing::info!(
                    "the app list still names a stream of the device {} s after its cancel",
                    CANCEL_CLEAR_WAIT.as_secs()
                );
                return;
            }
        }
    }

    /// Relays a launch or resume and reads the RTSP port from the answer.
    async fn prepare(
        &self,
        make: impl FnOnce(u64) -> HeadCall,
    ) -> Result<Option<u16>, (u16, String)> {
        let body = self.hub.call(make, CALL_WAIT).await.map_err(refusal)?;
        let answer: PrepareAnswer = serde_json::from_value(body).map_err(|e| {
            tracing::warn!("head.sock: a prepare answer that does not read: {e}");
            (
                500,
                "podstage answered with a line the head cannot read.".to_owned(),
            )
        })?;
        Ok(Some(answer.rtsp_port))
    }
}

/// A call that got no answer, as Moonlight's status and message. A status
/// outside 400..=599 becomes 500: Moonlight reads 200 as success.
fn refusal(error: CallError) -> (u16, String) {
    match error {
        CallError::NotSubscribed => (503, NOT_RUNNING.to_owned()),
        CallError::Timeout => (
            500,
            format!("podstage did not answer within {} s.", CALL_WAIT.as_secs()),
        ),
        CallError::Failed(failure) => {
            let status = if (400..=599).contains(&failure.status) {
                failure.status
            } else {
                500
            };
            (status, failure.text)
        }
    }
}

/// The device a request came from; the stream library asks only for
/// paired clients, which always carry a certificate.
fn device(client: Option<String>) -> Result<String, (u16, String)> {
    client.ok_or_else(|| (401, "No client certificate provided.".to_owned()))
}

/// The client of a launch or resume ([`client`]); refused without the
/// address of its connection: the prepare names where its RTSP handshake
/// may come from, and without it there is nothing to name.
fn peer(address: Option<IpAddr>) -> Result<Peer, (u16, String)> {
    address.map(client).ok_or_else(|| {
        (
            400,
            "The address of the client's connection is not known.".to_owned(),
        )
    })
}

/// The client of a launch or resume whose HTTPS connection came from
/// `address`, judged against the host's interface addresses read now
/// (DHCP changes them while the head runs): loopback is
/// [`Peer::Loopback`], a host address [`Peer::Host`]. Only the socket's
/// peer reaches here, never a header or a value the client sends, so a
/// host in the LAN cannot pass as either. A list that cannot be read
/// leaves loopback as the only local address: a client on the host that
/// came through the LAN address then gets its RTSP refused, with this log
/// line.
fn client(address: IpAddr) -> Peer {
    let host = podstage_core::sys::interface_addresses().unwrap_or_else(|e| {
        tracing::warn!("the host's interface addresses do not read: {e}");
        Vec::new()
    });
    Peer::of(address, &host)
}

fn keys(key: &[u8], key_id: i64) -> Result<Keys, (u16, String)> {
    if key.len() != KEY_BYTES {
        return Err((400, format!("The input key is not {KEY_BYTES} bytes.")));
    }
    Ok(Keys {
        key: hex::encode(key),
        key_id,
    })
}

impl SessionBackend for Relay {
    fn current_application<'a>(
        &'a self,
        client: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<i32>, ()>> {
        Box::pin(async move { Ok(client.and_then(|device| self.streamed_by(device))) })
    }

    fn launch(&self, request: LaunchRequest) -> BoxFuture<'_, Result<Option<u16>, (u16, String)>> {
        Box::pin(async move {
            let device = device(request.client)?;
            let peer = peer(request.peer)?;
            let app_id = request.application_id;
            if !self.hub.register.allows(&device, app_id) {
                return Err((403, "This device may not open this app.".to_owned()));
            }
            let keys = keys(
                &request.keys.remote_input_key,
                request.keys.remote_input_key_id,
            )?;
            let channels = request.audio_channels as u8;
            self.prepare(|id| {
                HeadCall::Launch(HeadLaunch {
                    id,
                    device,
                    app_id,
                    mode: Mode {
                        width: request.width,
                        height: request.height,
                        fps: request.refresh_rate,
                        fps_millihz: Some(request.refresh_rate_millihz)
                            .filter(|&m| m != request.refresh_rate.saturating_mul(1000)),
                    },
                    keys,
                    audio: Audio {
                        channels,
                        mask: request.audio_channel_mask,
                    },
                    hdr: request.hdr,
                    bitrate_kbps: None,
                    peer,
                })
            })
            .await
        })
    }

    fn resume(&self, request: ResumeRequest) -> BoxFuture<'_, Result<Option<u16>, (u16, String)>> {
        Box::pin(async move {
            let device = device(request.client)?;
            let peer = peer(request.peer)?;
            let Some(app_id) = self.streamed_by(&device) else {
                return Err((
                    409,
                    "Nothing of this device is streaming. Open the app again.".to_owned(),
                ));
            };
            let keys = keys(
                &request.keys.remote_input_key,
                request.keys.remote_input_key_id,
            )?;
            let channels = request.audio_channels.map_or(2, |c| c as u8);
            self.prepare(|id| {
                HeadCall::Resume(HeadResume {
                    id,
                    device,
                    app_id,
                    keys,
                    audio: Audio {
                        channels,
                        // A resume carries the count only.
                        mask: AudioLayout::of_channels(channels).mask(),
                    },
                    // Moonlight leaves it out for SDR.
                    hdr: request.hdr.unwrap_or(false),
                    peer,
                })
            })
            .await
        })
    }

    fn cancel<'a>(&'a self, client: Option<&'a str>) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let device = client
                .ok_or_else(|| "No client certificate provided.".to_owned())?
                .to_owned();
            let call = |id| {
                HeadCall::Cancel(HeadCancel {
                    id,
                    device: device.clone(),
                })
            };
            self.hub
                .call(call, CALL_WAIT)
                .await
                .map_err(|e| refusal(e).1)?;
            self.cleared(&device).await;
            Ok(())
        })
    }

    fn applications<'a>(
        &'a self,
        client: Option<&'a str>,
    ) -> BoxFuture<'a, Option<Vec<ClientApplication>>> {
        Box::pin(async move {
            let Some(device) = client else {
                return Some(Vec::new());
            };
            let permitted = self
                .hub
                .apps
                .all()
                .into_iter()
                .filter(|app| self.hub.register.allows(device, app.app_id))
                .map(|app| ClientApplication {
                    id: app.app_id,
                    title: app.title,
                })
                .collect();
            Some(permitted)
        })
    }

    fn application_asset(&self, application_id: i32) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            let title = self.hub.apps.title(application_id)?;
            // Drawing and encoding take a while; the runtime's threads serve
            // other requests meanwhile.
            tokio::task::spawn_blocking(move || apps::tile(application_id, &title))
                .await
                .ok()
                .flatten()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use podstage_proto::host::{Failure, HostCode};

    #[test]
    fn a_refusal_never_reads_as_success() {
        podstage_testkit::covers!("F-HST-05");
        let mut failure = Failure::new(HostCode::LaunchFailed, "Start it first.");
        failure.status = 200;
        assert_eq!(
            refusal(CallError::Failed(failure)),
            (500, "Start it first.".to_owned())
        );
        assert_eq!(refusal(CallError::NotSubscribed).0, 503);
        assert_eq!(AudioLayout::of_channels(6).mask(), 0x3F);
        assert!(keys(&[0; 8], 1).is_err());
    }
}
