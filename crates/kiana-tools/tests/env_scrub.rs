//! I-03 Stage 1：bash 子进程环境剥离（ADR-005）。
//!
//! 通过重新执行本测试二进制验证真实进程环境：父进程显式注入若干敏感变量，
//! 子进程调用 [`kiana_tools::bash::scrubbed_shell_env`] 并断言它们不可见，
//! 同时普通变量与 `PATH` 保持可见。

use std::process::Command;

const CHILD_ENV: &str = "KIANA_ENV_SCRUB_CHILD";
const CREDENTIAL_NAMES: &[&str] = &[
    "ACME_API_TOKEN",
    "AWS_SECRET_ACCESS_KEY",
    "OPENAI_API_KEY",
    "DATABASE_URL",
    "SOME_PASSWORD",
    "PGPASSWORD",
    "mysql_pwd",
    "DOCKER_PASS",
    "NPM_AUTH",
    "SERVICE_PRIVATE_FILE",
    "HTTPS_PROXY_USERNAME",
];

#[test]
fn child_reports_scrubbed_env() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    let env = kiana_tools::bash::scrubbed_shell_env();
    for &key in CREDENTIAL_NAMES {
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
    assert!(
        env.keys().any(|key| if cfg!(windows) {
            key.eq_ignore_ascii_case("PATH")
        } else {
            key == "PATH"
        }),
        "PATH must survive"
    );
    assert_eq!(env["HTTP_PROXY"], "http://proxy.example:3128");
    assert_eq!(
        env.get("https_proxy")
            .or_else(|| env.get("HTTPS_PROXY"))
            .map(String::as_str),
        Some("proxy.example:3128")
    );
    assert_eq!(env["ALL_PROXY"], "socks5://[::1]:1080");
    assert_eq!(env["NO_PROXY"], "localhost,.example.org");
    println!("CHILD_OK");
}

#[test]
fn sensitive_host_environment_is_not_visible_to_bash() {
    let exe = std::env::current_exe().expect("current test binary");
    let output = Command::new(exe)
        .arg("--exact")
        .arg(test_name!("child_reports_scrubbed_env"))
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
        .envs(
            CREDENTIAL_NAMES
                .iter()
                .map(|name| (*name, "fixture-secret")),
        )
        .env(
            "HTTP_PROXY",
            "http://fixture-user:p%40ss@proxy.example:3128",
        )
        .env(
            "https_proxy",
            "fixture-user:fixture-secret@proxy.example:3128",
        )
        .env("ALL_PROXY", "socks5://[::1]:1080")
        .env("NO_PROXY", "localhost,.example.org")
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

/// S0-D：`execute_bash`（bash_executor 路径）同样必须剥离敏感环境变量。
#[tokio::test]
async fn execute_bash_path_scrubs_sensitive_environment() {
    let operations = kiana_tools::bash::create_local_bash_operations(None);
    let secret = "kiana-env-scrub-secret";
    // SAFETY: 测试进程内设置；断言只关心子进程是否能读到该变量。
    unsafe {
        std::env::set_var("ACME_API_TOKEN", secret);
    }
    let result = kiana_tools::bash_executor::execute_bash_with_operations(
        "printf '%s' \"${ACME_API_TOKEN:-absent}\"",
        ".",
        operations.as_ref(),
        None,
    )
    .await
    .expect("execute_bash");
    unsafe {
        std::env::remove_var("ACME_API_TOKEN");
    }
    assert!(
        !result.output.contains(secret),
        "sensitive env leaked into execute_bash child: {}",
        result.output
    );
    assert_eq!(
        crate::search_shell_test_support::strip_elapsed_note(&result.output),
        "absent"
    );
}
