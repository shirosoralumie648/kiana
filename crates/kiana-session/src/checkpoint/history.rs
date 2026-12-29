//! Private evidence for reversing tool effects on a particular session branch.
//! Only the dispatch identifier is stored in the session transcript.

use super::*;
use std::io::Read;

const VERSION: u32 = 1;
const MAX_RECORD_BYTES: u64 = 32 * 1024 * 1024;
const MAX_WORKDIR_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileRevision {
    pub sha: String,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ToolFileChange {
    pub path: String,
    pub before: Option<FileRevision>,
    pub after: Option<FileRevision>,
    pub peer: Option<String>,
    pub proven: bool,
    #[serde(default)]
    pub allow_merge: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    version: u32,
    recorded_at_ms: u64,
    changes: Vec<ToolFileChange>,
}

pub(crate) type RestoreHistory = Vec<Option<Vec<ToolFileChange>>>;

impl CheckpointManager {
    pub(crate) fn store_tool_history(
        &self,
        workdir: &Path,
        session: &str,
        dispatch: &str,
        mut changes: Vec<ToolFileChange>,
    ) -> Result<(), CheckpointError> {
        let workdir = canonical_workdir(workdir)?;
        let _lock = self
            .operation_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let paths = self.project_paths(&workdir);
        // The matching checkpoint can be unavailable (an oversized or excluded workspace).
        // In that case avoid storing any body out of scope.
        if !paths.metadata.is_file() {
            return Ok(());
        }
        let git = GitRunner {
            manager: self,
            paths: &paths,
            workdir: &workdir,
        };
        let candidates: Vec<_> = changes
            .iter()
            .filter(|change| is_safe_relative(&change.path))
            .map(|change| change.path.clone())
            .collect();
        let ignored = restore::ignored_paths(&git, &candidates)?;
        let state = self.state_dir.strip_prefix(&workdir).ok();
        let blocked: HashSet<_> = changes
            .iter()
            .filter(|change| {
                let path = Path::new(&change.path);
                !change.proven
                    || !is_safe_relative(&change.path)
                    || ignored.contains(&change.path)
                    || undo::undo_target(&workdir, &change.path).is_err()
                    || state.is_some_and(|state| path.starts_with(state))
                    || excluded_for_history(path, &self.options.exclude_components)
            })
            .map(|change| change.path.clone())
            .collect();
        for change in &mut changes {
            if blocked.contains(&change.path)
                || change
                    .peer
                    .as_ref()
                    .is_some_and(|peer| blocked.contains(peer))
            {
                change.proven = false;
                change.before = None;
                change.after = None;
            }
        }
        let entry = Entry {
            version: VERSION,
            recorded_at_ms: now_millis(),
            changes,
        };
        let value = serde_json::to_value(entry)
            .map_err(|error| CheckpointError::Metadata(error.to_string()))?;
        let bytes = kiana_json::js_object::stringify_pretty(&value, 0);
        let root = history_root(&paths);
        prune(&root, now_millis(), self.options.ledger.retention_ms)?;
        if bytes.len() as u64 > MAX_RECORD_BYTES
            || dir_size(&root).saturating_add(bytes.len() as u64) > MAX_WORKDIR_BYTES
        {
            return Err(CheckpointError::Metadata(
                "checkpoint history capacity reached".into(),
            ));
        }
        let path = history_path(&root, session, dispatch);
        fs::create_dir_all(&root)?;
        write_atomic_with(
            &path,
            bytes.as_bytes(),
            WritePolicy::Mode(AtomicWriteMode::Private),
            |file| file.sync_all(),
        )?;
        Ok(())
    }

    pub(crate) fn load_tool_history(
        &self,
        workdir: &Path,
        session: &str,
        dispatches: &[Option<String>],
    ) -> Result<RestoreHistory, CheckpointError> {
        let workdir = canonical_workdir(workdir)?;
        let root = history_root(&self.project_paths(&workdir));
        let now = now_millis();
        let retention = self.options.ledger.retention_ms;
        Ok(dispatches
            .iter()
            .map(|id| {
                let path = history_path(&root, session, id.as_ref()?);
                let file = fs::File::open(path).ok()?;
                let mut bytes = Vec::new();
                file.take(MAX_RECORD_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                if bytes.len() as u64 > MAX_RECORD_BYTES {
                    return None;
                }
                let text = std::str::from_utf8(&bytes).ok()?;
                let value = kiana_json::js_parse::parse_native(text).ok()?;
                let entry: Entry = serde_json::from_value(value).ok()?;
                (entry.version == VERSION && !expired(now, entry.recorded_at_ms, retention))
                    .then_some(entry.changes)
            })
            .collect())
    }
}

fn excluded_for_history(path: &Path, extra: &[String]) -> bool {
    path.components().any(|component| {
        let Component::Normal(part) = component else {
            return true;
        };
        let part = part.to_string_lossy();
        part.starts_with(guarded::STAGE_PREFIX)
            || [".git", ".kiana", "node_modules", "target"].contains(&part.as_ref())
            || extra.iter().any(|name| name == part.as_ref())
    })
}

pub(super) fn history_root(paths: &ProjectPaths) -> PathBuf {
    paths.root.join("history").join(&paths.workdir_key)
}

fn history_path(root: &Path, session: &str, dispatch: &str) -> PathBuf {
    // Hash independently so arbitrary session or entry IDs cannot alias by concatenation.
    root.join(format!(
        "{}-{}.json",
        sha256_hex(session.as_bytes()),
        sha256_hex(dispatch.as_bytes())
    ))
}

fn expired(now: u64, recorded: u64, retention: u64) -> bool {
    retention != 0 && now.saturating_sub(recorded) > retention
}

pub(super) fn prune(root: &Path, now: u64, retention: u64) -> Result<(), CheckpointError> {
    let files = match fs::read_dir(root) {
        Ok(files) => files,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for file in files {
        let file = file?;
        if !file.file_type()?.is_file()
            || file.path().extension().and_then(|ext| ext.to_str()) != Some("json")
        {
            continue;
        }
        let modified = file.metadata()?.modified()?;
        let recorded = modified
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if expired(now, recorded, retention)
            && let Err(error) = fs::remove_file(file.path())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
    }
    Ok(())
}
