//! Commits selected files while preserving unrelated staged changes.

mod shield;

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::index::{IndexLock, entries, index_command, restore_entries};
use super::{
    IdeError, Repository, git_conflict, git_failed, git_input, git_output, object_id, output_line,
    wire_path, workspace_file,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::daemon::transport::ide) struct CommitRequest {
    message: String,
    files: Vec<String>,
    run_secret_shield: bool,
}

struct SelectedFile {
    path: String,
    repository_path: String,
    target: PathBuf,
}

struct Head {
    reference: String,
    sha: Option<String>,
    zero: String,
}

pub(in crate::daemon::transport::ide) fn commit(
    root: &Path,
    request: CommitRequest,
) -> Result<Value, IdeError> {
    if request.message.trim().is_empty()
        || request.message.contains('\0')
        || request.files.is_empty()
    {
        return Err(IdeError::invalid(
            "A Git commit requires a message and selected files",
        ));
    }
    if !request.run_secret_shield {
        return Err(IdeError::invalid(
            "Secret Shield is required for Git commits",
        ));
    }
    let repository = Repository::discover(root)?.ok_or_else(git_failed)?;
    let selected = selected_files(root, &repository, &request.files)?;
    let mut lock = IndexLock::acquire(&repository)?;
    prevent_operation_conflict(&repository)?;
    let head = Head::read(&repository)?;
    let current = lock.current()?;
    let changed = staged_paths(&repository, &current, &head)?;
    let changed: BTreeSet<_> = changed.split(|byte| *byte == 0).collect();
    let (staged, worktree): (Vec<_>, Vec<_>) = selected
        .iter()
        .partition(|file| changed.contains(file.repository_path.as_bytes()));
    shield::check_sources(&request.message, &selected, &worktree)?;
    let candidate = lock.candidate();
    if let Some(parent) = &head.sha {
        git_output(index_command(&repository, &candidate).args(["read-tree", parent]))?;
    }
    for file in staged {
        let entry = entries(&repository, &current, &file.repository_path)?;
        restore_entries(&repository, &candidate, &file.repository_path, &entry)?;
    }
    let worktree_paths: Vec<_> = worktree
        .iter()
        .map(|file| file.repository_path.as_str())
        .collect();
    if !worktree_paths.is_empty() {
        git_input(
            index_command(&repository, &candidate).args([
                "add",
                "-A",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ]),
            &nul_paths(&worktree_paths),
        )?;
    }
    let committed_entries = selected
        .iter()
        .map(|file| entries(&repository, &candidate, &file.repository_path))
        .collect::<Result<Vec<_>, _>>()?;
    shield::check_blobs(&repository, &selected, &committed_entries)?;
    let tree = git_output(index_command(&repository, &candidate).arg("write-tree"))?;
    let tree = output_line(&tree)?;
    if !object_id(tree) {
        return Err(git_failed());
    }
    verify_commit_paths(&repository, &head, tree, &selected)?;
    for (file, entry) in selected.iter().zip(&committed_entries) {
        if !changed.contains(file.repository_path.as_bytes()) {
            restore_entries(&repository, &current, &file.repository_path, entry)?;
        }
    }
    if !worktree.is_empty() {
        lock.prepare(&current)?;
    }
    let sha = write_commit(&repository, &head, tree, &request.message)?;
    head.update(&repository, &sha)?;
    if !worktree.is_empty()
        && let Err(error) = lock.install()
    {
        head.rollback(&repository, &sha)?;
        return Err(error);
    }
    Ok(json!({ "ok": true, "sha": sha }))
}

fn staged_paths(repository: &Repository, index: &Path, head: &Head) -> Result<Vec<u8>, IdeError> {
    if !index.is_file() {
        return Ok(Vec::new());
    }
    let mut command = index_command(repository, index);
    if let Some(parent) = &head.sha {
        git_output(command.args([
            "diff-index",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            parent,
            "--",
        ]))
    } else {
        git_output(command.args(["ls-files", "--cached", "-z"]))
    }
}

fn selected_files(
    root: &Path,
    repository: &Repository,
    paths: &[String],
) -> Result<Vec<SelectedFile>, IdeError> {
    let mut seen = BTreeSet::new();
    paths
        .iter()
        .map(|path| {
            let (relative, target) = workspace_file(root, path, true)?;
            let path = wire_path(&relative);
            if !seen.insert(path.clone()) {
                return Err(IdeError::invalid(
                    "The selected commit paths must be unique",
                ));
            }
            Ok(SelectedFile {
                path,
                repository_path: wire_path(&repository.prefix.join(relative)),
                target,
            })
        })
        .collect()
}

fn prevent_operation_conflict(repository: &Repository) -> Result<(), IdeError> {
    const STATES: [&str; 7] = [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "BISECT_START",
    ];
    let output = repository.run(&["rev-parse", "--absolute-git-dir"])?;
    let git_dir = Path::new(output_line(&output)?);
    for path in STATES {
        match git_dir.join(path).symlink_metadata() {
            Ok(_) => return Err(git_conflict("Another Git operation is in progress")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn nul_paths(paths: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for path in paths {
        bytes.extend_from_slice(path.as_bytes());
        bytes.push(0);
    }
    bytes
}

impl Head {
    fn read(repository: &Repository) -> Result<Self, IdeError> {
        let reference = repository.run(&["symbolic-ref", "--quiet", "HEAD"]).ok();
        let reference = reference
            .as_deref()
            .map(output_line)
            .transpose()?
            .unwrap_or("HEAD");
        let sha = repository.run(&["rev-parse", "--verify", "HEAD"]).ok();
        let sha = sha.as_deref().map(output_line).transpose()?;
        if sha.is_some_and(|sha| !object_id(sha)) || (sha.is_none() && reference == "HEAD") {
            return Err(git_failed());
        }
        let format = repository.run(&["rev-parse", "--show-object-format"])?;
        let zero = match output_line(&format)? {
            "sha1" => "0".repeat(40),
            "sha256" => "0".repeat(64),
            _ => return Err(git_failed()),
        };
        Ok(Self {
            reference: reference.to_owned(),
            sha: sha.map(str::to_owned),
            zero,
        })
    }

    fn update(&self, repository: &Repository, new_sha: &str) -> Result<(), IdeError> {
        let current = self.sha.as_ref().unwrap_or(&self.zero);
        git_output(repository.root_command().args([
            "update-ref",
            "--no-deref",
            "-m",
            "commit from Kiana IDE",
            &self.reference,
            new_sha,
            current,
        ]))
        .map_err(|_| git_conflict("Git HEAD changed before the commit could be published"))?;
        Ok(())
    }

    fn rollback(&self, repository: &Repository, new_sha: &str) -> Result<(), IdeError> {
        git_output(repository.root_command().args([
            "update-ref",
            "--no-deref",
            &self.reference,
            self.sha.as_ref().unwrap_or(&self.zero),
            new_sha,
        ]))?;
        Ok(())
    }
}

fn verify_commit_paths(
    repository: &Repository,
    head: &Head,
    tree: &str,
    paths: &[SelectedFile],
) -> Result<(), IdeError> {
    let mut command = repository.root_command();
    let changes = if let Some(parent) = &head.sha {
        git_output(command.args([
            "diff-tree",
            "-r",
            "--name-only",
            "-z",
            "--no-renames",
            parent,
            tree,
        ]))?
    } else {
        git_output(command.args(["ls-tree", "-r", "--name-only", "-z", tree]))?
    };
    if changes.is_empty() {
        return Err(git_conflict("The selected files have no changes to commit"));
    }
    if changes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .any(|path| {
            !paths
                .iter()
                .any(|selected| selected.repository_path.as_bytes() == path)
        })
    {
        return Err(git_conflict(
            "A selected commit path changed while the commit was prepared",
        ));
    }
    Ok(())
}

fn write_commit(
    repository: &Repository,
    head: &Head,
    tree: &str,
    message: &str,
) -> Result<String, IdeError> {
    let mut command = repository.root_command();
    command.args(["-c", "commit.gpgSign=false"]);
    for setting in ["user.name", "user.email"] {
        if let Some(identity) = global_identity(repository, setting) {
            command.args(["-c", &format!("{setting}={identity}")]);
        }
    }
    command.args(["commit-tree", tree]);
    if let Some(parent) = &head.sha {
        command.args(["-p", parent]);
    }
    let output = git_input(command.arg("-F").arg("-"), message.as_bytes())?;
    let sha = output_line(&output)?;
    if !object_id(sha) {
        return Err(git_failed());
    }
    Ok(sha.to_owned())
}

fn global_identity(repository: &Repository, setting: &str) -> Option<String> {
    if repository.run(&["config", "--get", setting]).is_ok() {
        return None;
    }
    let mut command = repository.root_command();
    command.env_remove("GIT_CONFIG_GLOBAL");
    for key in ["HOME", "USERPROFILE", "XDG_CONFIG_HOME"] {
        if let Some(path) = std::env::var_os(key).filter(|path| Path::new(path).is_absolute()) {
            command.env(key, path);
        }
    }
    // Only the identity lookup sees global Git configuration. The commit and
    // all workspace commands continue to use the hardened environment.
    let result = git_output(command.args(["config", "--global", "--get", setting])).ok()?;
    Some(output_line(&result).ok()?.to_owned())
}
