//! Full and minimal samples of the `api::open` objects (neutral test data).

use podstage_proto::api::*;
use podstage_testkit::covers;

use super::common::Sample;
use super::contract;

pub fn f_hello() -> Hello {
    Hello {
        product: "podstage".into(),
        version: "0.10.5".into(),
        api: 2,
        auth: "invite".into(),
        host: "podstage".into(),
        client: Some(f_client_package()),
        lang: Some("de".into()),
        access_requests: true,
        stream_page: Some("https://192.0.2.7:47800/".into()),
        api_tls: true,
    }
}

pub fn m_hello() -> Hello {
    Hello {
        product: "podstage".into(),
        version: "0.10.5".into(),
        api: 2,
        auth: "invite".into(),
        host: "podstage".into(),
        client: None,
        lang: None,
        access_requests: true,
        stream_page: None,
        api_tls: false,
    }
}

pub fn f_client_package() -> ClientPackage {
    ClientPackage {
        version: "0.11.0".into(),
        sha256: "00ff".into(),
        size: 2048,
    }
}

pub fn m_client_package() -> ClientPackage {
    ClientPackage {
        version: "0.11.0".into(),
        sha256: "00ff".into(),
        size: 2048,
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(Hello, f_hello(), m_hello()));
    out.push(sample!(
        ClientPackage,
        f_client_package(),
        m_client_package()
    ));
}

/// The fields an older client reads before it updates, without a token, keep
/// their names and types: a change locks such a client out with no message.
#[test]
fn test_the_bootstrap_objects_keep_their_fields() {
    covers!("T-API-01");
    let c = contract();
    let hello = &c.objects["Hello"];
    for (field, ty) in [
        ("product", "string"),
        ("version", "string"),
        ("api", "integer"),
        ("auth", "string"),
        ("host", "string"),
        ("client", "ClientPackage"),
        ("lang", "string"),
        ("access_requests", "boolean"),
    ] {
        assert_eq!(
            hello.fields.get(field).map(String::as_str),
            Some(ty),
            "hello.{field}"
        );
        assert!(
            hello.required.iter().any(|f| f == field),
            "hello.{field} required"
        );
    }
    assert_eq!(hello.nullable, ["client", "lang"]);
    let package = &c.objects["ClientPackage"];
    for (field, ty) in [
        ("version", "string"),
        ("sha256", "string"),
        ("size", "integer"),
    ] {
        assert_eq!(
            package.fields.get(field).map(String::as_str),
            Some(ty),
            "client.{field}"
        );
    }
}
