//! Full and minimal samples of the `api::setup` objects (neutral test data).

use std::collections::BTreeMap;

use podstage_proto::Sid;
use podstage_proto::api::*;
use podstage_testkit::covers;

use super::common::Sample;

pub fn f_doctor_report() -> DoctorReport {
    DoctorReport {
        checks: vec![f_doctor_check()],
        finished: 1797490060,
    }
}

pub fn m_doctor_report() -> DoctorReport {
    DoctorReport {
        checks: vec![],
        finished: 1797490060,
    }
}

pub fn f_doctor_check() -> DoctorCheck {
    DoctorCheck {
        id: "udev".into(),
        group: CheckGroup::Host,
        name: "udev rules".into(),
        status: CheckStatus::Ok,
        detail: "installed".into(),
        fix: Some("udev_rules".into()),
        fix_root: true,
        fix_all: true,
        fix_by_hand: false,
    }
}

pub fn m_doctor_check() -> DoctorCheck {
    DoctorCheck {
        id: "udev".into(),
        group: CheckGroup::Host,
        name: "udev rules".into(),
        status: CheckStatus::Ok,
        detail: "installed".into(),
        fix: None,
        fix_root: true,
        fix_all: true,
        fix_by_hand: false,
    }
}

pub fn f_setup_plan() -> SetupPlan {
    SetupPlan {
        checks: vec![f_doctor_check()],
        staged: BTreeMap::from([("70-podstage-owner.rules".into(), "staged".into())]),
        commands: vec!["systemctl --user daemon-reload".into()],
        root_shell: Some("sh /srv/setup/fix.sh".into()),
        finished: 1797490060,
    }
}

pub fn m_setup_plan() -> SetupPlan {
    SetupPlan {
        checks: vec![],
        staged: BTreeMap::new(),
        commands: vec![],
        root_shell: None,
        finished: 1797490060,
    }
}

pub fn f_fix_query() -> FixQuery {
    FixQuery {
        check: "udev".into(),
    }
}

pub fn m_fix_query() -> FixQuery {
    FixQuery {
        check: "udev".into(),
    }
}

pub fn f_fix_plan() -> FixPlan {
    FixPlan {
        check: "udev".into(),
        commands: vec!["systemctl --user daemon-reload".into()],
        root: true,
        root_shell: Some("sh /srv/setup/fix.sh".into()),
    }
}

pub fn m_fix_plan() -> FixPlan {
    FixPlan {
        check: "udev".into(),
        commands: vec![],
        root: true,
        root_shell: None,
    }
}

pub fn f_fix_request() -> FixRequest {
    FixRequest {
        check: "udev".into(),
    }
}

pub fn m_fix_request() -> FixRequest {
    FixRequest {
        check: "udev".into(),
    }
}

pub fn f_fix_result() -> FixResult {
    FixResult {
        check: "udev".into(),
        done: true,
        output: "done".into(),
        root_shell: Some("sh /srv/setup/fix.sh".into()),
    }
}

pub fn m_fix_result() -> FixResult {
    FixResult {
        check: "udev".into(),
        done: true,
        output: "done".into(),
        root_shell: None,
    }
}

pub fn f_fix_all() -> FixAll {
    FixAll {
        done: vec!["udev".into()],
        failed: BTreeMap::from([("firewall".into(), "firewall".into())]),
        skipped: BTreeMap::from([("image".into(), "skipped".into())]),
        root: vec![f_root_item()],
        root_shell: Some("sh /srv/setup/fix.sh".into()),
    }
}

pub fn m_fix_all() -> FixAll {
    FixAll {
        done: vec![],
        failed: BTreeMap::new(),
        skipped: BTreeMap::new(),
        root: vec![],
        root_shell: None,
    }
}

pub fn f_root_item() -> RootItem {
    RootItem {
        checks: vec!["udev".into()],
        commands: vec!["systemctl --user daemon-reload".into()],
    }
}

pub fn m_root_item() -> RootItem {
    RootItem {
        checks: vec![],
        commands: vec![],
    }
}

pub fn f_fix_run() -> FixRun {
    FixRun {
        check: Some("udev".into()),
    }
}

pub fn m_fix_run() -> FixRun {
    FixRun { check: None }
}

pub fn f_root_run() -> RootRun {
    RootRun {
        ok: false,
        output: "@@podstage-fix-0a1b2c3d 0 0\n".into(),
        done: vec!["udev".into()],
        failed: vec!["stream-firewall".into()],
    }
}

pub fn m_root_run() -> RootRun {
    RootRun {
        ok: true,
        output: String::new(),
        done: vec![],
        failed: vec![],
    }
}

pub fn f_applied_request() -> AppliedRequest {
    AppliedRequest {
        check: Some("firewall".into()),
        output: Some("done".into()),
    }
}

pub fn m_applied_request() -> AppliedRequest {
    AppliedRequest {
        check: None,
        output: None,
    }
}

pub fn f_applied() -> Applied {
    Applied {
        done: vec!["udev".into()],
        failed: vec!["firewall".into()],
    }
}

pub fn m_applied() -> Applied {
    Applied {
        done: vec![],
        failed: vec![],
    }
}

pub fn f_image_built() -> ImageBuilt {
    ImageBuilt {
        image: "podstage-session".into(),
        message: "built".into(),
    }
}

pub fn m_image_built() -> ImageBuilt {
    ImageBuilt {
        image: "podstage-session".into(),
        message: "built".into(),
    }
}

pub fn f_pruned() -> Pruned {
    Pruned { count: 1, freed: 1 }
}

pub fn m_pruned() -> Pruned {
    Pruned { count: 1, freed: 1 }
}

pub fn f_update_info() -> UpdateInfo {
    UpdateInfo {
        current: "0.10.5".into(),
        latest: "0.10.5".into(),
        newer: true,
        url: "https://example.org/releases/0.10.5".into(),
        image_rebuild: true,
        install: true,
        why: Some("This release is not complete yet.".into()),
    }
}

pub fn m_update_info() -> UpdateInfo {
    UpdateInfo {
        current: "0.10.5".into(),
        latest: "0.10.5".into(),
        newer: true,
        url: "https://example.org/releases/0.10.5".into(),
        image_rebuild: true,
        install: false,
        why: None,
    }
}

pub fn f_update_install() -> UpdateInstall {
    UpdateInstall {
        version: "0.10.6".into(),
    }
}

pub fn m_update_install() -> UpdateInstall {
    f_update_install()
}

pub fn f_update_handoff() -> UpdateHandoff {
    UpdateHandoff {
        version: "0.10.6".into(),
    }
}

pub fn m_update_handoff() -> UpdateHandoff {
    f_update_handoff()
}

pub fn f_uninstall_inventory() -> UninstallInventory {
    UninstallInventory {
        items: vec![f_uninstall_item()],
    }
}

pub fn m_uninstall_inventory() -> UninstallInventory {
    UninstallInventory { items: vec![] }
}

pub fn f_uninstall_item() -> UninstallItem {
    UninstallItem {
        key: UninstallKey::Data,
        label: "runtime data".into(),
        present: true,
        state: UninstallState::Kept,
        why: Some(UninstallWhy::SharedFolder),
        detail: "/home/player/.local/share/podstage".into(),
        sandboxes: vec![],
        root: true,
    }
}

pub fn m_uninstall_item() -> UninstallItem {
    UninstallItem {
        key: UninstallKey::Sandboxes,
        label: "sandboxes".into(),
        present: false,
        state: UninstallState::Removed,
        why: None,
        detail: String::new(),
        sandboxes: vec![],
        root: false,
    }
}

pub fn f_uninstall_request() -> UninstallRequest {
    UninstallRequest {
        sandboxes: true,
        shared: true,
        sandbox_ids: Some(SidList(vec![
            Sid::parse("stream-a").unwrap(),
            Sid::parse("stream-b").unwrap(),
        ])),
    }
}

pub fn m_uninstall_request() -> UninstallRequest {
    UninstallRequest {
        sandboxes: false,
        shared: false,
        sandbox_ids: None,
    }
}

pub fn f_uninstall_handoff() -> UninstallHandoff {
    UninstallHandoff {
        commands: vec!["systemctl --user daemon-reload".into()],
        root_shell: Some("sh /srv/setup/fix.sh".into()),
        unit: "podstage-uninstall".into(),
        delay_s: 5,
    }
}

pub fn m_uninstall_handoff() -> UninstallHandoff {
    UninstallHandoff {
        commands: vec![],
        root_shell: None,
        unit: "podstage-uninstall".into(),
        delay_s: 5,
    }
}

#[test]
fn test_plan_has_no_firewall_check_list() {
    covers!("F-SET-03");
    // A page reads the firewall rows from `checks`; the plan carries no
    // list of them, in the contract or on the wire.
    let c = super::contract();
    let object = &c.objects["SetupPlan"];
    for name in ["checks", "staged", "commands", "root_shell", "finished"] {
        assert!(object.fields.contains_key(name), "{name}");
    }
    assert!(!object.fields.contains_key("firewall_checks"));
    assert!(!object.required.iter().any(|f| f == "firewall_checks"));
    for plan in [f_setup_plan(), m_setup_plan()] {
        let wire = serde_json::to_value(&plan).unwrap();
        assert!(wire.get("firewall_checks").is_none(), "{wire}");
        assert_eq!(
            wire.as_object().unwrap().len(),
            object.fields.len(),
            "{wire}"
        );
    }
}

pub fn samples(out: &mut Vec<Sample>) {
    out.push(sample!(DoctorReport, f_doctor_report(), m_doctor_report()));
    out.push(sample!(DoctorCheck, f_doctor_check(), m_doctor_check()));
    out.push(sample!(SetupPlan, f_setup_plan(), m_setup_plan()));
    out.push(sample!(FixQuery, f_fix_query(), m_fix_query()));
    out.push(sample!(FixPlan, f_fix_plan(), m_fix_plan()));
    out.push(sample!(FixRequest, f_fix_request(), m_fix_request()));
    out.push(sample!(FixResult, f_fix_result(), m_fix_result()));
    out.push(sample!(FixAll, f_fix_all(), m_fix_all()));
    out.push(sample!(RootItem, f_root_item(), m_root_item()));
    out.push(sample!(FixRun, f_fix_run(), m_fix_run()));
    out.push(sample!(RootRun, f_root_run(), m_root_run()));
    out.push(sample!(
        AppliedRequest,
        f_applied_request(),
        m_applied_request()
    ));
    out.push(sample!(Applied, f_applied(), m_applied()));
    out.push(sample!(ImageBuilt, f_image_built(), m_image_built()));
    out.push(sample!(Pruned, f_pruned(), m_pruned()));
    out.push(sample!(UpdateInfo, f_update_info(), m_update_info()));
    out.push(sample!(
        UpdateInstall,
        f_update_install(),
        m_update_install()
    ));
    out.push(sample!(
        UpdateHandoff,
        f_update_handoff(),
        m_update_handoff()
    ));
    out.push(sample!(
        UninstallInventory,
        f_uninstall_inventory(),
        m_uninstall_inventory()
    ));
    out.push(sample!(
        UninstallItem,
        f_uninstall_item(),
        m_uninstall_item()
    ));
    out.push(sample!(
        UninstallRequest,
        f_uninstall_request(),
        m_uninstall_request()
    ));
    out.push(sample!(
        UninstallHandoff,
        f_uninstall_handoff(),
        m_uninstall_handoff()
    ));
}
