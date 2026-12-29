//! Getting a service to talk to: the socket answers (and a service that
//! serves an older build is restarted once), else the user unit is
//! started, else `podstage serve` is spawned detached.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use podstage_core::paths::Paths;
use podstage_core::run::{Cmd, Outcome, Runner};

use crate::{Client, ClientError, Transport};

/// How long the service gets to bind its socket after a start.
const WAIT: Duration = Duration::from_secs(5);
/// A probe of the socket: a service that does not answer this fast is down.
const PROBE: Duration = Duration::from_secs(1);
const STEP: Duration = Duration::from_millis(50);

/// [`ensure_service_within`] with the five seconds a start gets.
pub fn ensure_service(
    paths: &Paths,
    run: &dyn Runner,
    binary: &Path,
    restart_if_stale: &dyn Fn() -> bool,
) -> Result<(), ClientError> {
    ensure_service_within(paths, run, binary, restart_if_stale, WAIT)
}

/// Makes the API socket of `paths` answer.
///
/// A socket that answers at once is a service that may serve an older
/// build than `binary`: `restart_if_stale` is asked once. Every caller
/// passes the core's `served::restarted_for_client` for `binary`, run in
/// its own process (the service never restarts itself; this crate names
/// the core for paths and the runner only). It answers true when it
/// restarted the unit or tried to: the socket then gets `wait` to answer
/// again, without a second restart.
///
/// Else the unit of `paths` is started (`systemctl --user start`):
/// - exit 0: the unit is starting; the socket gets `wait` to answer.
/// - a non-zero exit or no `systemctl`: `binary serve` is spawned detached,
///   and the socket gets `wait`.
/// - no answer from `systemctl` (the job is queued or activating, or the
///   program could not be started for another reason than its absence): a
///   second service beside a unit that may still come up would race for the
///   socket, so nothing is spawned and the socket gets `wait`.
///
/// A socket that does not answer in time is `Down`. Every process goes
/// through `run`.
pub fn ensure_service_within(
    paths: &Paths,
    run: &dyn Runner,
    binary: &Path,
    restart_if_stale: &dyn Fn() -> bool,
    wait: Duration,
) -> Result<(), ClientError> {
    let client = Client::new(Transport::unix(paths.api_socket())).with_timeout(PROBE);
    if answers(&client) {
        if restart_if_stale() {
            return answer_within(&client, wait, || {
                format!(
                    "the service did not answer within {} ms of its restart",
                    wait.as_millis()
                )
            });
        }
        return Ok(());
    }
    let unit = Cmd::new("systemctl")
        .args(["--user", "start"])
        .arg(paths.unit_name())
        .timeout(Duration::from_secs(10));
    let mut unit_unanswered = false;
    match run.run(&unit) {
        Outcome::Ran { status: 0, .. } => {}
        Outcome::NoAnswer => unit_unanswered = true,
        Outcome::Ran { .. } | Outcome::NotFound => {
            let serve = Cmd::new(binary).arg("serve");
            run.spawn_detached(&serve)
                .map_err(|e| ClientError::Down(format!("cannot start the service: {e}")))?;
        }
    }
    answer_within(&client, wait, || {
        if unit_unanswered {
            format!(
                "systemctl gave no answer to starting {} (it could not be run or \
                 timed out) and the socket did not answer within {} ms",
                paths.unit_name(),
                wait.as_millis()
            )
        } else {
            format!("the service did not answer within {} ms", wait.as_millis())
        }
    })
}

/// Polls the socket until it answers; `Down` with `why` once `wait` has
/// passed. A wait too long to count from now waits without end.
fn answer_within(
    client: &Client,
    wait: Duration,
    why: impl FnOnce() -> String,
) -> Result<(), ClientError> {
    let deadline = Instant::now().checked_add(wait);
    loop {
        if answers(client) {
            return Ok(());
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(ClientError::Down(why()));
        }
        thread::sleep(STEP);
    }
}

/// Whether anything speaks HTTP on the socket: a refusal is an answer.
fn answers(client: &Client) -> bool {
    !matches!(
        client.open_hello(),
        Err(ClientError::Down(_) | ClientError::Protocol(_))
    )
}
