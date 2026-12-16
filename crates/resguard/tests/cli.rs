use std::process::Command;

#[test]
fn version_flag_prints_name_and_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_resguard")).arg("--version").output().expect("启动 resguard");
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).expect("stdout 是 UTF-8");
    assert_eq!(stdout.trim(), format!("resguard {}", env!("CARGO_PKG_VERSION")));
}
