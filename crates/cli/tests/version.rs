use std::process::Command;

#[test]
fn test_version_flag_prints_the_workspace_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_podstage"))
        .arg("--version")
        .output()
        .expect("run podstage");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("podstage {}", env!("CARGO_PKG_VERSION"))
    );
}
