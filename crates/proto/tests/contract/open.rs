//! Full and minimal samples of the `api::open` objects (neutral test data).

use podstage_proto::api::*;

use super::common::Sample;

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
