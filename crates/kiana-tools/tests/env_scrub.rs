//! I-03 Stage 1：bash 子进程环境剥离（ADR-005）。
//!
//! 通过重新执行本测试二进制验证真实进程环境：父进程显式注入若干敏感变量，
//! 子进程调用 [`kiana_tools::bash::scrubbed_shell_env`] 并断言它们不可见，
//! 同时普通变量与 `PATH` 保持可见。

use std::process::Command;

const CHILD_ENV: &str = "KIANA_ENV_SCRUB_CHILD";

#[test]
fn child_reports_scrubbed_env() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    let env = kiana_tools::bash::scrubbed_shell_env();
    for key in [
        "ACME_API_TOKEN",
        "AWS_SECRET_ACCESS_KEY",
        "OPENAI_API_KEY",
        "DATABASE_URL",
        "SOME_PASSWORD",
    ] {
        assert!(
            !env.contains_key(key),
            "{key} must not reach the bash subprocess"
        );
    }
    assert_eq!(
        env.get("KIANA_ENV_SCRUB_VISIBLE").map(String::as_str),
        Some("visible"),
        "ordinary variables must survive"
    );
    assert!(env.contains_key("PATH"), "PATH must survive");
    println!("CHILD_OK");
}

#[test]
fn sensitive_host_environment_is_not_visible_to_bash() {
    let exe = std::env::current_exe().expect("current test binary");
    let output = Command::new(exe)
        .arg("--exact")
        .arg("child_reports_scrubbed_env")
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
        .env("ACME_API_TOKEN", "token-value")
        .env("AWS_SECRET_ACCESS_KEY", "aws-secret")
        .env("OPENAI_API_KEY", "sk-test")
        .env("DATABASE_URL", "postgres://user:pass@localhost/db")
        .env("SOME_PASSWORD", "hunter2")
        .env("KIANA_ENV_SCRUB_VISIBLE", "visible")
        .output()
        .expect("spawn child test process");

    assert!(
        output.status.success(),
        "child environment assertions failed; status={:?}\nstdout={}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("CHILD_OK"),
        "child test did not run the scrub assertions; stdout={}",
        String::from_utf8_lossy(&output.stdout)
    );
}
