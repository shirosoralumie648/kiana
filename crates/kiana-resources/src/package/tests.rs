use std::{env, process::Command};

use super::is_offline_mode_enabled;

#[test]
fn offline_flag_parsing_matches_ts() {
    const CHILD_EXPECTED: &str = "KIANA_TEST_RESOURCES_OFFLINE_EXPECTED";
    if let Ok(expected) = env::var(CHILD_EXPECTED) {
        assert_eq!(
            is_offline_mode_enabled(),
            expected == "true",
            "KIANA_OFFLINE={:?}",
            env::var_os("KIANA_OFFLINE")
        );
        return;
    }

    for (value, expected) in [
        (None, "false"),
        (Some("1"), "true"),
        (Some("true"), "true"),
        (Some("TRUE"), "true"),
        (Some("yes"), "true"),
        (Some("Yes"), "true"),
        (Some("0"), "false"),
        (Some("false"), "false"),
        (Some("no"), "false"),
        (Some("2"), "false"),
        (Some(""), "false"),
    ] {
        let mut child = Command::new(env::current_exe().expect("test binary"));
        child
            .args(["--exact", "package::tests::offline_flag_parsing_matches_ts"])
            .env(CHILD_EXPECTED, expected)
            .env_remove("KIANA_OFFLINE");
        if let Some(value) = value {
            child.env("KIANA_OFFLINE", value);
        }
        let output = child.output().expect("run offline environment fixture");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "KIANA_OFFLINE={value:?}\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
    }
}
