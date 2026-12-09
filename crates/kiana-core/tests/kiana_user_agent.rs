//! Tests for the native Kiana user agent.

use kiana_core::changelog::get_kiana_user_agent;

#[test]
fn identifies_the_native_platform_and_architecture() {
    assert_eq!(
        get_kiana_user_agent("1.2.3"),
        format!(
            "kiana/1.2.3 ({}; rust; {})",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    );
}

#[test]
fn keeps_the_given_version_verbatim() {
    let user_agent = get_kiana_user_agent("0.0.0-test");
    assert!(user_agent.starts_with("kiana/0.0.0-test "));
}
