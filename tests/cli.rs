use std::process::Command;

fn run(flag: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pvesail"))
        .arg(flag)
        .output()
        .unwrap()
}

#[test]
fn version_matches_installer_and_package() {
    let version = env!("CARGO_PKG_VERSION");
    let output = run("--version");
    assert!(output.status.success());
    assert_eq!(output.stdout, format!("PVESail v{version}\n").as_bytes());
    assert!(include_str!("../install.sh").contains(&format!("version='v{version}'")));
}

#[test]
fn help_and_unknown_options_do_not_start_menu() {
    for arg in ["--help", "-h"] {
        let output = run(arg);
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("pvesail [选项]"));
    }
    let output = run("--unknown");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("pvesail --help"));
}
