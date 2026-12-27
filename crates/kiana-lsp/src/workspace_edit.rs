//! Preview and apply the existing-file text operations in an LSP WorkspaceEdit.

mod filesystem;
mod text_edit;

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::Deserialize;
use serde_json::Value;
use url::Url;

use self::filesystem::{Directory, FileStamp, Snapshot, Target, TemporaryFile};
use self::text_edit::{TextEdit, edit_text};
use crate::normalize::Position;

static APPLY_LOCK: Mutex<()> = Mutex::new(());

/// An invalid, unsupported, stale, or unreadable workspace edit.
#[derive(Debug, thiserror::Error)]
pub enum WorkspaceEditError {
    /// 工作区编辑的 JSON 结构不合法。
    #[error("Invalid WorkspaceEdit: {0}")]
    InvalidEdit(#[from] serde_json::Error),
    /// 编辑里含不支持的文件操作。
    #[error("WorkspaceEdit file operation {0:?} is unsupported")]
    UnsupportedOperation(String),
    /// 编辑的目标不是工作区内的本地文件。
    #[error("WorkspaceEdit target must be a local file within the workspace: {0}")]
    InvalidTarget(String),
    /// 编辑里的位置无法表示为 UTF-16 位置。
    #[error("Invalid UTF-16 position {position:?} in {path:?}")]
    InvalidPosition {
        /// 位置非法的文件路径。
        path: PathBuf,
        /// 无法在文档里表示的 UTF-16 位置。
        position: Position,
    },
    /// 同一文件里的编辑范围重叠或颠倒。
    #[error("WorkspaceEdit has overlapping or reversed ranges in {0:?}")]
    ConflictingRanges(PathBuf),
    /// 同一个文件被不同 URI 指向。
    #[error("WorkspaceEdit addresses the same file through different URIs: {0:?}")]
    AliasedTarget(PathBuf),
    /// 文档版本与编辑假定的版本不一致。
    #[error(
        "WorkspaceEdit version for {path:?} is {expected}, but current document version is {actual:?}"
    )]
    StaleVersion {
        /// 文档版本不匹配的文件路径。
        path: PathBuf,
        /// 工作区编辑假定的文档版本号。
        expected: i32,
        /// 当前文档版本号；文档未打开时为 `None`。
        actual: Option<i32>,
    },
    /// 预览之后目标文件又被改动了。
    #[error("WorkspaceEdit target changed since preview: {0:?}")]
    Changed(PathBuf),
    /// 应用编辑时发生 I/O 失败。
    #[error("Could not {operation} at {path:?}: {source}")]
    Io {
        /// 失败的文件操作名（如 `write`），用于拼错误消息。
        operation: &'static str,
        /// 操作失败的文件路径。
        path: PathBuf,
        /// 底层 I/O 错误。
        #[source]
        source: io::Error,
    },
    /// 回滚失败：原始错误之外还列出了失败的操作。
    #[error("{cause}; rollback also failed: {failures:?}")]
    Rollback {
        /// 引发回滚的原始错误。
        #[source]
        cause: Box<WorkspaceEditError>,
        /// 回滚过程中再次失败的操作。
        failures: Vec<WorkspaceEditError>,
    },
}

fn io_error<'a>(
    operation: &'static str,
    path: &'a Path,
) -> impl FnOnce(io::Error) -> WorkspaceEditError + 'a {
    move |source| WorkspaceEditError::Io {
        operation,
        path: path.to_owned(),
        source,
    }
}

/// One file in an unapplied edit. The original and proposed text can be diffed before applying.
#[derive(Debug)]
pub struct WorkspaceFileEdit {
    path: PathBuf,
    relative: PathBuf,
    uri: Url,
    version: Option<i32>,
    stamp: FileStamp,
    before: String,
    after: String,
}

impl WorkspaceFileEdit {
    /// Returns the resolved filesystem path edited by this operation.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the document URI supplied by the language server.
    pub fn uri(&self) -> &Url {
        &self.uri
    }

    /// Returns the document version constraint supplied with the edit, if any.
    pub fn version(&self) -> Option<i32> {
        self.version
    }

    /// Returns the original text used to validate the edit.
    pub fn before(&self) -> &str {
        &self.before
    }

    /// Returns the text produced by applying the planned edits.
    pub fn after(&self) -> &str {
        &self.after
    }

    fn check_version(
        &self,
        document_version: &mut impl FnMut(&Url) -> Option<i32>,
    ) -> Result<(), WorkspaceEditError> {
        check_version(&self.path, &self.uri, self.version, document_version)
    }
}

/// A preview tied to the file contents and identity seen when it was built.
#[derive(Debug)]
pub struct WorkspaceEditPlan {
    root: PathBuf,
    files: Vec<WorkspaceFileEdit>,
}

impl WorkspaceEditPlan {
    /// Plans an edit containing unversioned text operations.
    pub fn new(root: &Path, edit: &Value) -> Result<Self, WorkspaceEditError> {
        Self::with_document_versions(root, edit, |_| None)
    }

    /// Plans an edit and verifies each numeric version against the synced document.
    /// A callback returning `None` indicates that the version is unknown.
    pub fn with_document_versions(
        root: &Path,
        edit: &Value,
        mut document_version: impl FnMut(&Url) -> Option<i32>,
    ) -> Result<Self, WorkspaceEditError> {
        let address = std::path::absolute(root).map_err(io_error("resolve workspace", root))?;
        let root = address
            .canonicalize()
            .map_err(io_error("resolve workspace", &address))?;
        let canonical_address = Url::from_file_path(&root)
            .and_then(|uri| uri.to_file_path())
            .unwrap_or_else(|()| root.clone());
        let directory = Directory::open(&root).map_err(io_error("open workspace", &root))?;
        let mut files: Vec<WorkspaceFileEdit> = Vec::new();
        let mut indices = HashMap::new();
        let mut identities = HashMap::new();

        for change in changes(edit)? {
            let (uri, relative) = resolve_uri(&change.uri, [&address, &canonical_address, &root])?;
            let path = root.join(&relative);
            check_version(&path, &uri, change.version, &mut document_version)?;

            if let Some(&index) = indices.get(&path) {
                let file: &mut WorkspaceFileEdit = &mut files[index];
                if file.uri != uri {
                    return Err(WorkspaceEditError::AliasedTarget(path));
                }
                file.version = file.version.or(change.version);
                file.after = edit_text(&file.after, &path, &change.edits)?;
                continue;
            }

            let target = directory
                .target(&relative)
                .map_err(io_error("open edit target", &path))?;
            let snapshot = target
                .snapshot()
                .map_err(io_error("read edit target", &path))?;
            if identities.insert(snapshot.identity, path.clone()).is_some() {
                return Err(WorkspaceEditError::AliasedTarget(path));
            }
            let after = edit_text(&snapshot.contents, &path, &change.edits)?;
            indices.insert(path.clone(), files.len());
            files.push(WorkspaceFileEdit {
                path,
                relative,
                uri,
                version: change.version,
                stamp: snapshot.stamp,
                before: snapshot.contents,
                after,
            });
        }

        files.retain(|file| file.before != file.after);
        Ok(Self { root, files })
    }

    /// Returns the canonical workspace boundary used to plan the edit.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the ordered per-file changes without writing them to disk.
    pub fn preview(&self) -> &[WorkspaceFileEdit] {
        &self.files
    }

    /// Applies a preview containing unversioned edits.
    pub fn apply(&self) -> Result<(), WorkspaceEditError> {
        self.apply_with_document_versions(|_| None)
    }

    /// Revalidates the preview, stages replacements beside the edited files, then
    /// publishes each one atomically. A failure rolls back the files already
    /// published without overwriting subsequent external changes.
    ///
    /// Multiple files cannot be swapped in a single filesystem operation, so a
    /// reader may see an intermediate state while publishing or rolling back.
    pub fn apply_with_document_versions(
        &self,
        mut document_version: impl FnMut(&Url) -> Option<i32>,
    ) -> Result<(), WorkspaceEditError> {
        let _apply = APPLY_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let directory =
            Directory::open(&self.root).map_err(io_error("open workspace", &self.root))?;
        for file in &self.files {
            file.check_version(&mut document_version)?;
        }
        let mut staged = self.stage(&directory)?;
        for file in &self.files {
            file.check_version(&mut document_version)?;
        }
        commit(&directory, &mut staged)
    }

    fn stage<'a>(
        &'a self,
        directory: &Directory,
    ) -> Result<Vec<StagedEdit<'a>>, WorkspaceEditError> {
        self.files
            .iter()
            .map(|edit| StagedEdit::new(directory, edit))
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceEdit {
    changes: Option<BTreeMap<String, Vec<TextEdit>>>,
    document_changes: Option<Vec<TextDocumentEdit>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TextDocumentEdit {
    ResourceOperation {
        kind: String,
    },
    Text {
        #[serde(rename = "textDocument")]
        text_document: Document,
        edits: Vec<TextEdit>,
    },
}

#[derive(Deserialize)]
struct Document {
    uri: String,
    version: Option<i32>,
}

struct Change {
    uri: String,
    version: Option<i32>,
    edits: Vec<TextEdit>,
}

fn changes(edit: &Value) -> Result<Vec<Change>, WorkspaceEditError> {
    let edit = WorkspaceEdit::deserialize(edit)?;
    if let Some(document_changes) = edit.document_changes {
        return document_changes
            .into_iter()
            .map(|edit| match edit {
                TextDocumentEdit::ResourceOperation { kind } => {
                    Err(WorkspaceEditError::UnsupportedOperation(kind))
                }
                TextDocumentEdit::Text {
                    text_document,
                    edits,
                } => Ok(Change {
                    uri: text_document.uri,
                    version: text_document.version,
                    edits,
                }),
            })
            .collect();
    }
    Ok(edit
        .changes
        .into_iter()
        .flatten()
        .map(|(uri, edits)| Change {
            uri,
            version: None,
            edits,
        })
        .collect())
}

fn resolve_uri(uri: &str, roots: [&Path; 3]) -> Result<(Url, PathBuf), WorkspaceEditError> {
    let invalid = || WorkspaceEditError::InvalidTarget(uri.to_owned());
    let parsed = Url::parse(uri).map_err(|_| invalid())?;
    if parsed.scheme() != "file"
        || parsed.host().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(invalid());
    }
    let path = parsed.to_file_path().map_err(|()| invalid())?;
    let relative = roots
        .iter()
        .find_map(|root| path.strip_prefix(root).ok())
        .ok_or_else(invalid)?;
    if relative.as_os_str().is_empty()
        || !relative.components().all(|part| match part {
            Component::Normal(name) => filesystem::valid_name(name),
            _ => false,
        })
    {
        return Err(invalid());
    }
    Ok((parsed, relative.to_owned()))
}

fn check_version(
    path: &Path,
    uri: &Url,
    version: Option<i32>,
    document_version: &mut impl FnMut(&Url) -> Option<i32>,
) -> Result<(), WorkspaceEditError> {
    if let Some(expected) = version {
        let actual = document_version(uri);
        if actual != Some(expected) {
            return Err(WorkspaceEditError::StaleVersion {
                path: path.to_owned(),
                expected,
                actual,
            });
        }
    }
    Ok(())
}

struct StagedEdit<'a> {
    edit: &'a WorkspaceFileEdit,
    target: Target,
    replacement: TemporaryFile,
    backup: TemporaryFile,
    published_stamp: FileStamp,
}

impl<'a> StagedEdit<'a> {
    fn new(directory: &Directory, edit: &'a WorkspaceFileEdit) -> Result<Self, WorkspaceEditError> {
        let target = directory
            .target(&edit.relative)
            .map_err(io_error("open edit target", &edit.path))?;
        let snapshot = target
            .snapshot()
            .map_err(io_error("recheck edit target", &edit.path))?;
        verify_snapshot(edit, &snapshot)?;
        let (replacement, published_stamp) = target
            .stage(edit.after.as_bytes(), snapshot.permissions.clone(), None)
            .map_err(io_error("stage replacement", &edit.path))?;
        let (backup, _) = target
            .stage(
                edit.before.as_bytes(),
                snapshot.permissions,
                snapshot.stamp.modified,
            )
            .map_err(io_error("stage rollback", &edit.path))?;
        Ok(Self {
            edit,
            target,
            replacement,
            backup,
            published_stamp,
        })
    }

    fn publish(&mut self, directory: &Directory) -> Result<(), WorkspaceEditError> {
        let snapshot = self.recheck(directory)?;
        verify_snapshot(self.edit, &snapshot)?;
        self.replacement
            .publish(&self.target)
            .map_err(io_error("publish replacement", &self.edit.path))
    }

    fn rollback(&mut self, directory: &Directory) -> Result<(), WorkspaceEditError> {
        let snapshot = self.recheck(directory)?;
        if snapshot.stamp != self.published_stamp || snapshot.contents != self.edit.after {
            return Err(WorkspaceEditError::Changed(self.edit.path.clone()));
        }
        self.backup
            .publish(&self.target)
            .map_err(io_error("restore original text", &self.edit.path))
    }

    fn recheck(&self, directory: &Directory) -> Result<Snapshot, WorkspaceEditError> {
        let target = directory
            .target(&self.edit.relative)
            .map_err(io_error("revalidate edit path", &self.edit.path))?;
        if !self
            .target
            .same_parent(&target)
            .map_err(io_error("revalidate edit directory", &self.edit.path))?
        {
            return Err(WorkspaceEditError::Changed(self.edit.path.clone()));
        }
        target
            .snapshot()
            .map_err(io_error("recheck edit target", &self.edit.path))
    }
}

fn verify_snapshot(
    edit: &WorkspaceFileEdit,
    snapshot: &Snapshot,
) -> Result<(), WorkspaceEditError> {
    if snapshot.stamp != edit.stamp || snapshot.contents != edit.before {
        return Err(WorkspaceEditError::Changed(edit.path.clone()));
    }
    Ok(())
}

fn commit(directory: &Directory, staged: &mut [StagedEdit<'_>]) -> Result<(), WorkspaceEditError> {
    for index in 0..staged.len() {
        if let Err(cause) = staged[index].publish(directory) {
            let failures = staged[..index]
                .iter_mut()
                .rev()
                .filter_map(|edit| edit.rollback(directory).err())
                .collect::<Vec<_>>();
            if failures.is_empty() {
                return Err(cause);
            }
            return Err(WorkspaceEditError::Rollback {
                cause: Box::new(cause),
                failures,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
