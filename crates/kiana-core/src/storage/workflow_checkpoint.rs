//! Durable workflow node outputs stored by content and indexed by run.
//!
//! An atomic manifest replacement publishes a checkpoint only after its artifact is durable.
//! Invalidating a subgraph replaces the manifest once and keeps the immutable artifacts available
//! to other run manifests and readers that already opened a snapshot.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::file_durability;

mod execution;
pub use execution::{ExecutionJournal, ExecutionRecord, ExecutionState};

#[derive(Debug, thiserror::Error)]
pub enum WorkflowCheckpointError {
    #[error("workflow {0} must not be empty")]
    EmptyId(&'static str),
    #[error("workflow checkpoint I/O at {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("workflow checkpoint JSON at {}: {detail}", path.display())]
    Json { path: PathBuf, detail: String },
    #[error("invalid or missing workflow artifact {0}")]
    InvalidArtifact(String),
    #[error("workflow execution is active for run {0}; wait for it to stop before replaying")]
    ExecutionActive(String),
    #[error("workflow run {0} has been replayed; reopen the run before continuing")]
    ReplayChanged(String),
    #[error("workflow run {0} pause has changed; inspect it before continuing")]
    PauseChanged(String),
    #[error("workflow run {0} is paused")]
    Paused(String),
    #[error("unsupported workflow checkpoint format version {0}")]
    FormatVersion(u64),
    #[error(
        "workflow checkpoint for node {node_id} is already at revision {stored} (attempted {attempted})"
    )]
    StaleRevision {
        node_id: String,
        stored: u64,
        attempted: u64,
    },
}

impl WorkflowCheckpointError {
    /// Whether another writer currently holds the run manifest lock.
    pub fn is_lock_busy(&self) -> bool {
        matches!(self, Self::Io { source, .. } if source.kind() == io::ErrorKind::WouldBlock)
    }
}

type Result<T> = std::result::Result<T, WorkflowCheckpointError>;

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowCheckpoint {
    pub graph_revision: u64,
    pub artifact_sha256: String,
    pub artifact: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowGraphSnapshot {
    pub graph_revision: u64,
    pub definition_sha256: String,
    pub definition: Value,
}

#[derive(Debug, Clone)]
pub struct WorkflowCheckpointStore {
    root: PathBuf,
}

const FORMAT_VERSION: u64 = 1;
const PAUSE_FORMAT_VERSION: u64 = 2;

#[derive(Deserialize, Serialize)]
struct ArtifactRef {
    graph_revision: u64,
    artifact_sha256: String,
}

/// Durable failure at the execution cursor. Explicit replay invalidates it
/// together with the corresponding node checkpoints.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkflowFailure {
    pub node_id: String,
    pub input_identity: String,
    pub message: String,
}

#[derive(Deserialize, Serialize)]
struct RunManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pause_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resumed_pause_id: Option<String>,
    // Persist a new gate instance on replay, even when the same node is reached
    // again with identical inputs, output and graph revision.
    #[serde(default)]
    replay_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure: Option<WorkflowFailure>,
    format_version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    graph: Option<ArtifactRef>,
    nodes: BTreeMap<String, ArtifactRef>,
}

impl Default for RunManifest {
    fn default() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            pause_id: None,
            resumed_pause_id: None,
            replay_id: String::new(),
            failure: None,
            graph: None,
            nodes: BTreeMap::new(),
        }
    }
}

impl WorkflowCheckpointStore {
    /// The caller supplies a directory owned by the host, shared by its workflow runs.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The identity of the currently active user pause, if any.
    pub fn pause_id(&self, run_id: &str) -> Result<Option<String>> {
        Ok(read_manifest(&self.manifest_path(run_id)?)?.pause_id)
    }

    /// A fresh identity distinguishes this request from any earlier pause.
    pub fn pause(&self, run_id: &str) -> Result<String> {
        let path = self.manifest_path(run_id)?;
        let _writer = lock_manifest(&path)?;
        let mut manifest = read_manifest(&path)?;
        let id = uuid::Uuid::new_v4().to_string();
        manifest.pause_id = Some(id.clone());
        manifest.resumed_pause_id = None;
        // Old binaries reject v2 instead of silently dispatching through a pause.
        manifest.format_version = PAUSE_FORMAT_VERSION;
        write_manifest(&path, &manifest)?;
        Ok(id)
    }

    /// Clear only the exact pause observed by the user. Repeated confirmation
    /// is safe only while no newer pause has appeared.
    pub fn resume(&self, run_id: &str, expected: Option<&str>) -> Result<()> {
        let path = self.manifest_path(run_id)?;
        let _writer = lock_manifest(&path)?;
        let mut manifest = read_manifest(&path)?;
        if manifest.pause_id.is_none()
            && (expected.is_none() || manifest.resumed_pause_id.as_deref() == expected)
        {
            return Ok(());
        }
        if expected.is_none() || manifest.pause_id.as_deref() != expected {
            return Err(WorkflowCheckpointError::PauseChanged(run_id.into()));
        }
        manifest.pause_id = None;
        manifest.resumed_pause_id = expected.map(str::to_owned);
        write_manifest(&path, &manifest)
    }

    /// Publishes a successful node output. Each run has one writer at a time. Callers that
    /// run multiple engines should give each one a distinct run ID or coordinate ownership.
    pub fn save(
        &self,
        run_id: &str,
        node_id: &str,
        graph_revision: u64,
        artifact: &Value,
    ) -> Result<WorkflowCheckpoint> {
        let manifest_path = self.manifest_path(run_id)?;
        validate_id(node_id, "node ID")?;
        let _writer = lock_manifest(&manifest_path)?;
        let mut manifest = read_manifest(&manifest_path)?;
        if let Some(previous) = manifest.nodes.get(node_id)
            && previous.graph_revision > graph_revision
        {
            return Err(WorkflowCheckpointError::StaleRevision {
                node_id: node_id.into(),
                stored: previous.graph_revision,
                attempted: graph_revision,
            });
        }

        let (artifact_sha256, artifact) = self.store_cas_value(artifact)?;
        let reference = ArtifactRef {
            graph_revision,
            artifact_sha256: artifact_sha256.clone(),
        };
        manifest.nodes.insert(node_id.into(), reference);
        if manifest
            .failure
            .as_ref()
            .is_some_and(|failure| failure.node_id == node_id)
        {
            manifest.failure = None;
        }
        write_manifest(&manifest_path, &manifest)?;
        Ok(WorkflowCheckpoint {
            graph_revision,
            artifact_sha256,
            artifact,
        })
    }

    /// Publishes an updated workflow DAG definition and graph revision into the run manifest.
    pub fn save_graph(
        &self,
        run_id: &str,
        graph_revision: u64,
        definition: &Value,
    ) -> Result<WorkflowGraphSnapshot> {
        let manifest_path = self.manifest_path(run_id)?;
        let _writer = lock_manifest(&manifest_path)?;
        let mut manifest = read_manifest(&manifest_path)?;
        if let Some(previous) = &manifest.graph
            && previous.graph_revision > graph_revision
        {
            return Err(WorkflowCheckpointError::StaleRevision {
                node_id: "<graph>".into(),
                stored: previous.graph_revision,
                attempted: graph_revision,
            });
        }
        let (definition_sha256, definition) = self.store_cas_value(definition)?;
        manifest.graph = Some(ArtifactRef {
            graph_revision,
            artifact_sha256: definition_sha256.clone(),
        });
        write_manifest(&manifest_path, &manifest)?;
        Ok(WorkflowGraphSnapshot {
            graph_revision,
            definition_sha256,
            definition,
        })
    }

    /// Loads the latest persisted workflow DAG definition and revision for a run, if any.
    pub fn load_graph(&self, run_id: &str) -> Result<Option<WorkflowGraphSnapshot>> {
        let path = self.manifest_path(run_id)?;
        read_manifest(&path)?
            .graph
            .map(|reference| {
                let checkpoint = self.load_artifact(reference)?;
                Ok(WorkflowGraphSnapshot {
                    graph_revision: checkpoint.graph_revision,
                    definition_sha256: checkpoint.artifact_sha256,
                    definition: checkpoint.artifact,
                })
            })
            .transpose()
    }

    /// Atomically publishes both a patched workflow DAG definition and a node checkpoint.
    pub fn save_with_graph(
        &self,
        run_id: &str,
        node_id: &str,
        graph_revision: u64,
        artifact: &Value,
        definition: &Value,
    ) -> Result<WorkflowCheckpoint> {
        let manifest_path = self.manifest_path(run_id)?;
        validate_id(node_id, "node ID")?;
        let _writer = lock_manifest(&manifest_path)?;
        let mut manifest = read_manifest(&manifest_path)?;
        if let Some(previous) = manifest.nodes.get(node_id)
            && previous.graph_revision > graph_revision
        {
            return Err(WorkflowCheckpointError::StaleRevision {
                node_id: node_id.into(),
                stored: previous.graph_revision,
                attempted: graph_revision,
            });
        }
        if let Some(previous) = &manifest.graph
            && previous.graph_revision > graph_revision
        {
            return Err(WorkflowCheckpointError::StaleRevision {
                node_id: "<graph>".into(),
                stored: previous.graph_revision,
                attempted: graph_revision,
            });
        }
        let (definition_sha256, _) = self.store_cas_value(definition)?;
        let (artifact_sha256, artifact) = self.store_cas_value(artifact)?;
        manifest.graph = Some(ArtifactRef {
            graph_revision,
            artifact_sha256: definition_sha256,
        });
        manifest.nodes.insert(
            node_id.into(),
            ArtifactRef {
                graph_revision,
                artifact_sha256: artifact_sha256.clone(),
            },
        );
        write_manifest(&manifest_path, &manifest)?;
        Ok(WorkflowCheckpoint {
            graph_revision,
            artifact_sha256,
            artifact,
        })
    }

    pub fn load(&self, run_id: &str, node_id: &str) -> Result<Option<WorkflowCheckpoint>> {
        let path = self.manifest_path(run_id)?;
        validate_id(node_id, "node ID")?;
        read_manifest(&path)?
            .nodes
            .remove(node_id)
            .map(|reference| self.load_artifact(reference))
            .transpose()
    }

    /// Resolves every node through a single manifest snapshot.
    pub fn load_run(&self, run_id: &str) -> Result<BTreeMap<String, WorkflowCheckpoint>> {
        read_manifest(&self.manifest_path(run_id)?)?
            .nodes
            .into_iter()
            .map(|(id, reference)| Ok((id, self.load_artifact(reference)?)))
            .collect()
    }

    /// Publish a failed cursor without pretending that a node produced an output.
    pub fn save_failure(&self, run_id: &str, failure: WorkflowFailure) -> Result<()> {
        validate_id(&failure.node_id, "node ID")?;
        let path = self.manifest_path(run_id)?;
        let _writer = lock_manifest(&path)?;
        let mut manifest = read_manifest(&path)?;
        manifest.failure = Some(failure);
        write_manifest(&path, &manifest)
    }

    /// The failed cursor, if this run is waiting for an explicit replay.
    pub fn load_failure(&self, run_id: &str) -> Result<Option<WorkflowFailure>> {
        Ok(read_manifest(&self.manifest_path(run_id)?)?.failure)
    }

    /// Persistent identity of the last replay, empty before the first replay.
    pub fn replay_id(&self, run_id: &str) -> Result<String> {
        Ok(read_manifest(&self.manifest_path(run_id)?)?.replay_id)
    }

    /// Removes all specified references together. The CAS retains their immutable blobs.
    pub fn invalidate(&self, run_id: &str, node_ids: &[String]) -> Result<()> {
        validate_id(run_id, "run ID")?;
        if node_ids.is_empty() {
            return Ok(());
        }
        self.lock_execution(run_id)?.invalidate(node_ids, None)?;
        Ok(())
    }

    fn manifest_path(&self, run_id: &str) -> Result<PathBuf> {
        validate_id(run_id, "run ID")?;
        let key = digest(run_id.as_bytes());
        Ok(self.root.join("runs").join(format!("{key}.json")))
    }

    fn artifact_path(&self, key: &str) -> Result<PathBuf> {
        if key.len() != 64
            || !key
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(WorkflowCheckpointError::InvalidArtifact(key.into()));
        }
        Ok(self.root.join("artifacts").join(format!("{key}.json")))
    }

    fn store_cas_value(&self, value: &Value) -> Result<(String, Value)> {
        let bytes = kiana_json::stringify_canonical_lexical(value);
        let sha256 = digest(bytes.as_bytes());
        let path = self.artifact_path(&sha256)?;
        let canonical = parse_json(&path, &bytes)?;
        write_artifact(&path, &bytes, &sha256)?;
        Ok((sha256, canonical))
    }

    fn load_artifact(&self, reference: ArtifactRef) -> Result<WorkflowCheckpoint> {
        let path = self.artifact_path(&reference.artifact_sha256)?;
        let artifact = match read_optional(&path)? {
            Some(content) if digest(content.as_bytes()) == reference.artifact_sha256 => {
                parse_json(&path, &content)?
            }
            _ => {
                return Err(WorkflowCheckpointError::InvalidArtifact(
                    reference.artifact_sha256,
                ));
            }
        };
        Ok(WorkflowCheckpoint {
            graph_revision: reference.graph_revision,
            artifact_sha256: reference.artifact_sha256,
            artifact,
        })
    }
}

fn digest(input: &[u8]) -> String {
    let mut hash = String::with_capacity(64);
    for byte in Sha256::digest(input) {
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}

fn validate_id(id: &str, field: &'static str) -> Result<()> {
    if id.is_empty() {
        return Err(WorkflowCheckpointError::EmptyId(field));
    }
    Ok(())
}

fn lock_manifest(path: &Path) -> Result<file_durability::WriterLease> {
    let directory = parent(path);
    io_at(directory, file_durability::create_dir_all(directory))?;
    let lock_path = path.with_extension("lock");
    let file = io_at(&lock_path, file_durability::open_lock(&lock_path))?;
    io_at(&lock_path, file_durability::lock_file(file))
}

fn read_manifest(path: &Path) -> Result<RunManifest> {
    let Some(content) = read_optional(path)? else {
        return Ok(RunManifest::default());
    };
    let manifest: RunManifest = serde_json::from_value(parse_json(path, &content)?)
        .map_err(|error| json_error(path, error))?;
    if !matches!(
        manifest.format_version,
        FORMAT_VERSION | PAUSE_FORMAT_VERSION
    ) {
        return Err(WorkflowCheckpointError::FormatVersion(
            manifest.format_version,
        ));
    }
    Ok(manifest)
}

fn write_manifest(path: &Path, manifest: &RunManifest) -> Result<()> {
    let value = serde_json::to_value(manifest).map_err(|error| json_error(path, error))?;
    let json = kiana_json::stringify_canonical_lexical(&value);
    atomic_write(path, &json)
}

fn write_artifact(path: &Path, content: &str, key: &str) -> Result<()> {
    let directory = parent(path);
    io_at(directory, file_durability::create_dir_all(directory))?;
    match read_optional(path)? {
        Some(stored) if stored == content => {
            io_at(directory, file_durability::sync_directory(directory))
        }
        Some(_) => Err(WorkflowCheckpointError::InvalidArtifact(key.into())),
        None => atomic_write(path, content),
    }
}

fn atomic_write(path: &Path, content: &str) -> Result<()> {
    crate::atomic_file::write_atomic(
        path,
        content.as_bytes(),
        crate::atomic_file::AtomicWriteMode::ProjectShared,
    )
    .map_err(|source| WorkflowCheckpointError::Io {
        path: path.into(),
        source,
    })
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => io_at(path, Err(error)),
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .expect("checkpoint paths have a parent directory")
}

fn parse_json(path: &Path, content: &str) -> Result<Value> {
    kiana_json::parse_native(content).map_err(|error| json_error(path, error))
}

fn json_error(path: &Path, error: impl std::fmt::Display) -> WorkflowCheckpointError {
    WorkflowCheckpointError::Json {
        path: path.into(),
        detail: error.to_string(),
    }
}

fn io_at<T>(path: &Path, result: io::Result<T>) -> Result<T> {
    result.map_err(|source| WorkflowCheckpointError::Io {
        path: path.into(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn graph_snapshots_persist_and_reject_stale_revisions() {
        let dir = tempfile::tempdir().unwrap();
        let store = WorkflowCheckpointStore::new(dir.path());
        assert!(store.load_graph("run-1").unwrap().is_none());

        let v2 = json!({"id": "wf", "entry": "a", "nodes": [{"id": "a"}]});
        let saved = store.save_graph("run-1", 2, &v2).unwrap();
        assert_eq!(saved.graph_revision, 2);
        assert_eq!(store.load_graph("run-1").unwrap(), Some(saved));

        let err = store.save_graph("run-1", 1, &v2).unwrap_err();
        assert!(matches!(
            err,
            WorkflowCheckpointError::StaleRevision {
                stored: 2,
                attempted: 1,
                ..
            }
        ));

        let v3 = json!({"id": "wf", "entry": "a", "nodes": [{"id": "a"}, {"id": "b"}]});
        let node = store
            .save_with_graph("run-1", "gate", 3, &json!({"ok": true}), &v3)
            .unwrap();
        assert_eq!(node.graph_revision, 3);
        let reopened = WorkflowCheckpointStore::new(dir.path());
        assert_eq!(
            reopened
                .load_graph("run-1")
                .unwrap()
                .unwrap()
                .graph_revision,
            3
        );
        assert_eq!(
            reopened.load_graph("run-1").unwrap().unwrap().definition,
            v3
        );
        assert_eq!(
            reopened.load("run-1", "gate").unwrap().unwrap().artifact,
            json!({"ok": true})
        );
    }
}
