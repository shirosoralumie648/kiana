//! Git evidence is available only if every observation succeeds. Ignored files and
//! the contents behind symbolic links are deliberately outside the receipt scope.
use sha2::{Digest as _, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::process::Command;

use crate::integrations::git::process::{FIXED_ENV, SCRUBBED_ENV};

pub(crate) fn valid_revision(value: &str) -> bool {
    let Some(commit) = value.strip_prefix("git:") else {
        return false;
    };
    let commit = if let Some((hash, digest)) = commit.split_once("+dirty:") {
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        hash
    } else {
        commit.strip_suffix("+dirty").unwrap_or(commit)
    };
    matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

#[expect(
    clippy::disallowed_methods,
    reason = "receipt git 子进程需保留参数与输出解析语义"
)]
fn git(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    // A hook or an IDE may have selected an unrelated repository. Bind
    // every observation, including the index and object store, to cwd.
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .envs(FIXED_ENV.iter().copied());
    for var in SCRUBBED_ENV.iter().copied().chain([
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_GRAFT_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_REPLACE_REF_BASE",
        "GIT_PREFIX",
        "GIT_INTERNAL_SUPER_PREFIX",
        "GIT_SHALLOW_FILE",
    ]) {
        command.env_remove(var);
    }
    let out = command.output().ok()?;
    out.status.success().then_some(out.stdout)
}

fn state(root: &Path) -> Option<(String, Vec<u8>)> {
    let head = git(root, &["rev-parse", "--verify", "HEAD"])?;
    let commit = std::str::from_utf8(&head).ok()?.trim();
    let status = git(
        root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    (!commit.is_empty()).then(|| (commit.to_owned(), status))
}

/// Returns the checked-out commit and a digest of staged, unstaged and untracked
/// changes. Missing HEAD, failed reads or an unstable path list give no proof.
pub fn workspace_fingerprint(workdir: &Path) -> Option<String> {
    let toplevel = git(workdir, &["rev-parse", "--show-toplevel"])?;
    let root = decode_git_path(toplevel.strip_suffix(b"\n")?)?;
    if !workdir
        .canonicalize()
        .ok()?
        .starts_with(root.canonicalize().ok()?)
    {
        return None;
    }
    let (commit, status) = state(root)?;
    if status.is_empty() {
        return Some(format!("git:{commit}"));
    }
    let mut hash = Sha256::new();
    hash.update(b"kiana.workspace_dirty.v2\0");
    hash.update(&status);
    for mode in ["--cached", "HEAD"] {
        let changes = git(
            root,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--binary",
                mode,
                "--",
            ],
        )?;
        hash.update((changes.len() as u64).to_le_bytes());
        hash.update(changes);
    }
    let paths = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for raw in paths.split(|byte| *byte == 0).filter(|p| !p.is_empty()) {
        let path = root.join(decode_git_path(raw)?);
        hash.update(raw);
        hash.update(b"\0");
        hash_file(&path, &mut hash)?;
    }
    let (last_head, last_status) = state(root)?;
    if commit != last_head || status != last_status {
        return None;
    }
    Some(format!(
        "git:{commit}+dirty:{}",
        hex::encode(hash.finalize())
    ))
}

fn hash_file(path: &Path, hash: &mut Sha256) -> Option<()> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_symlink() {
        hash.update(b"link:");
        hash.update(fs::read_link(path).ok()?.as_os_str().as_encoded_bytes());
        hash.update(b"\0");
        return Some(());
    }
    if !meta.is_file() {
        return None;
    }
    hash.update(b"file:");
    hash.update(meta.len().to_le_bytes());
    let mut file = File::open(path).ok()?;
    let mut buf = [0_u8; 32 * 1024];
    let mut len = 0;
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        len += n as u64;
    }
    let end = fs::symlink_metadata(path).ok()?;
    (len == meta.len()
        && len == end.len()
        && end.is_file()
        && meta.modified().ok()? == end.modified().ok()?)
    .then_some(())
}

#[cfg(unix)]
fn decode_git_path(raw: &[u8]) -> Option<&Path> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;
    Some(Path::new(OsStr::from_bytes(raw)))
}

#[cfg(not(unix))]
fn decode_git_path(raw: &[u8]) -> Option<&Path> {
    std::str::from_utf8(raw).ok().map(Path::new)
}
