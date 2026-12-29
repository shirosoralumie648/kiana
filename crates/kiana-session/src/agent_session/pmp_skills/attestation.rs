//! In-process admission of batches checked by the live host verifier.
//! A replayed journal or a persisted score cannot repopulate this table.
use super::{Repository, Version};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

type Key = (PathBuf, u64);
static ADMITTED: OnceLock<Mutex<BTreeMap<Key, String>>> = OnceLock::new();

fn snapshot(v: &Version) -> Result<String, String> {
    let value = serde_json::to_value((&v.revision(), &v.retention, &v.score, &v.retention_runs))
        .map_err(|_| "验收批次无法登记。")?;
    Ok(kiana_json::stringify_native(&value))
}

/// Called only after every pair was verified by the live host and the entire
/// batch was saved. This is deliberately not called from journal replay.
pub(super) fn register(repo: &Repository, v: &Version) -> Result<(), String> {
    let value = snapshot(v)?;
    let mut table = ADMITTED
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "验收批次登记不可用。")?;
    table.insert((repo.identity(), v.id), value);
    Ok(())
}

pub(super) fn verified(repo: &Repository, v: &Version) -> bool {
    let Ok(value) = snapshot(v) else { return false };
    let Some(table) = ADMITTED.get() else {
        return false;
    };
    let Ok(table) = table.lock() else {
        return false;
    };
    table.get(&(repo.identity(), v.id)) == Some(&value)
}

#[cfg(test)]
pub(super) fn forget(repo: &Repository, id: u64) {
    if let Some(table) = ADMITTED.get() {
        table.lock().unwrap().remove(&(repo.identity(), id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_session::pmp_skills::{Binding, Board, Entry, Score};

    #[test]
    fn admission_is_scoped_to_repository_revision_and_complete_batch() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let repo = Repository::fixture(first.path());
        let other = Repository::fixture(second.path());
        let binding = Binding {
            provider: "offline".into(),
            endpoint: "a".repeat(64),
            model: "local".into(),
            release: "test".into(),
            detailed: true,
            tools: Default::default(),
            contract: "b".repeat(64),
            thinking: None,
        };
        let mut board = Board::default();
        board.propose(Entry::Flow, vec![], &binding, None);
        let mut v = board.versions.remove(0);
        v.score = Some(Score {
            fixed: 2,
            broken: 0,
            tasks: 3,
            revision: v.revision(),
            receipts: vec!["one".into(), "two".into(), "three".into()],
            pairs: vec![],
        });
        assert!(!verified(&repo, &v));
        register(&repo, &v).unwrap();
        assert!(verified(&repo, &v));
        assert!(!verified(&other, &v));
        let mut changed = v.clone();
        changed.score.as_mut().unwrap().receipts[0].push('!');
        assert!(!verified(&repo, &changed));
        changed = v.clone();
        changed.binding.detailed = !changed.binding.detailed;
        assert!(!verified(&repo, &changed));
        changed = v.clone();
        changed.retention_runs.push(v.score.clone().unwrap());
        assert!(!verified(&repo, &changed));
        register(&repo, &changed).unwrap();
        assert!(!verified(&repo, &v));
        assert!(verified(&repo, &changed));
    }
}
