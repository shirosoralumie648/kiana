//! Run ownership and a recovery record independent of the manifest writer lock.

use super::*;

const JOURNAL_VERSION: u64 = 1;

/// Holds cross-process ownership until dispatch and result publication stop.
/// Kept separate from the short manifest lock so an external operation can
/// await its result and so a publication error can be recorded during contention.
#[derive(Debug)]
pub struct ExecutionJournal {
    _lease: file_durability::WriterLease,
    manifest_path: PathBuf,
    run_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionRecord {
    pub replay_id: String,
    pub node_id: String,
    pub input_identity: String,
    pub config_identity: String,
    pub operation_id: String,
    pub state: ExecutionState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExecutionState {
    /// No host call can have occurred before this record was written.
    Prepared,
    Dispatched,
    Failed {
        message: String,
        dispatched: bool,
    },
    Completed {
        graph_revision: u64,
        artifact: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        storage_error: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
struct Journal {
    format_version: u64,
    record: ExecutionRecord,
}

impl WorkflowCheckpointStore {
    pub fn lock_execution(&self, run_id: &str) -> Result<ExecutionJournal> {
        let manifest_path = self.manifest_path(run_id)?;
        let directory = parent(&manifest_path);
        io_at(directory, file_durability::create_dir_all(directory))?;
        let path = manifest_path.with_extension("execution.lock");
        let file = io_at(&path, file_durability::open_lock(&path))?;
        let lease = match file_durability::lock_file(file) {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(WorkflowCheckpointError::ExecutionActive(run_id.into()));
            }
            outcome => io_at(&path, outcome)?,
        };
        Ok(ExecutionJournal {
            _lease: lease,
            manifest_path,
            run_id: run_id.into(),
        })
    }

    /// Read-only inspection, including on stores predating the journal.
    pub fn load_execution(&self, run_id: &str, replay_id: &str) -> Result<Option<ExecutionRecord>> {
        let path = self.manifest_path(run_id)?.with_extension("execution.json");
        let Some(content) = read_optional(&path)? else {
            return Ok(None);
        };
        let journal: Journal = serde_json::from_value(parse_json(&path, &content)?)
            .map_err(|error| json_error(&path, error))?;
        if journal.format_version != JOURNAL_VERSION {
            return Err(WorkflowCheckpointError::FormatVersion(
                journal.format_version,
            ));
        }
        Ok((journal.record.replay_id == replay_id).then_some(journal.record))
    }
}

impl ExecutionJournal {
    /// Serialize the start of a step with a concurrent pause request. Once
    /// this returns, the step is allowed to finish even if a pause follows.
    pub fn begin_step(&self, record: &ExecutionRecord) -> Result<()> {
        let _writer = lock_manifest(&self.manifest_path)?;
        let manifest = read_manifest(&self.manifest_path)?;
        if manifest.replay_id != record.replay_id {
            return Err(WorkflowCheckpointError::ReplayChanged(self.run_id.clone()));
        }
        if manifest.pause_id.is_some() {
            return Err(WorkflowCheckpointError::Paused(self.run_id.clone()));
        }
        Ok(())
    }
    pub fn check_replay(&self, expected: &str) -> Result<()> {
        if read_manifest(&self.manifest_path)?.replay_id != expected {
            return Err(WorkflowCheckpointError::ReplayChanged(self.run_id.clone()));
        }
        Ok(())
    }

    /// Keep a failure marker in the v1 manifest so older readers also stop.
    pub fn reserve(&self, record: &ExecutionRecord, message: &str) -> Result<()> {
        let path = &self.manifest_path;
        let _writer = lock_manifest(path)?;
        let mut manifest = read_manifest(path)?;
        if manifest.replay_id != record.replay_id
            || manifest.nodes.contains_key(&record.node_id)
            || manifest.failure.as_ref().is_some_and(|failure| {
                failure.message == message
                    && (failure.node_id != record.node_id
                        || failure.input_identity != record.input_identity)
            })
        {
            return Err(WorkflowCheckpointError::ReplayChanged(self.run_id.clone()));
        }
        manifest.failure = Some(WorkflowFailure {
            node_id: record.node_id.clone(),
            input_identity: record.input_identity.clone(),
            message: message.into(),
        });
        write_manifest(path, &manifest)
    }

    pub fn save(&self, record: &ExecutionRecord) -> Result<()> {
        let path = self.manifest_path.with_extension("execution.json");
        let journal = Journal {
            format_version: JOURNAL_VERSION,
            record: record.clone(),
        };
        let value = serde_json::to_value(journal).map_err(|error| json_error(&path, error))?;
        atomic_write(&path, &kiana_json::stringify_canonical_lexical(&value))
    }

    pub fn invalidate(&self, node_ids: &[String], expected: Option<&str>) -> Result<String> {
        self.invalidate_for_pause(node_ids, expected, None)
    }

    pub fn invalidate_for_pause(
        &self,
        node_ids: &[String],
        expected: Option<&str>,
        expected_pause: Option<&str>,
    ) -> Result<String> {
        for node_id in node_ids {
            validate_id(node_id, "node ID")?;
        }
        let path = &self.manifest_path;
        let _writer = lock_manifest(path)?;
        let mut manifest = read_manifest(path)?;
        if manifest.pause_id.as_deref() != expected_pause {
            return Err(WorkflowCheckpointError::PauseChanged(self.run_id.clone()));
        }
        if expected.is_some_and(|id| id != manifest.replay_id) {
            return Err(WorkflowCheckpointError::ReplayChanged(self.run_id.clone()));
        }
        manifest.replay_id = uuid::Uuid::new_v4().to_string();
        if manifest
            .failure
            .as_ref()
            .is_some_and(|failure| node_ids.contains(&failure.node_id))
        {
            manifest.failure = None;
        }
        for node_id in node_ids {
            manifest.nodes.remove(node_id);
        }
        write_manifest(path, &manifest)?;
        Ok(manifest.replay_id)
    }
}
