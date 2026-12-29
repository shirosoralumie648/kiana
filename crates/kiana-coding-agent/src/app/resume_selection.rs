//! `--resume` 保留每次加载时的文件身份，拒绝同路径不同快照的歧义。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use kiana_session_core::session_manager::{SessionInfo, SessionListProgress, SessionSelection};

#[derive(Clone, Default)]
pub(super) struct ResumeSelections(Arc<Mutex<HashMap<String, Option<SessionSelection>>>>);

impl ResumeSelections {
    pub(super) fn record(&self, selected: Vec<SessionSelection>) -> Vec<SessionInfo> {
        let mut snapshots = self.0.lock().unwrap_or_else(|error| error.into_inner());
        selected
            .into_iter()
            .map(|selection| {
                let info = (*selection).clone();
                snapshots
                    .entry(info.path.clone())
                    .and_modify(|previous| {
                        if previous
                            .as_ref()
                            .is_some_and(|old| !old.same_snapshot(&selection))
                        {
                            *previous = None;
                        }
                    })
                    .or_insert(Some(selection));
                info
            })
            .collect()
    }

    pub(super) fn get(&self, path: &str) -> Option<SessionSelection> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(path)
            .cloned()
            .flatten()
    }
}

/// 部分进度只有 SessionInfo，不能作为可安全恢复的选择。
pub(super) fn progress_without_partial(
    progress: Option<SessionListProgress>,
) -> Option<SessionListProgress> {
    progress.map(|callback| {
        Arc::new(move |done, total, _| callback(done, total, None)) as SessionListProgress
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_session_core::session_manager::SessionManager;

    #[tokio::test]
    async fn changed_file_is_ambiguous_until_selector_reopened() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_str().unwrap();
        let path = temp.path().join("session.jsonl");
        let header = format!(
            "{}\n",
            kiana_json::stringify_native(&serde_json::json!({
                "type": "session", "version": 3, "id": "selected",
                "timestamp": "2025-01-01T00:00:00Z", "cwd": dir
            }))
        );
        std::fs::write(&path, &header).unwrap();
        let list = || async {
            SessionManager::list_selected(dir, Some(dir), None, None)
                .await
                .unwrap()
        };
        let original = list().await;
        assert_eq!(original.len(), 1);
        let key = original[0].path.clone();
        let snapshots = ResumeSelections::default();
        snapshots.record(original.clone());
        snapshots.record(original);
        assert!(snapshots.get(&key).is_some());

        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"\n")
            .unwrap();
        snapshots.record(list().await);
        assert!(
            snapshots.get(&key).is_none(),
            "append must not select a later snapshot"
        );

        let reopened = ResumeSelections::default();
        reopened.record(list().await);
        assert!(reopened.get(&key).is_some());
        std::fs::rename(&path, temp.path().join("original.bak")).unwrap();
        std::fs::write(&path, &header).unwrap();
        reopened.record(list().await);
        assert!(
            reopened.get(&key).is_none(),
            "replacement must not select a later snapshot"
        );
        let fresh = ResumeSelections::default();
        fresh.record(list().await);
        assert!(fresh.get(&key).is_some());
    }
}
