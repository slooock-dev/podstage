//! The start of a session that does not run: its checks, the answers they
//! take and the job.

use podstage_client::{Client, ClientError};
use podstage_core::i18n::left_to_the_host;
use podstage_proto::api::{LoginRequest, StartAnswer, StartRequest, StreamMode};
use podstage_proto::{Blocker, Code, Sid};

use super::login::{Finished, finish_login, login_session, stream_held};
use super::running::runs;
use super::ticket::{failed_job, refusal};
use super::{Outcome, Question, Reply, Request, Status, Ui};

/// Resolutions offered for a sandbox that asks; the asked mode (the
/// device's, or the one the stream settings chose) comes first.
const RESOLUTIONS: [&str; 4] = [
    "1920x1080@60",
    "1920x1080@120",
    "2560x1440@60",
    "3840x2160@60",
];

/// Start fields given so far.
#[derive(Debug, Default, Clone)]
pub(super) struct Answers {
    pub(super) resolution: Option<String>,
    pub(super) force: bool,
    pub(super) close_sandbox_steam: bool,
    pub(super) confirm_desktop_steam: bool,
    pub(super) always_close: bool,
    pub(super) leave_out: bool,
}

impl Answers {
    fn has(&self, a: StartAnswer) -> bool {
        match a {
            StartAnswer::CloseSandboxSteam => self.close_sandbox_steam,
            StartAnswer::Resolution => self.resolution.is_some(),
            StartAnswer::Force => self.force,
            StartAnswer::ConfirmDesktopSteam => self.confirm_desktop_steam,
            StartAnswer::AlwaysCloseDesktopSteam => self.always_close,
            StartAnswer::LeaveOutTakenOver => self.leave_out,
            StartAnswer::Other(_) => false,
        }
    }

    fn start(&self, req: &Request) -> StartRequest {
        StartRequest {
            sandbox: req.sandbox.clone(),
            resolution: self.resolution.clone(),
            surface: None,
            force: self.force,
            close_sandbox_steam: self.close_sandbox_steam,
            confirm_desktop_steam: self.confirm_desktop_steam,
            always_close_desktop_steam: self.always_close,
            leave_out_taken_over: self.leave_out,
            game: req.game.clone(),
        }
    }

    pub(super) fn login(&self, sandbox: &Sid) -> LoginRequest {
        LoginRequest {
            sandbox: sandbox.clone(),
            resolution: self.resolution.clone(),
            close_sandbox_steam: self.close_sandbox_steam,
            confirm_desktop_steam: self.confirm_desktop_steam,
            always_close_desktop_steam: self.always_close,
        }
    }
}

/// The asked mode first, then the common ones.
fn resolutions(mode: &StreamMode, offered: Option<&[String]>) -> Vec<String> {
    if let Some(offered) = offered.filter(|c| !c.is_empty()) {
        return offered.to_vec();
    }
    let own = format!("{}x{}@{}", mode.width, mode.height, mode.fps);
    let mut all = vec![own.clone()];
    all.extend(
        RESOLUTIONS
            .iter()
            .filter(|r| **r != own)
            .map(|r| (*r).to_owned()),
    );
    all
}

/// How a blocker reads that ends the connect.
pub(super) fn blocked(b: &Blocker) -> Status {
    if left_to_the_host(b) {
        Status::CloseAtHost
    } else {
        Status::Blocked(b.code)
    }
}

/// Asks for every answer `blockers` take. `Err` is how the connect ends
/// instead: a blocker without an answer, one answered already (asking again
/// would loop), or the user's no.
pub(super) fn answer(
    ui: &mut dyn Ui,
    mode: &StreamMode,
    blockers: &[Blocker],
    answers: &mut Answers,
) -> Result<(), Outcome> {
    // One answer given of a blocker that still holds: asking again would loop.
    let stuck = |b: &&Blocker| b.answers.is_empty() || b.answers.iter().any(|a| answers.has(*a));
    if let Some(b) = blockers.iter().find(stuck) {
        ui.status(blocked(b));
        return Err(Outcome::Blocked);
    }
    for b in blockers {
        if b.answers.contains(&StartAnswer::Resolution) {
            if answers.resolution.is_none() {
                let choices = resolutions(mode, b.choices.as_deref());
                let picked = ui.pick_resolution(choices).ok_or(Outcome::Cancelled)?;
                answers.resolution = Some(picked);
            }
            continue;
        }
        let question = Question {
            code: b.code,
            yes: b.answers.iter().any(|a| {
                matches!(
                    a,
                    StartAnswer::CloseSandboxSteam
                        | StartAnswer::Force
                        | StartAnswer::ConfirmDesktopSteam
                )
            }),
            always: b.answers.contains(&StartAnswer::AlwaysCloseDesktopSteam),
            leave_out: b.answers.contains(&StartAnswer::LeaveOutTakenOver),
        };
        let reply = ui.ask(question);
        if ui.cancelled() {
            return Err(Outcome::Cancelled);
        }
        match reply {
            Reply::No => return Err(Outcome::Cancelled),
            Reply::LeaveOut => answers.leave_out = true,
            Reply::Yes | Reply::Always => {
                for a in &b.answers {
                    match a {
                        StartAnswer::CloseSandboxSteam => answers.close_sandbox_steam = true,
                        StartAnswer::Force => answers.force = true,
                        StartAnswer::ConfirmDesktopSteam => answers.confirm_desktop_steam = true,
                        _ => {}
                    }
                }
                answers.always_close |= reply == Reply::Always;
            }
        }
    }
    Ok(())
}

/// Starts the session (or the login session) of `req.sandbox` and waits for
/// the job. `Ok(None)`: it runs; else how the connect ends.
fn start(client: &Client, req: &Request, ui: &mut dyn Ui) -> Result<Option<Outcome>, ClientError> {
    let mut answers = Answers::default();
    // A login has no check route: its gates arrive as the submit's refusal.
    let mut blockers = if req.login {
        Vec::new()
    } else {
        client.play_check(&answers.start(req))?.blockers
    };
    loop {
        if let Err(end) = answer(ui, &req.mode, &blockers, &mut answers) {
            return Ok(Some(end));
        }
        if ui.cancelled() {
            return Ok(Some(Outcome::Cancelled));
        }
        let submit = if req.login {
            client.play_login(&answers.login(&req.sandbox))
        } else {
            client.play_start(&answers.start(req))
        };
        match submit {
            Ok(job) => {
                ui.status(if req.login {
                    Status::LoggingIn
                } else {
                    Status::Starting
                });
                return match client.wait_job(&job.job, &mut |_| {}) {
                    Ok(_) => Ok(None),
                    Err(e) => failed_job(ui, e).map(Some),
                };
            }
            Err(e) => match refusal(&e) {
                Some(refused) if refused.code == Code::Blocked && refused.blockers.is_some() => {
                    blockers = refused.blockers.clone().unwrap_or_default();
                }
                Some(refused) if refused.code == Code::Busy => {
                    ui.status(Status::Blocked(Code::Busy));
                    return Ok(Some(Outcome::Blocked));
                }
                _ => return failed_job(ui, e).map(Some),
            },
        }
    }
}

/// Starts the session when it does not run. A login session whose
/// sign-in landed is continued without a stream of it first;
/// a held stream is left alone: the ticket resumes it or names the
/// holder. The user asked for this continue: a device the host names as
/// the holder is shown. `Ok(true)`: the session was started here with the
/// game of `req`; `Err`: how the connect ends instead.
pub(super) fn begin(
    client: &Client,
    req: &Request,
    ui: &mut dyn Ui,
) -> Result<Result<bool, Outcome>, ClientError> {
    let state = client.play_state()?;
    if !runs(&state, &req.sandbox) {
        let carries = req.game.is_some() && !req.login;
        return Ok(start(client, req, ui)?.map_or(Ok(carries), Err));
    }
    if !login_session(&state, &req.sandbox) || stream_held(&state, &req.sandbox) {
        return Ok(Ok(false));
    }
    Ok(match finish_login(client, req, ui)? {
        Finished::End(end) => Err(end),
        Finished::Held(holder) => {
            ui.status(held_status(holder));
            Err(Outcome::Blocked)
        }
        Finished::Replaced | Finished::NotNeeded | Finished::NotSignedIn => Ok(false),
    })
}

/// The line of a stream another device holds; the host's name for it,
/// empty when it does not know one.
fn held_status(holder: String) -> Status {
    if holder.is_empty() {
        Status::Blocked(Code::Busy)
    } else {
        Status::InUse(holder)
    }
}
