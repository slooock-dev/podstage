//! What the auth route tests and the client package route tests share.

use podstage_proto::contract::{Contract, check_sample};
use podstage_testkit::logs;
use serde_json::{Value, json};

use crate::common::{Answer, Request, local, send};

pub fn assert_never_logged(secrets: &[&str]) {
    let lines = logs::lines();
    for secret in secrets {
        assert!(!secret.is_empty());
        for line in lines.iter() {
            assert!(!line.contains(secret), "a secret in the log: {line}");
        }
    }
}

fn contract() -> Contract {
    Contract::load(include_str!("../../../../contracts/client-v2.json")).unwrap()
}

/// The answer is 200 and fits the contract object `name`.
pub fn sample(answer: &Answer, name: &str) -> Value {
    assert_eq!(
        answer.status,
        200,
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    let value = answer.json();
    check_sample(&contract(), name, &value).unwrap();
    value
}

pub fn post(target: &str, body: Value) -> Request {
    Request::post(target, &body.to_string())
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
