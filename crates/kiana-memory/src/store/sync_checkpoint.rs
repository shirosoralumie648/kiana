use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::entry::content_digest;
use crate::error::{MemoryResult, io_error};
use crate::sync_engine::{SyncBaseline, SyncScope};

use super::{MemoryStore, atomic_write};

impl MemoryStore {
    /// 只恢复本设备在指定作用域确认过的远端修订和摘要。
    pub(crate) fn load_sync_baselines(
        &self,
        scope: &SyncScope,
        device_id: &str,
    ) -> MemoryResult<BTreeMap<String, SyncBaseline>> {
        self.verify_sync_scope(scope)?;
        let _lock = self.lock()?;
        read_baselines(&self.checkpoint_path(scope, device_id))
    }

    /// 合并已确认的修订，防止另一个较慢的同步进程覆盖更新的检查点。
    pub(crate) fn save_sync_baselines(
        &self,
        scope: &SyncScope,
        device_id: &str,
        baselines: &BTreeMap<String, SyncBaseline>,
    ) -> MemoryResult<()> {
        self.verify_sync_scope(scope)?;
        if baselines.is_empty() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let path = self.checkpoint_path(scope, device_id);
        let mut stored = read_baselines(&path)?;
        let mut changed = false;
        for (id, baseline) in baselines {
            if stored
                .get(id)
                .is_none_or(|previous| baseline.revision > previous.revision)
            {
                stored.insert(id.clone(), baseline.clone());
                changed = true;
            }
        }
        if changed {
            let json = kiana_json::js_object::stringify(&serde_json::to_value(stored)?);
            atomic_write(&path, json.as_bytes())?;
        }
        Ok(())
    }

    fn checkpoint_path(&self, scope: &SyncScope, device_id: &str) -> PathBuf {
        let key = match scope {
            SyncScope::Account => format!("account:{device_id}"),
            SyncScope::Project(id) => format!("project:{}:{id}{device_id}", id.len()),
        };
        let digest = content_digest(key.as_bytes());
        self.paths
            .state_dir
            .join(format!("memory-sync-{digest}.json"))
    }
}

fn read_baselines(path: &Path) -> MemoryResult<BTreeMap<String, SyncBaseline>> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(io_error(path, error)),
    }
}
