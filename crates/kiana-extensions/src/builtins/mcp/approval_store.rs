//! Private, versioned project MCP decisions. Fingerprint values must already be digests.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use kiana_config::atomic_file::{AtomicWriteMode, acquire_lock_sync_with_retry, write_atomic};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct StoredDecision {
    pub(super) approved: bool,
    pub(super) suppressed: bool,
    pub(super) changed_fields: Vec<String>,
}

pub(super) enum StoreChoice {
    Approve,
    Suppress,
    Revoke,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    version: u32,
    entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    project: String,
    name: String,
    fingerprint: BTreeMap<String, String>,
    choice: Choice,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Choice {
    Approved,
    Suppressed,
    Revoked,
}

pub(super) struct ApprovalStore {
    path: PathBuf,
    project: PathBuf,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn validate_fingerprint(fingerprint: &BTreeMap<String, String>) -> io::Result<()> {
    if fingerprint.is_empty()
        || fingerprint.iter().any(|(key, value)| {
            !matches!(
                key.as_str(),
                "type"
                    | "command"
                    | "args"
                    | "cwd"
                    | "url"
                    | "env"
                    | "headers"
                    | "oauth"
                    | "auth"
                    | "enabled"
                    | "exposure"
                    | "toolExposure"
                    | "writeContracts"
                    | "source"
                    | "other"
            ) || value.len() != 64
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    {
        return Err(invalid("invalid MCP approval fingerprint"));
    }
    Ok(())
}

impl ApprovalStore {
    pub(super) fn new(agent_dir: &Path, cwd: &Path) -> io::Result<Self> {
        let project = fs::canonicalize(cwd)?;
        let absolute_agent_dir = std::path::absolute(agent_dir)?;
        let agent_dir = absolute_agent_dir.as_path();
        let mut ancestor = agent_dir;
        while !ancestor.try_exists()? {
            ancestor = ancestor
                .parent()
                .ok_or_else(|| invalid("invalid agent directory"))?;
        }
        let canonical_ancestor = fs::canonicalize(ancestor)?;
        let suffix = agent_dir
            .strip_prefix(ancestor)
            .map_err(|_| invalid("invalid agent directory"))?;
        if suffix
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(invalid("invalid agent directory"));
        }
        let agent_dir = canonical_ancestor.join(suffix);
        if agent_dir.starts_with(&project) {
            return Err(invalid("MCP approvals must be stored outside the project"));
        }
        if project.to_str().is_none() {
            return Err(invalid("non-UTF-8 project path"));
        }
        Ok(Self {
            path: agent_dir.join("mcp-project-approvals.json"),
            project,
        })
    }

    pub(super) fn project(&self) -> &Path {
        &self.project
    }

    fn ensure_parent(&self) -> io::Result<()> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| invalid("missing agent directory"))?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        let mut ancestor = parent;
        while !ancestor.try_exists()? {
            ancestor = ancestor
                .parent()
                .ok_or_else(|| invalid("invalid agent directory"))?;
        }
        if fs::canonicalize(ancestor)? != ancestor {
            return Err(invalid("untrusted agent directory"));
        }
        builder.create(parent)?;
        if fs::canonicalize(parent)? != parent || parent.starts_with(&self.project) {
            return Err(invalid("untrusted agent directory"));
        }
        Ok(())
    }

    fn read(&self) -> io::Result<FileData> {
        let meta = match fs::symlink_metadata(&self.path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(FileData {
                    version: 1,
                    entries: Vec::new(),
                });
            }
            Err(error) => return Err(error),
        };
        if !meta.file_type().is_file() {
            return Err(invalid("MCP approval store is not a regular file"));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let mut contents = String::new();
        let mut file = options.open(&self.path)?;
        if !file.metadata()?.file_type().is_file() {
            return Err(invalid("MCP approval store is not a regular file"));
        }
        file.read_to_string(&mut contents)?;
        let value = kiana_json::js_parse::parse(&contents)
            .map_err(|_| invalid("invalid MCP approval JSON"))?;
        let data: FileData =
            serde_json::from_value(value).map_err(|_| invalid("invalid MCP approval data"))?;
        if data.version != 1 {
            return Err(invalid("unsupported MCP approval version"));
        }
        let mut keys = BTreeSet::new();
        for entry in &data.entries {
            validate_fingerprint(&entry.fingerprint)?;
            if !keys.insert((Path::new(&entry.project), &entry.name)) {
                return Err(invalid("duplicate MCP approval entry"));
            }
        }
        Ok(data)
    }

    pub(super) fn decision(
        &self,
        name: &str,
        fingerprint: &BTreeMap<String, String>,
    ) -> io::Result<StoredDecision> {
        validate_fingerprint(fingerprint)?;
        let parent = self
            .path
            .parent()
            .ok_or_else(|| invalid("missing agent directory"))?;
        if !parent.try_exists()? {
            return Ok(StoredDecision::default());
        }
        if fs::canonicalize(parent)? != parent {
            return Err(invalid("untrusted agent directory"));
        }
        // Writers publish a complete file by atomic replacement.
        let data = self.read()?;
        let Some(entry) = data
            .entries
            .iter()
            .find(|entry| Path::new(&entry.project) == self.project && entry.name == name)
        else {
            return Ok(StoredDecision::default());
        };
        if &entry.fingerprint == fingerprint {
            return Ok(StoredDecision {
                approved: matches!(entry.choice, Choice::Approved),
                suppressed: matches!(entry.choice, Choice::Suppressed),
                changed_fields: Vec::new(),
            });
        }
        let keys: BTreeSet<_> = entry.fingerprint.keys().chain(fingerprint.keys()).collect();
        let changed_fields = keys
            .into_iter()
            .filter(|key| entry.fingerprint.get(*key) != fingerprint.get(*key))
            .cloned()
            .collect();
        Ok(StoredDecision {
            changed_fields,
            ..StoredDecision::default()
        })
    }

    pub(super) fn record(
        &self,
        name: &str,
        fingerprint: &BTreeMap<String, String>,
        choice: StoreChoice,
    ) -> io::Result<()> {
        validate_fingerprint(fingerprint)?;
        self.ensure_parent()?;
        let _guard = acquire_lock_sync_with_retry(&self.path).map_err(io::Error::other)?;
        let mut data = self.read()?;
        let existing = data
            .entries
            .iter()
            .position(|entry| Path::new(&entry.project) == self.project && entry.name == name);
        if matches!(choice, StoreChoice::Revoke)
            && existing.is_none_or(|index| data.entries[index].fingerprint != *fingerprint)
        {
            return Ok(());
        }
        let choice = match choice {
            StoreChoice::Approve => Choice::Approved,
            StoreChoice::Suppress => Choice::Suppressed,
            StoreChoice::Revoke => Choice::Revoked,
        };
        let entry = Entry {
            project: self
                .project
                .to_str()
                .ok_or_else(|| invalid("non-UTF-8 project path"))?
                .to_owned(),
            name: name.to_owned(),
            fingerprint: fingerprint.clone(),
            choice,
        };
        if let Some(index) = existing {
            data.entries[index] = entry;
        } else {
            data.entries.push(entry);
        }
        let value = serde_json::to_value(&data).map_err(io::Error::other)?;
        write_atomic(
            &self.path,
            kiana_json::stringify_pretty(&value, 2).as_bytes(),
            AtomicWriteMode::Private,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fingerprint(digest: char) -> BTreeMap<String, String> {
        BTreeMap::from([("command".into(), digest.to_string().repeat(64))])
    }

    #[test]
    fn decisions_follow_project_name_and_fingerprint() {
        let agent = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let store = ApprovalStore::new(agent.path(), project.path()).unwrap();
        let second = ApprovalStore::new(agent.path(), other.path()).unwrap();
        let first = fingerprint('a');
        let changed = fingerprint('b');
        store
            .record("server", &first, StoreChoice::Approve)
            .unwrap();
        assert!(store.decision("server", &first).unwrap().approved);
        assert!(!store.decision("Server", &first).unwrap().approved);
        assert!(!second.decision("server", &first).unwrap().approved);
        assert_eq!(
            store.decision("server", &changed).unwrap().changed_fields,
            ["command"]
        );
        store
            .record("server", &changed, StoreChoice::Revoke)
            .unwrap();
        assert!(store.decision("server", &first).unwrap().approved);
        store.record("server", &first, StoreChoice::Revoke).unwrap();
        assert!(!store.decision("server", &first).unwrap().approved);
        assert_eq!(
            store.decision("server", &changed).unwrap().changed_fields,
            ["command"]
        );
        store
            .record("server", &changed, StoreChoice::Suppress)
            .unwrap();
        assert!(store.decision("server", &changed).unwrap().suppressed);
        assert!(!store.decision("server", &first).unwrap().suppressed);
    }

    #[test]
    fn fresh_agent_directory_is_created_only_on_record() {
        let root = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let agent = root.path().join("new-agent");
        let store = ApprovalStore::new(&agent, project.path()).unwrap();
        assert!(
            !store
                .decision("server", &fingerprint('a'))
                .unwrap()
                .approved
        );
        assert!(!agent.exists());
        store
            .record("server", &fingerprint('a'), StoreChoice::Approve)
            .unwrap();
        assert!(
            store
                .decision("server", &fingerprint('a'))
                .unwrap()
                .approved
        );
        assert!(ApprovalStore::new(&project.path().join("new-agent"), project.path()).is_err());
        assert!(!project.path().join("new-agent").exists());
        let relative = Path::new("relative-mcp-agent").join(root.path().file_name().unwrap());
        assert!(ApprovalStore::new(&relative, project.path()).is_ok());
    }

    #[test]
    fn rejects_unknown_version_and_plaintext_fingerprint() {
        let agent = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let store = ApprovalStore::new(agent.path(), project.path()).unwrap();
        let plaintext = BTreeMap::from([("command".into(), "secret".into())]);
        assert!(
            store
                .record("server", &plaintext, StoreChoice::Approve)
                .is_err()
        );
        fs::write(&store.path, r#"{"version":2,"entries":[]}"#).unwrap();
        assert!(store.decision("server", &fingerprint('a')).is_err());
        assert!(
            store
                .record("server", &fingerprint('a'), StoreChoice::Approve)
                .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_and_writes_private_file() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let agent = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let store = ApprovalStore::new(agent.path(), project.path()).unwrap();
        let target = agent.path().join("target");
        fs::write(&target, "secret").unwrap();
        symlink(&target, &store.path).unwrap();
        assert!(store.decision("server", &fingerprint('a')).is_err());
        assert!(
            store
                .record("server", &fingerprint('a'), StoreChoice::Approve)
                .is_err()
        );
        fs::remove_file(&store.path).unwrap();
        store
            .record("server", &fingerprint('a'), StoreChoice::Approve)
            .unwrap();
        assert_eq!(
            fs::metadata(&store.path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
