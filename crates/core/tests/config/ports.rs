//! The port bases and names a config may hold: sandbox against sandbox,
//! the web port, and the head's two ports against what a session
//! publishes.

use podstage_core::config::{self, Config, SandboxConfig};
use podstage_proto::Code;
use podstage_testkit::covers;

use super::{SANDBOX_A, ctx, fields, refused, sid, write_config};

#[test]
fn test_duplicate_names_and_port_bases_refuse() {
    covers!("R-SBX-04");
    let b = |name: &str, base: u16| format!("[[sandbox]]\nname = \"{name}\"\nport_base = {base}\n");
    let file = |rest: &str| format!("schema = 1\n{SANDBOX_A}{rest}");
    refused(&file(&b("stream-a", 48289)), "sandbox[1].name");
    refused(&file(&b("stream-b", 47989)), "sandbox[1].port_base");
    // Blocks are compared port by port: 48000 is the audio port of 47989.
    refused(&file(&b("stream-b", 48000)), "sandbox[1].port_base");
    refused(&file(&b("stream-b", 47990)), "sandbox[1].port_base");
    refused(&file(&b("stream-b", 1000)), "sandbox[1].port_base");
    refused(&file("[web]\nport = 48010\n"), "web.port");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    write_config(&ctx, &file(&b("stream-b", 48289)));
    assert_eq!(config::load(&ctx).unwrap().sandboxes.len(), 2);
    let e = config::update(&ctx, |c| {
        c.sandboxes.push(SandboxConfig::new(sid("stream-c"), 48300));
        Ok(())
    })
    .unwrap_err();
    assert_eq!(
        (e.code, fields(&e)),
        (Code::Invalid, vec!["sandbox[2].port_base".to_owned()])
    );
}

#[test]
fn test_the_head_ports_are_checked_against_the_published_ones() {
    covers!("F-HST-25", "F-DOC-12");
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    // The seed sandbox and the head share 47989: the session publishes
    // neither 47984 nor 47989, the head serves them for it.
    let cfg = config::load(&ctx).unwrap();
    assert_eq!(cfg.host.port_base, cfg.sandboxes[0].port_base);
    cfg.head_ports().unwrap();
    // What a session publishes is what its start lists.
    let sc = &cfg.sandboxes[0];
    let published: Vec<i32> = podstage_core::session::files::ports(sc)
        .unwrap()
        .iter()
        .map(|p| i32::from(p.port) - i32::from(sc.port_base))
        .collect();
    assert_eq!(published, config::SESSION_PORTS);
    // A sandbox that publishes 47984 or 47989: RTSP over TCP, video or
    // audio over UDP.
    for base in [47963, 47968, 47975, 47978] {
        let cfg = Config {
            sandboxes: vec![SandboxConfig::new(sid("stream-a"), base)],
            ..Config::default()
        };
        let e = cfg.head_ports().unwrap_err();
        assert_eq!(e.code, Code::Invalid, "{base}");
        assert!(e.detail.contains("published by sandbox[0]"), "{e}");
        assert!(e.extra["fields"]["host.port_base"].is_string(), "{e:?}");
    }
    let mut cfg = Config::default();
    cfg.web.port = 47984;
    let e = cfg.head_ports().unwrap_err();
    assert!(e.detail.contains("is web.port"), "{e}");
}

/// The browser stream's port, base +111 over UDP, is in `session.json`,
/// published with the others and inside the block the firewall check
/// opens: a port published but not opened streams nothing, silently but
/// for the page's timeout.
#[test]
fn test_browser_port_is_published_and_firewall_checked() {
    covers!("F-BRS-04");
    let sc = SandboxConfig::new(sid("stream-a"), 48300);
    let ports = podstage_core::session::files::stream_ports(&sc).unwrap();
    assert_eq!(ports.browser, Some(48411));
    let published = podstage_core::session::files::ports(&sc).unwrap();
    assert!(
        published
            .iter()
            .any(|p| p.port == 48411 && p.proto.as_str() == "udp"),
        "{published:?}"
    );
    assert!(config::SESSION_PORTS.contains(&111));
    for p in &published {
        let offset = i32::from(p.port) - i32::from(sc.port_base);
        let block: &[i32] = match p.proto.as_str() {
            "udp" => &config::PORT_BLOCK_UDP,
            _ => &config::PORT_BLOCK_TCP,
        };
        assert!(
            block.contains(&offset),
            "{p:?} is outside the firewall's block"
        );
    }
}
