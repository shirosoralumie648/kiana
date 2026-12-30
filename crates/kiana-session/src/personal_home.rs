//! One local Personal PM per profile, even with concurrent project opens.
//!
//! A project Work session is scoped to one execution directory. This profile
//! lives beside those sessions and gives clients a durable Personal PM identity
//! without sharing project transcripts.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_core::file_lock::FileLock;
use kiana_session_core::session_manager::{SessionManager, create_session_id};
use serde::{Deserialize, Serialize};

mod account;
pub use account::AccountDesk;
pub(crate) mod agenda;
pub use agenda::direct::{AgendaInputError, AgendaPreview, AgendaSubmission};
pub use agenda::{AgendaEdit, AgendaReminderNotice, AgendaReminderStatus};
pub(crate) mod memory;
pub mod portfolio;
mod preferences;
pub mod progress;
pub mod team;
pub use preferences::{
    HomePreferences, ReportPreferenceAnswer, ReportPreferencePrompt, ReportStyle,
    report_brief_completed, resolve_report_preference_prompt,
};
pub(crate) use preferences::{MAX_INBOX, apply_shared, change};

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

const PROFILE_FILE: &str = "profile.json";
const PROFILE_SCHEMA_VERSION: u32 = 1;
const MAX_PROFILE_BYTES: u64 = 8 * 1024;

/// Data-only identity. It contains no token, endpoint, project path or model.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PersonalPmIdentity {
    pub schema_version: u32,
    pub profile_id: String,
    pub created_at_ms: u64,
    #[serde(default)]
    pub preferences: HomePreferences,
}

/// A sibling of workspace journals, independent of the current project.
pub fn directory(root: &Path) -> PathBuf {
    root.join("personal-pm")
}

/// Read-only lookup. An ordinary Agent or a transient PM has no shared profile.
pub fn load(root: &Path) -> io::Result<Option<PersonalPmIdentity>> {
    if crate::provenance::is_ephemeral_env() {
        return Ok(None);
    }
    let dir = directory(root);
    match check_directory(&dir).and_then(|()| read_profile(&dir.join(PROFILE_FILE))) {
        Ok(profile) => Ok(Some(profile)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn check_directory(dir: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(dir)?;
    if !metadata.is_dir() {
        return Err(io::Error::other("Personal PM Home must be a directory"));
    }
    check_private(&metadata)
}

fn check_private(_metadata: &fs::Metadata) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid reads the effective uid without caller preconditions.
        if _metadata.uid() != unsafe { libc::geteuid() }
            || _metadata.mode() & 0o077 != 0
            || (_metadata.is_file() && _metadata.nlink() != 1)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Personal PM Home requires private ownership and permissions",
            ));
        }
    }
    Ok(())
}

/// Private management workspace. Its contents are separate from both the
/// identity file and workspace journals, even with a custom session root.
pub fn prepare_desk(root: &Path) -> io::Result<PathBuf> {
    if crate::provenance::is_ephemeral_env() {
        return Err(io::Error::other(
            "The Personal PM desk requires persistent storage.",
        ));
    }
    let desk = root.join("personal-workspace");
    private_directory(&desk)?;
    desk.canonicalize()
}

fn private_directory(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    check_directory(dir)
}

/// Only persistent Work startup can create a profile. Each workspace holds
/// its own writer lease, so the first profile write needs a separate lock.
pub(crate) fn prepare(root: &Path) -> io::Result<PersonalPmIdentity> {
    if crate::provenance::is_ephemeral_env() {
        return Err(io::Error::other(
            "Ephemeral sessions have no persistent Personal PM.",
        ));
    }
    let dir = directory(root);
    private_directory(&dir)?;
    let path = dir.join(PROFILE_FILE);
    let _lock = FileLock::acquire_with_timeout(dir.join("profile.lock"), Duration::from_secs(5))?;
    if let Some(profile) = load(root)? {
        return Ok(profile);
    }
    let profile = PersonalPmIdentity {
        schema_version: PROFILE_SCHEMA_VERSION,
        profile_id: create_session_id(),
        created_at_ms: timestamp(),
        preferences: HomePreferences::default(),
    };
    let bytes = private_json(&profile)?;
    write_atomic(&path, &bytes, AtomicWriteMode::Private)?;
    read_profile(&path)
}

fn private_json(value: &impl Serialize) -> io::Result<Vec<u8>> {
    let data = serde_json::to_value(value).map_err(io::Error::other)?;
    Ok(kiana_json::stringify_native(&data).into_bytes())
}

fn private_reader(path: &Path, max_bytes: u64) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("Expected a regular PM data file"));
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    check_private(&metadata)?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Personal PM PM data file",
        ));
    }
    Ok(file)
}

fn private_bytes(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let file = private_reader(path, max_bytes)?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Oversized Personal PM profile",
        ));
    }
    Ok(bytes)
}

fn read_profile(path: &Path) -> io::Result<PersonalPmIdentity> {
    let bytes = private_bytes(path, MAX_PROFILE_BYTES)?;
    let profile: PersonalPmIdentity = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if profile.schema_version != PROFILE_SCHEMA_VERSION
        || profile.created_at_ms == 0
        || !profile.preferences.valid()
        || uuid::Uuid::parse_str(&profile.profile_id).is_err()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Personal PM profile identity",
        ));
    }
    Ok(profile)
}

/// Only a canonical, owned Work journal can read its sibling profile.
pub(crate) fn session_root(manager: &SessionManager) -> Option<PathBuf> {
    if crate::provenance::is_ephemeral_env() {
        return None;
    }
    let path = Path::new(manager.get_session_file()?);
    let dir = path.parent()?;
    let root = dir.parent()?;
    if !matches!(root.file_name()?.to_str()?, ".kiana-work" | "http-daemon")
        || path.file_name()? != "session.jsonl"
        || dir != crate::workspace_home::directory(root, Path::new(manager.get_cwd())).ok()?
        || fs::read_to_string(dir.join("session-id")).ok()?.trim_end() != manager.get_session_id()
    {
        return None;
    }
    Some(root.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_never_creates_and_custom_profiles_are_isolated() {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::workspace_home::root(temp.path(), None);
        assert!(load(&root).unwrap().is_none());
        assert!(!root.exists());
        let first = prepare(&root).unwrap();
        assert_eq!(load(&root).unwrap(), Some(first.clone()));
        let other = crate::workspace_home::root(temp.path(), Some(temp.path()));
        assert_ne!(first.profile_id, prepare(&other).unwrap().profile_id);
    }

    #[test]
    fn simultaneous_first_use_in_different_workspaces_gets_one_identity() {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::workspace_home::root(temp.path(), None);
        let barrier = std::sync::Barrier::new(6);
        let ids = std::thread::scope(|scope| {
            let threads = (0..6)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        prepare(&root).unwrap().profile_id
                    })
                })
                .collect::<Vec<_>>();
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect::<std::collections::HashSet<_>>()
        });
        assert_eq!(ids.len(), 1);
    }

    #[test]
    fn corrupt_profile_is_never_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        prepare(root).unwrap();
        let path = directory(root).join(PROFILE_FILE);
        fs::write(&path, "{}").unwrap();
        assert!(prepare(root).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    #[cfg(unix)]
    #[test]
    fn unsafe_profile_is_rejected() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        prepare(root).unwrap();
        let path = directory(root).join(PROFILE_FILE);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load(root).is_err());
        fs::remove_file(&path).unwrap();
        symlink(root.join("missing"), &path).unwrap();
        assert!(prepare(root).is_err());
        assert!(path.is_symlink());
    }
}
