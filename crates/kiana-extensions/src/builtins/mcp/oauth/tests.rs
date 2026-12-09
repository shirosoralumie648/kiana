use super::*;

#[test]
fn refuses_wildcard_callback_hosts() {
    for url in ["http://0.0.0.0/cb", "http://[::]/cb"] {
        let overrides = LoginOAuthOverrides {
            callback_url: Some(url),
            ..Default::default()
        };
        assert!(apply_login_oauth_overrides(McpOAuthSettings::default(), &overrides).is_err());
    }
}

#[cfg(windows)]
#[test]
fn uses_a_windows_directory_handle_that_can_update_lock_times() {
    let directory = tempfile::tempdir().unwrap();
    touch_lock(directory.path()).unwrap();
}
