//! `core/resolve-config-value.ts` 的移植测试。
//!
//! TS 源：`packages/coding-agent/test/resolve-config-value.test.ts`（8 个 `test(...)` 语句，
//! 其中 `test.each(["!exit 1", "!nonexistent-command-12345", "!printf ''"])` 参数化 3 例，
//! 运行时共 10 例）。每个测试上方的 `TS:` 注释保留原测试标题逐字。
//!
//! 测试通过 [`TEST_LOCK`] 串行化：TS 侧 vitest 在同一文件内顺序执行，而 Rust 默认并发；
//! 缓存与 `process.env` 都是进程级状态，并发会让计数/环境断言互相干扰。

#[cfg(unix)]
use std::fs;

use indexmap::IndexMap;
use kiana_config::resolve_config_value::{
    CommandExecutionPolicy, ConfigEnv, ConfigValueError, clear_config_value_cache,
    get_config_value_env_var_name, get_config_value_env_var_names,
    get_missing_config_value_env_var_names, is_command_config_value, is_config_value_configured,
    resolve_config_value, resolve_config_value_async, resolve_config_value_or_error_async,
    resolve_config_value_or_throw, resolve_headers, resolve_headers_or_throw,
};
use kiana_config::settings::layers::ConfigLayerSource;
use tokio::sync::{Mutex, MutexGuard};
#[cfg(unix)]
use tokio_util::sync::CancellationToken;

static TEST_LOCK: Mutex<()> = Mutex::const_new(());

/// 同步测试和异步测试共用同一把锁（进程级缓存和环境变量）。
fn serial() -> MutexGuard<'static, ()> {
    TEST_LOCK.blocking_lock()
}

fn set_env(name: &str, value: &str) {
    // SAFETY: 本文件的测试共用 `TEST_LOCK`，没有其它测试线程并发读写环境变量。
    unsafe { std::env::set_var(name, value) };
}

fn remove_env(name: &str) {
    // SAFETY: 同上。
    unsafe { std::env::remove_var(name) };
}

/// TS: "resolves literals, environment templates, and escapes"。
#[test]
fn resolves_literals_environment_templates_and_escapes() {
    let _serial = serial();
    clear_config_value_cache();

    set_env("TEST_CONFIG_LEFT", "left");
    set_env("TEST_CONFIG_RIGHT", "right");
    assert_eq!(
        resolve_config_value("literal-key", None).as_deref(),
        Some("literal-key")
    );
    assert_eq!(
        resolve_config_value("$TEST_CONFIG_LEFT", None).as_deref(),
        Some("left")
    );
    assert_eq!(
        resolve_config_value("${TEST_CONFIG_LEFT}_$TEST_CONFIG_RIGHT", None).as_deref(),
        Some("left_right")
    );
    assert_eq!(
        resolve_config_value("$$TEST_CONFIG_LEFT", None).as_deref(),
        Some("$TEST_CONFIG_LEFT")
    );
    assert_eq!(
        resolve_config_value("$!literal-$TEST_CONFIG_RIGHT", None).as_deref(),
        Some("!literal-right")
    );

    remove_env("TEST_CONFIG_LEFT");
    remove_env("TEST_CONFIG_RIGHT");
    clear_config_value_cache();
}

/// TS: "uses credential-scoped environment before process.env"。
#[test]
fn uses_credential_scoped_environment_before_process_env() {
    let _serial = serial();
    clear_config_value_cache();

    set_env("TEST_CONFIG_SCOPED", "process");
    let mut env = ConfigEnv::new();
    env.insert("TEST_CONFIG_SCOPED".to_string(), "credential".to_string());
    assert_eq!(
        resolve_config_value("$TEST_CONFIG_SCOPED", Some(&env)).as_deref(),
        Some("credential")
    );

    remove_env("TEST_CONFIG_SCOPED");
    clear_config_value_cache();
}

#[cfg(unix)]
fn user_policy() -> CommandExecutionPolicy {
    CommandExecutionPolicy::for_source(ConfigLayerSource::User)
}

#[cfg(unix)]
#[tokio::test]
async fn trusted_helpers_get_literal_arguments_and_trimmed_output() {
    let _serial = TEST_LOCK.lock().await;
    let config = "!/usr/bin/printf '%s' '  one | two $NAME  '";
    for source in [
        ConfigLayerSource::User,
        ConfigLayerSource::Managed,
        ConfigLayerSource::Enterprise,
    ] {
        assert_eq!(
            resolve_config_value_async(
                config,
                None,
                CommandExecutionPolicy::for_source(source),
                None
            )
            .await
            .as_deref(),
            Some("one | two $NAME"),
        );
    }
    for config in [
        "!printf relative",
        "!/usr/bin/printf ''",
        "!/usr/bin/false",
        "!/nonexistent/config-helper",
    ] {
        assert_eq!(
            resolve_config_value_async(config, None, user_policy(), None).await,
            None
        );
    }
}

#[tokio::test]
async fn helper_permission_defaults_to_deny() {
    let _serial = TEST_LOCK.lock().await;
    let config = "!/usr/bin/printf harmless";
    assert!(resolve_config_value(config, None).is_none());
    assert!(resolve_config_value_or_throw(config, "test", None).is_err());
    for source in ConfigLayerSource::ALL {
        if matches!(
            source,
            ConfigLayerSource::User | ConfigLayerSource::Managed | ConfigLayerSource::Enterprise
        ) {
            continue;
        }
        let policy = CommandExecutionPolicy::for_source(source);
        let error = resolve_config_value_or_error_async(config, "test", None, policy, None)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("requires a trusted source"),
            "{source:?}"
        );
    }
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn helper_cache_expires_clears_and_does_not_retain_failures() {
    let _serial = TEST_LOCK.lock().await;
    clear_config_value_cache();
    // Real process I/O must progress while Tokio is using its real clock.
    tokio::time::resume();
    let directory = tempfile::tempdir().expect("temp dir");
    let file = directory.path().join("value");
    let command = format!("!/bin/cat '{}'", file.display());
    let read = || resolve_config_value_async(&command, None, user_policy(), None);
    assert_eq!(read().await, None);
    fs::write(&file, "first").unwrap();
    assert_eq!(read().await.as_deref(), Some("first"));
    fs::write(&file, "second").unwrap();
    assert_eq!(read().await.as_deref(), Some("first"));
    tokio::task::yield_now().await;
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(31)).await;
    tokio::task::yield_now().await;
    tokio::time::resume();
    assert_eq!(read().await.as_deref(), Some("second"));
    fs::write(&file, "third").unwrap();
    clear_config_value_cache();
    assert_eq!(read().await.as_deref(), Some("third"));
}

#[cfg(unix)]
#[tokio::test]
async fn helper_cancellation_and_timeout_leave_the_local_set_responsive() {
    use std::time::{Duration, Instant};

    let _serial = TEST_LOCK.lock().await;
    tokio::task::LocalSet::new()
        .run_until(async {
            let cancellation = CancellationToken::new();
            let started = Instant::now();
            let cancel_request = async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                cancellation.cancel();
            };
            let resolve = resolve_config_value_or_error_async(
                "!/bin/sleep 5",
                "test",
                None,
                user_policy(),
                Some(&cancellation),
            );
            let (result, ()) = tokio::join!(resolve, cancel_request);
            assert!(result.unwrap_err().to_string().contains("helper cancelled"));
            assert!(started.elapsed() < Duration::from_secs(2));

            let policy = user_policy().with_timeout(Duration::from_millis(20));
            let error =
                resolve_config_value_or_error_async("!/bin/sleep 5", "test", None, policy, None)
                    .await
                    .unwrap_err();
            assert!(error.to_string().contains("helper timed out"));
        })
        .await;
}

/// TS: "does not cache environment values"。
#[test]
fn does_not_cache_environment_values() {
    let _serial = serial();
    clear_config_value_cache();

    set_env("TEST_CONFIG_DYNAMIC", "first");
    assert_eq!(
        resolve_config_value("$TEST_CONFIG_DYNAMIC", None).as_deref(),
        Some("first")
    );
    set_env("TEST_CONFIG_DYNAMIC", "second");
    assert_eq!(
        resolve_config_value("$TEST_CONFIG_DYNAMIC", None).as_deref(),
        Some("second")
    );

    remove_env("TEST_CONFIG_DYNAMIC");
    clear_config_value_cache();
}

#[test]
fn reports_environment_variable_names_in_order() {
    let _serial = serial();
    assert_eq!(
        get_config_value_env_var_name("$FOO"),
        Some("FOO".to_string())
    );
    assert_eq!(
        get_config_value_env_var_name("${FOO}"),
        Some("FOO".to_string())
    );
    assert_eq!(get_config_value_env_var_name("$FOO$BAR"), None);
    assert_eq!(get_config_value_env_var_name("literal"), None);
    assert_eq!(get_config_value_env_var_name("!echo $FOO"), None);
    assert_eq!(
        get_config_value_env_var_names("$B/${A}_$B"),
        vec!["B".to_string(), "A".to_string()]
    );
    assert_eq!(
        get_config_value_env_var_names("!echo $A"),
        Vec::<String>::new()
    );
    assert!(is_command_config_value("!echo hi"));
    assert!(!is_command_config_value("echo hi"));
    assert!(is_config_value_configured("literal", None));
    assert!(is_config_value_configured("!exit 1", None));
}

#[test]
fn parses_template_escapes_and_literal_fallbacks() {
    let _serial = serial();
    clear_config_value_cache();
    assert_eq!(resolve_config_value("a$$b", None).as_deref(), Some("a$b"));
    assert_eq!(resolve_config_value("a$!b", None).as_deref(), Some("a!b"));
    assert_eq!(resolve_config_value("$", None).as_deref(), Some("$"));
    assert_eq!(resolve_config_value("a$", None).as_deref(), Some("a$"));
    assert_eq!(resolve_config_value("${}", None).as_deref(), Some("${}"));
    assert_eq!(
        resolve_config_value("${INVALID-NAME}", None).as_deref(),
        Some("${INVALID-NAME}")
    );
    assert_eq!(
        resolve_config_value("${UNCLOSED", None).as_deref(),
        Some("${UNCLOSED")
    );
    assert_eq!(resolve_config_value("$$$$", None).as_deref(), Some("$$"));
    assert_eq!(resolve_config_value("", None).as_deref(), Some(""));
}

#[test]
fn reports_missing_environment_variables() {
    let _serial = serial();
    clear_config_value_cache();
    remove_env("KIANA_TEST_MISSING_A");
    remove_env("KIANA_TEST_MISSING_B");
    assert_eq!(
        get_missing_config_value_env_var_names("$KIANA_TEST_MISSING_A", None),
        vec!["KIANA_TEST_MISSING_A".to_string()]
    );
    let mut env = ConfigEnv::new();
    env.insert("KIANA_TEST_MISSING_A".to_string(), String::new());
    // 空串视为缺失（TS 的 `||`）。
    assert_eq!(
        get_missing_config_value_env_var_names("$KIANA_TEST_MISSING_A", Some(&env)),
        vec!["KIANA_TEST_MISSING_A".to_string()]
    );
    assert!(!is_config_value_configured("$KIANA_TEST_MISSING_A", None));
}

#[test]
fn gives_verbatim_resolution_errors() {
    let _serial = serial();
    clear_config_value_cache();
    remove_env("KIANA_TEST_MISSING_A");
    remove_env("KIANA_TEST_MISSING_B");

    let error = resolve_config_value_or_throw("!exit 1", "API key for provider \"x\"", None)
        .expect_err("ambient command is denied");
    assert!(error.to_string().contains("requires a trusted source"));

    let error =
        resolve_config_value_or_throw("$KIANA_TEST_MISSING_A", "API key for provider \"x\"", None)
            .expect_err("env var must be missing");
    assert_eq!(
        error.to_string(),
        "Failed to resolve API key for provider \"x\" from environment variable: KIANA_TEST_MISSING_A"
    );

    let error = resolve_config_value_or_throw(
        "${KIANA_TEST_MISSING_A}-${KIANA_TEST_MISSING_B}",
        "provider \"x\" header \"Authorization\"",
        None,
    )
    .expect_err("env vars must be missing");
    assert_eq!(
        error.to_string(),
        "Failed to resolve provider \"x\" header \"Authorization\" from environment variables: KIANA_TEST_MISSING_A, KIANA_TEST_MISSING_B"
    );
    assert_eq!(
        error,
        ConfigValueError::EnvironmentVariables {
            description: "provider \"x\" header \"Authorization\"".to_string(),
            names: vec![
                "KIANA_TEST_MISSING_A".to_string(),
                "KIANA_TEST_MISSING_B".to_string()
            ],
        }
    );

    let error = resolve_config_value_or_throw("$KIANA_TEST_MISSING_A", "API key", None)
        .expect_err("env var must be missing");
    assert!(matches!(
        error,
        ConfigValueError::EnvironmentVariable { .. }
    ));

    assert_eq!(
        resolve_config_value_or_throw("literal", "API key", None).expect("literal resolves"),
        "literal"
    );
    clear_config_value_cache();
}

#[test]
fn resolves_headers_and_drops_empty_values() {
    let _serial = serial();
    clear_config_value_cache();
    set_env("TEST_HEADER_VALUE", "from-env");

    let mut headers = IndexMap::new();
    headers.insert("A".to_string(), "literal".to_string());
    headers.insert("B".to_string(), "!printf ''".to_string());
    headers.insert("C".to_string(), "$TEST_HEADER_VALUE".to_string());
    headers.insert("D".to_string(), "$!escaped".to_string());

    let resolved = resolve_headers(Some(&headers), None).expect("headers resolve");
    // B 的空 stdout 被丢弃；`$!` 是转义（不是命令），D 保留为 "!escaped"。
    assert_eq!(resolved.len(), 3);
    let keys: Vec<&str> = resolved.keys().map(String::as_str).collect();
    assert_eq!(keys, vec!["A", "C", "D"]);
    assert_eq!(resolved["A"], "literal");
    assert_eq!(resolved["C"], "from-env");
    assert_eq!(resolved["D"], "!escaped");

    assert_eq!(resolve_headers(None, None), None);
    assert_eq!(resolve_headers(Some(&IndexMap::new()), None), None);

    remove_env("TEST_HEADER_VALUE");
    clear_config_value_cache();
}

#[test]
fn resolves_headers_or_throw_with_header_descriptions() {
    let _serial = serial();
    clear_config_value_cache();
    remove_env("KIANA_TEST_MISSING_HEADER");

    let mut headers = IndexMap::new();
    headers.insert(
        "Authorization".to_string(),
        "$KIANA_TEST_MISSING_HEADER".to_string(),
    );

    let error = resolve_headers_or_throw(Some(&headers), "provider \"x\"", None)
        .expect_err("header env var must be missing");
    assert_eq!(
        error.to_string(),
        "Failed to resolve provider \"x\" header \"Authorization\" from environment variable: KIANA_TEST_MISSING_HEADER"
    );

    let mut resolved_headers = IndexMap::new();
    resolved_headers.insert("X-Empty".to_string(), "literal-empty-check".to_string());
    let resolved = resolve_headers_or_throw(Some(&resolved_headers), "provider \"x\"", None)
        .expect("headers resolve");
    assert_eq!(
        resolved.as_ref().map(|map| map["X-Empty"].as_str()),
        Some("literal-empty-check")
    );

    assert_eq!(
        resolve_headers_or_throw(None, "provider \"x\"", None),
        Ok(None)
    );
    assert_eq!(
        resolve_headers_or_throw(Some(&IndexMap::new()), "provider \"x\"", None),
        Ok(None)
    );

    clear_config_value_cache();
}

/// 由 TS 参考实现生成的黄金向量（`tests/fixtures/resolve_config_value_golden.json`）。
///
/// 生成方式：`node --experimental-strip-types` 直接运行
/// `packages/coding-agent/src/core/resolve-config-value.ts`，对每个输入调用
/// `resolveConfigValue` / `getConfigValueEnvVarName(s)` / `getMissingConfigValueEnvVarNames` /
/// `isCommandConfigValue` / `isConfigValueConfigured`（scoped env 固定为
/// `{A:"1",B:"2",_:"3",LONG_NAME:"long",EMPTY:""}`），JSON 化后逐项比对。
#[test]
fn matches_ts_golden_vectors_for_template_parsing() {
    let _serial = serial();
    clear_config_value_cache();

    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/resolve_config_value_golden.json"))
            .expect("golden fixture");
    let env = golden_env();

    for case in fixture["cases"].as_array().expect("cases") {
        let config = case["c"].as_str().expect("c");
        let expected_value = if is_command_config_value(config) {
            None
        } else {
            case["value"].as_str()
        };
        assert_eq!(
            resolve_config_value(config, Some(&env)).as_deref(),
            expected_value,
            "resolveConfigValue({config:?})"
        );
        assert_eq!(
            get_config_value_env_var_name(config).as_deref(),
            case["envName"].as_str(),
            "getConfigValueEnvVarName({config:?})"
        );
        let expected_names: Vec<String> = case["envNames"]
            .as_array()
            .expect("envNames")
            .iter()
            .map(|name| name.as_str().expect("name").to_string())
            .collect();
        assert_eq!(
            get_config_value_env_var_names(config),
            expected_names,
            "getConfigValueEnvVarNames({config:?})"
        );
        let expected_missing: Vec<String> = case["missing"]
            .as_array()
            .expect("missing")
            .iter()
            .map(|name| name.as_str().expect("name").to_string())
            .collect();
        assert_eq!(
            get_missing_config_value_env_var_names(config, Some(&env)),
            expected_missing,
            "getMissingConfigValueEnvVarNames({config:?})"
        );
        assert_eq!(
            is_command_config_value(config),
            case["isCommand"].as_bool().expect("isCommand"),
            "isCommandConfigValue({config:?})"
        );
        assert_eq!(
            is_config_value_configured(config, Some(&env)),
            case["configured"].as_bool().expect("configured"),
            "isConfigValueConfigured({config:?})"
        );
    }

    // `env?.[name] || process.env[name] || undefined` 的回退序列（空串视为缺失）。
    let expected_fallback: Vec<Option<String>> = fixture["fallback"]
        .as_array()
        .expect("fallback")
        .iter()
        .map(|value| value.as_str().map(str::to_string))
        .collect();
    set_env("TEST_PROBE", "from-process");
    let empty_scoped = ConfigEnv::from([("TEST_PROBE".to_string(), String::new())]);
    assert_eq!(
        resolve_config_value("$TEST_PROBE", Some(&empty_scoped)),
        expected_fallback[0]
    );
    let scoped = ConfigEnv::from([("TEST_PROBE".to_string(), "scoped".to_string())]);
    assert_eq!(
        resolve_config_value("$TEST_PROBE", Some(&scoped)),
        expected_fallback[1]
    );
    let other = ConfigEnv::from([("OTHER".to_string(), "x".to_string())]);
    assert_eq!(
        resolve_config_value("$TEST_PROBE", Some(&other)),
        expected_fallback[2]
    );
    set_env("TEST_PROBE", "");
    assert_eq!(
        resolve_config_value("$TEST_PROBE", None),
        expected_fallback[3]
    );
    set_env("TEST_PROBE", "  padded  ");
    assert_eq!(
        resolve_config_value("$TEST_PROBE", None),
        expected_fallback[4]
    );
    remove_env("TEST_PROBE");

    clear_config_value_cache();
}

fn golden_env() -> ConfigEnv {
    ConfigEnv::from([
        ("A".to_string(), "1".to_string()),
        ("B".to_string(), "2".to_string()),
        ("_".to_string(), "3".to_string()),
        ("LONG_NAME".to_string(), "long".to_string()),
        ("EMPTY".to_string(), String::new()),
    ])
}

#[cfg(unix)]
#[tokio::test]
async fn trims_stdout_with_javascript_whitespace_semantics() {
    let _serial = TEST_LOCK.lock().await;
    let cases = [
        ("\u{00a0} x \u{feff}", "x"),
        ("\u{0085}x\u{0085}", "\u{0085}x\u{0085}"),
        ("\u{2028}a\u{2029}", "a"),
        ("a\u{2028}b", "a\u{2028}b"),
        ("\u{3000}x\u{3000}", "x"),
    ];
    for (input, expected) in cases {
        let command = format!("!/usr/bin/printf '%s' '{input}'");
        assert_eq!(
            resolve_config_value_async(&command, None, user_policy(), None)
                .await
                .as_deref(),
            Some(expected)
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn helper_output_is_bounded_and_errors_do_not_include_process_output() {
    let _serial = TEST_LOCK.lock().await;
    let limit = 1024 * 1024;
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("output");
    let command = format!("!/bin/cat '{}'", file.display());
    let read = || resolve_config_value_or_error_async(&command, "test", None, user_policy(), None);
    fs::write(&file, vec![b'x'; limit]).unwrap();
    assert_eq!(read().await.unwrap().len(), limit);
    fs::write(&file, vec![b'x'; limit + 1]).unwrap();
    let error = read().await.unwrap_err().to_string();
    assert!(error.contains("exceeded its limit"));
    assert!(!error.contains("xxxxx"));
    assert!(!error.contains(&*file.to_string_lossy()));
}

#[cfg(unix)]
#[tokio::test]
async fn helper_environment_excludes_template_environment() {
    let _serial = TEST_LOCK.lock().await;
    let env = ConfigEnv::from([("TEST_CONFIG_TOKEN".to_owned(), "sensitive-value".to_owned())]);
    let result = resolve_config_value_async("!/usr/bin/env", Some(&env), user_policy(), None)
        .await
        .unwrap();
    assert!(!result.contains("TEST_CONFIG_TOKEN"));
    assert!(!result.contains("sensitive-value"));
}
