//! What the auth route tests and the client package route tests share.

use podstage_testkit::logs;
use serde_json::json;

use crate::common::{Answer, local, send};
#[allow(unused_imports)]
pub use crate::common::{post, sample};

pub fn assert_never_logged(secrets: &[&str]) {
    let lines = logs::lines();
    for secret in secrets {
        assert!(!secret.is_empty());
        for line in lines.iter() {
            assert!(!line.contains(secret), "a secret in the log: {line}");
        }
    }
}

pub fn invite_code(svc: &podstage_service::Running) -> String {
    let answer = local(svc, &post("/api/v1/auth/invite", json!({})));
    sample(&answer, "Invite")["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

pub fn pair(svc: &podstage_service::Running, code: &str, device: &str) -> Answer {
    send(
        svc,
        &post("/api/v1/auth/pair", json!({"code": code, "device": device})),
    )
}
