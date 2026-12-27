//! One-time notice when the account has no planning model in effect.
use serde_json::Value;
use std::path::Path;

const TEXT: &str = "现在按规则派工，配上规划模型后能拆任务、挑设备。在网页管家设置里选择，或运行 kiana work pm model <模型编号>。";

fn state_file(dir: &Path) -> std::path::PathBuf {
    dir.join("pm-planner-hint.json")
}

fn account_key(origin: &str, account: &str) -> String {
    format!("{origin}\u{1f}{account}")
}

fn seen(dir: &Path, origin: &str, account: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(state_file(dir)) else {
        return false;
    };
    let key = account_key(origin, account);
    serde_json::from_str::<Vec<String>>(&text)
        .is_ok_and(|keys| keys.iter().any(|item| item == &key))
}

fn remember(dir: &Path, origin: &str, account: &str) -> std::io::Result<()> {
    let path = state_file(dir);
    let mut keys: Vec<String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let key = account_key(origin, account);
    if !keys.iter().any(|item| item == &key) {
        keys.push(key);
    }
    let bytes = kiana_json::stringify_native(&serde_json::json!(keys));
    kiana_core::atomic_file::write_atomic(
        &path,
        bytes.as_bytes(),
        kiana_core::atomic_file::AtomicWriteMode::Private,
    )
}

/// `plannerAvailable` comes from the PM snapshot; absent means unknown, not missing.
pub(super) fn needed(view: &Value) -> bool {
    view["plannerAvailable"] == false
}

/// Returns the notice the first time this terminal sees an account without a
/// planning model, then remembers it per account under the local agent directory.
pub(super) fn first_time(view: &Value, origin: &str, account: &str) -> Option<String> {
    first_time_in(view, origin, account, &kiana_core::config::get_agent_dir())
}

fn first_time_in(view: &Value, origin: &str, account: &str, dir: &Path) -> Option<String> {
    if !needed(view) || seen(dir, origin, account) {
        return None;
    }
    match remember(dir, origin, account) {
        Ok(()) => Some(TEXT.to_owned()),
        Err(error) => Some(format!(
            "{TEXT}\n提示状态未能保存（{error}），下次仍会提示。"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn notice_shows_once_per_account_when_no_planner() {
        let dir = tempfile::tempdir().unwrap();
        let view = json!({"plannerAvailable": false});
        assert_eq!(
            first_time_in(&view, "https://cloud.example", "acct-a", dir.path()).as_deref(),
            Some(TEXT)
        );
        assert_eq!(
            first_time_in(&view, "https://cloud.example", "acct-a", dir.path()),
            None
        );
        assert_eq!(
            first_time_in(&view, "https://cloud.example", "acct-b", dir.path()).as_deref(),
            Some(TEXT)
        );
        assert_eq!(
            first_time_in(&view, "https://other.example", "acct-a", dir.path()).as_deref(),
            Some(TEXT)
        );
    }

    #[test]
    fn notice_is_silent_when_a_planner_is_available_or_unknown() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            first_time_in(
                &json!({"plannerAvailable": true}),
                "https://cloud.example",
                "acct-a",
                dir.path()
            ),
            None
        );
        assert_eq!(
            first_time_in(&json!({}), "https://cloud.example", "acct-a", dir.path()),
            None
        );
    }

    #[test]
    fn notice_reports_when_state_cannot_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(state_file(dir.path())).unwrap();
        let notice = first_time_in(
            &json!({"plannerAvailable": false}),
            "https://cloud.example",
            "acct-a",
            dir.path(),
        )
        .unwrap();
        assert!(notice.starts_with(TEXT));
        assert!(notice.contains("未能保存"));
    }
}
