//! 解析定时任务引用的会话上下文，在读取历史前限制来源数量和文件大小。

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use kiana_session_core::session_manager::{
    FileEntry, assert_valid_session_id, parse_session_entries,
};

use super::security_fs::{read_options, validate_directory, validate_file};

pub(super) const MAX_CONTEXT_SOURCES: usize = 8;
const MAX_SESSION_BYTES: u64 = 16 * 1024 * 1024;

pub(super) fn validate_context_sources(sources: &[String]) -> Result<(), String> {
    if sources.len() > MAX_CONTEXT_SOURCES {
        return Err(format!(
            "cron context_from supports at most {MAX_CONTEXT_SOURCES} sources"
        ));
    }
    sources
        .iter()
        .try_for_each(|source| validate_context_source(source))
}

fn validate_context_source(source: &str) -> Result<(), String> {
    if source.len() > 255 || assert_valid_session_id(session_id(source)).is_err() {
        return Err(format!(
            "cron context_from {source:?} must be a session ID or a .jsonl filename"
        ));
    }
    Ok(())
}

fn session_id(source: &str) -> &str {
    source.strip_suffix(".jsonl").unwrap_or(source)
}

pub(super) fn read_context_entries(root: &Path, source: &str) -> Result<Vec<FileEntry>, String> {
    validate_context_source(source)?;
    let result = find_context_entries(root, source)
        .map_err(|error| format!("cannot read cron context {source:?}: {error}"))?;
    result.ok_or_else(|| format!("cron context_from {source:?} is not a managed session"))
}

fn find_context_entries(root: &Path, source: &str) -> io::Result<Option<Vec<FileEntry>>> {
    let root = SessionDirectory::open_root(root)?;
    let explicit_file = source.ends_with(".jsonl");
    let mut found = root.find_context(source, explicit_file)?;

    // The session store puts workspace-specific ledgers one level beneath agent_dir/sessions.
    for entry in fs::read_dir(&root.path)? {
        let entry = entry?;
        let name = entry.file_name();
        if !name
            .to_str()
            .is_some_and(|name| name.starts_with("--") && name.ends_with("--"))
            || !entry.file_type()?.is_dir()
        {
            continue;
        }
        let directory = root.open_directory(&name)?;
        if let Some(entries) = directory.find_context(source, explicit_file)? {
            if found.is_some() {
                return Err(io::Error::other("session reference is ambiguous"));
            }
            found = Some(entries);
        }
    }
    Ok(found)
}

struct SessionDirectory {
    path: PathBuf,
    #[cfg(unix)]
    file: File,
}

impl SessionDirectory {
    fn open_root(path: &Path) -> io::Result<Self> {
        validate_directory(&fs::symlink_metadata(path)?)?;
        #[cfg(unix)]
        let file = {
            use std::os::unix::fs::OpenOptionsExt;

            let file = read_options()
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(path)?;
            validate_directory(&file.metadata()?)?;
            file
        };
        Ok(Self {
            path: path.to_path_buf(),
            #[cfg(unix)]
            file,
        })
    }

    fn open_directory(&self, name: &OsStr) -> io::Result<Self> {
        let path = self.path.join(name);
        #[cfg(unix)]
        let file = {
            let file = super::security_fs::open_child(&self.file, name, true)?;
            validate_directory(&file.metadata()?)?;
            file
        };
        #[cfg(not(unix))]
        validate_directory(&fs::symlink_metadata(&path)?)?;
        Ok(Self {
            path,
            #[cfg(unix)]
            file,
        })
    }

    fn find_context(
        &self,
        source: &str,
        explicit_file: bool,
    ) -> io::Result<Option<Vec<FileEntry>>> {
        if explicit_file {
            let name = OsStr::new(source);
            let file = match self.open_file(name) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
            return read_session(file, None).map(Some);
        }

        let direct = format!("{source}.jsonl");
        let timestamped = format!("_{direct}");
        let mut found = None;
        for entry in fs::read_dir(&self.path)? {
            let name = entry?.file_name();
            if !name
                .to_str()
                .is_some_and(|name| name == direct || name.ends_with(&timestamped))
            {
                continue;
            }
            let entries = read_session(self.open_file(&name)?, Some(source))?;
            if !entries.is_empty() {
                if found.is_some() {
                    return Err(io::Error::other("session ID is ambiguous"));
                }
                found = Some(entries);
            }
        }
        Ok(found)
    }

    fn open_file(&self, name: &OsStr) -> io::Result<File> {
        #[cfg(unix)]
        let file = super::security_fs::open_child(&self.file, name, false)?;
        #[cfg(not(unix))]
        let file = read_options().open(self.path.join(name))?;
        validate_file(&file.metadata()?)?;
        Ok(file)
    }
}

fn read_session(file: File, expected: Option<&str>) -> io::Result<Vec<FileEntry>> {
    let mut content = String::new();
    file.take(MAX_SESSION_BYTES + 1)
        .read_to_string(&mut content)?;
    if content.len() as u64 > MAX_SESSION_BYTES {
        return Err(io::Error::other(
            "session file exceeds the Cron context size limit",
        ));
    }
    let entries = parse_session_entries(&content);
    let id = entries
        .first()
        .and_then(FileEntry::as_header)
        .map(|header| header.id.as_str());
    let Some(id) = id.filter(|id| assert_valid_session_id(id).is_ok()) else {
        return Err(io::Error::other("invalid session header"));
    };
    if expected.is_some_and(|expected| expected != id) {
        return Ok(Vec::new());
    }
    Ok(entries)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextSourceStatus {
    Included,
    Empty,
    ReadFailed,
    NotSelected,
}

impl ContextSourceStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Included => "included",
            Self::Empty => "empty",
            Self::ReadFailed => "read_failed",
            Self::NotSelected => "not_selected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSourceReport {
    pub source: String,
    pub status: ContextSourceStatus,
    pub total_records: usize,
    pub selected_first: Option<usize>,
    pub selected_last: Option<usize>,
    pub complete_records: usize,
    pub incomplete_records: usize,
    pub omitted_by_count: usize,
    pub omitted_by_bytes: usize,
    pub selected_bytes: usize,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextReport {
    pub sources: Vec<ContextSourceReport>,
    pub material_complete: bool,
    pub budget_bytes: usize,
    /// 报告与正文合计占用。
    pub used_bytes: usize,
}

impl ContextReport {
    pub(crate) fn render(&self) -> String {
        let status = if self.material_complete {
            "complete"
        } else {
            "material_incomplete"
        };
        let mut rendered = format!(
            "cron-context status={status} material_complete={} sources={} budget_bytes={}\n",
            self.material_complete,
            self.sources.len(),
            self.budget_bytes
        );
        if !self.material_complete {
            rendered.push_str(
                "cron-context-material: 材料不全 (material incomplete). Some referenced session material is missing, truncated, or incomplete. You may still generate an ordinary summary, but do not describe missing material as \"no changes\" (不能把缺材料说成“没有变化”). To review history or choose a different range, run `kiana sessions list --all --json` to find session IDs, adjust the scheduled job's contextFrom, and rerun.\n",
            );
        }
        for (index, source) in self.sources.iter().enumerate() {
            let records = match (source.selected_first, source.selected_last) {
                (Some(first), Some(last)) => format!("{first}-{last}/{}", source.total_records),
                _ => format!("none/{}", source.total_records),
            };
            let reason = source
                .reason
                .as_deref()
                .map(|reason| format!(" reason={reason}"))
                .unwrap_or_default();
            rendered.push_str(&format!(
                "source[{index}] id={} status={} records={} complete={} incomplete={} omitted_by_count={} omitted_by_bytes={} bytes={}{reason}\n",
                source.source,
                source.status.as_str(),
                records,
                source.complete_records,
                source.incomplete_records,
                source.omitted_by_count,
                source.omitted_by_bytes,
                source.selected_bytes,
            ));
        }
        rendered
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LoadedContext {
    /// 结构化报告。
    pub report: ContextReport,
    pub report_text: String,
    pub body: String,
}

impl LoadedContext {
    pub(super) fn empty(budget_bytes: usize) -> Self {
        Self {
            report: ContextReport {
                sources: Vec::new(),
                material_complete: true,
                budget_bytes,
                used_bytes: 0,
            },
            report_text: String::new(),
            body: String::new(),
        }
    }

    pub(super) fn render(&self) -> String {
        if self.report_text.is_empty() {
            return self.body.clone();
        }
        if self.body.is_empty() {
            return self.report_text.clone();
        }
        let mut rendered = String::with_capacity(self.report_text.len() + self.body.len());
        rendered.push_str(&self.report_text);
        rendered.push_str(&self.body);
        rendered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_matching_managed_session_ids_and_filenames() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("--workspace--");
        fs::create_dir(&workspace).unwrap();
        let filename = "2026-01-01T01-00-00-000Z_session-1.jsonl";
        fs::write(
            workspace.join(filename),
            r#"{"type":"session","id":"session-1"}"#,
        )
        .unwrap();

        assert_eq!(
            read_context_entries(root.path(), "session-1")
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            read_context_entries(root.path(), filename).unwrap().len(),
            1
        );
        assert!(read_context_entries(root.path(), "missing").is_err());
        fs::write(workspace.join("fake.jsonl"), r#"{"key":"not a session"}"#).unwrap();
        assert!(read_context_entries(root.path(), "fake.jsonl").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_session_references_through_file_and_directory_symlinks() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let file = outside.path().join("sensitive.jsonl");
        fs::write(&file, r#"{"type":"session","id":"sensitive"}"#).unwrap();
        symlink(&file, root.path().join("sensitive.jsonl")).unwrap();
        assert!(read_context_entries(root.path(), "sensitive").is_err());

        fs::remove_file(root.path().join("sensitive.jsonl")).unwrap();
        symlink(outside.path(), root.path().join("--linked--")).unwrap();
        assert!(read_context_entries(root.path(), "sensitive.jsonl").is_err());
        assert!(read_context_entries(&root.path().join("--linked--"), "sensitive.jsonl").is_err());
    }
}
