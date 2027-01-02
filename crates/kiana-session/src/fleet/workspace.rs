//! Workspace snapshots and file-version evidence for Fleet isolation and handoff.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use super::{AgentState, FleetError, HandoffSnapshot};

pub(super) fn handoff_snapshot(state: &AgentState) -> Result<HandoffSnapshot, FleetError> {
    let root = state
        .workspace
        .as_ref()
        .ok_or_else(|| FleetError::Invalid("handoff workspace is missing".into()))?
        .repo_root();
    let head = git(root, &["rev-parse", "--verify", "HEAD"])?;
    let worktree_head =
        String::from_utf8(head).map_err(|error| FleetError::Invalid(error.to_string()))?;
    // HEAD identifies unchanged files. Hash the working-tree delta separately.
    let tracked = git(
        root,
        &["diff", "--name-only", "--no-renames", "-z", "HEAD", "--"],
    )?;
    let untracked = git(root, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    // stamp compares the resolved file with this root, using the same Windows spelling.
    let canonical_root = root.canonicalize()?;
    let file_versions = tracked
        .split(|byte| *byte == 0)
        .chain(untracked.split(|byte| *byte == 0))
        .filter(|item| !item.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|item| stamp(&canonical_root, item))
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    Ok(HandoffSnapshot {
        predecessor: state.id,
        context: state.read.clone(),
        task: state.request.task.clone(),
        worktree_head: Some(worktree_head.trim().to_owned()),
        file_versions,
    })
}

fn stamp(root: &Path, bytes: &[u8]) -> Result<(String, String), FleetError> {
    let relative = git_path(bytes)?;
    let path = root.join(&relative);
    let digest = match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "missing".to_owned(),
        Err(error) => return Err(error.into()),
        Ok(meta) if meta.is_symlink() => {
            let target = fs::read_link(&path)?;
            format!(
                "link:{}",
                hex::encode(Sha256::digest(target.as_os_str().as_encoded_bytes()))
            )
        }
        Ok(meta) if meta.is_file() => {
            let resolved = path.canonicalize()?;
            if !resolved.starts_with(root) {
                return Err(FleetError::Permission(
                    "file version resolves outside worktree".into(),
                ));
            }
            let mut file = File::open(resolved)?;
            let mut hash = Sha256::new();
            let mut chunk = [0; 16 * 1024];
            loop {
                let read = file.read(&mut chunk)?;
                if read == 0 {
                    break;
                }
                hash.update(&chunk[..read]);
            }
            format!("sha256:{}", hex::encode(hash.finalize()))
        }
        Ok(_) => "directory-or-special".to_owned(),
    };
    // Keep non-UTF-8 Git path bytes distinct from both each other and UTF-8 paths.
    let key = match std::str::from_utf8(bytes) {
        Ok(path) if !path.starts_with("%") => path.to_owned(),
        _ => format!("%{}", hex::encode(bytes)),
    };
    Ok((key, digest))
}

#[cfg(unix)]
fn git_path(bytes: &[u8]) -> Result<PathBuf, FleetError> {
    use std::os::unix::ffi::OsStrExt;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn git_path(bytes: &[u8]) -> Result<PathBuf, FleetError> {
    let path =
        std::str::from_utf8(bytes).map_err(|error| FleetError::Invalid(error.to_string()))?;
    Ok(PathBuf::from(path))
}

#[expect(
    clippy::disallowed_methods,
    reason = "fleet git 子进程需保留参数、工作目录与输出语义"
)]
fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, FleetError> {
    let output = Command::new("git").current_dir(root).args(args).output()?;
    if !output.status.success() {
        return Err(FleetError::Invalid(format!(
            "cannot snapshot worktree using git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}
