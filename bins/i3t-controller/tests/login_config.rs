//! 启动失败时会展开整条错误链，包含内联密钥的配置行不能出现在诊断里。

#[test]
fn malformed_login_config_reports_the_location_without_echoing_the_secret() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken-login.toml");
    std::fs::write(&path, "[oidc]\nclient_secret = \"dummy-secret-for-test\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_i3t-controller"))
        .arg("--data-dir")
        .arg(dir.path())
        .args(["--public-addr", "ctl.example.com:20331", "--login-config"])
        .arg(path)
        .env_remove("I3T_DATABASE_URL")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("broken-login.toml") && stderr.contains("第 2 行"), "{stderr}");
    assert!(!stderr.contains("dummy-secret-for-test"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("dummy-secret-for-test"));
}
