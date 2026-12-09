use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::entry::{
    MemoryEntryDraft, MemoryStatus, MemoryType, content_digest, parse_fields, split_frontmatter,
};
use crate::error::{MemoryError, MemoryResult, io_error};
use crate::index::{INDEX_FORMAT_HEADER, INDEX_WARNING_PREFIX, IndexEntry, render_index};
use crate::redact::redact;
use crate::service::{MemoryService, WriteSource, now_millis};
use crate::store::{INDEX_FILE_NAME, SUMMARY_FILE_NAME, WriteBatch, WriteReport};
use crate::sync_layers::{MemoryLayer, is_portable_sync_text};

/// A source file that could not be imported, with a relative path and a reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryImportIssue {
    pub path: PathBuf,
    pub message: String,
}

/// Outcome of importing a Markdown memory directory into one layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryImportReport {
    /// Successful writes, including any redactions.
    pub write: Option<WriteReport>,
    /// Files with identical content already present in the destination.
    pub already_present: Vec<PathBuf>,
    /// Legacy files imported as references because they lack required reasoning fields.
    pub reclassified_as_reference: Vec<PathBuf>,
    pub skipped: Vec<MemoryImportIssue>,
}

/// Portable Markdown files keyed by relative paths, independent of local storage paths.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortableMemoryBundle {
    pub files: BTreeMap<PathBuf, String>,
    /// Topic IDs omitted because they were unsafe to share or no longer active.
    pub omitted: Vec<String>,
    /// Unreadable local topics excluded from the export, identified by relative path.
    pub unreadable: Vec<PathBuf>,
}

impl MemoryService {
    /// Import a Claude Code `memdir`, including standalone `MEMORY.md` text and topic files.
    /// Run valid additions through the normal write gate, budget and secret redaction.
    pub fn import_markdown_dir(&self, dir: impl AsRef<Path>) -> MemoryResult<MemoryImportReport> {
        self.ensure_writes()?;
        let dir = dir.as_ref();
        let metadata = fs::symlink_metadata(dir).map_err(|error| io_error(dir, error))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(MemoryError::InvalidArgument(
                "select a regular memory directory to import".into(),
            ));
        }

        let mut files = Vec::new();
        let mut report = MemoryImportReport::default();
        collect_markdown(dir, Path::new(""), &mut files, &mut report.skipped)?;
        files.sort_unstable();
        let mut plan = ImportPlan::new(self, report)?;
        let mut index = None;
        for path in files {
            match read_source_markdown(dir, &path, plan.limit) {
                Ok(markdown) if path == Path::new(INDEX_FILE_NAME) => index = Some(markdown),
                Ok(markdown) => match parse_markdown_topic(&path, &markdown) {
                    Ok((draft, reclassified)) => {
                        plan.add_topic(path, draft, reclassified)?;
                    }
                    Err(message) => plan.report.skipped.push(MemoryImportIssue {
                        path,
                        message: redact(&message),
                    }),
                },
                Err(message) => plan
                    .report
                    .skipped
                    .push(MemoryImportIssue { path, message }),
            }
        }
        if let Some(body) = index.and_then(|index| standalone_index_text(&index, &plan.topic_paths))
        {
            plan.add_topic(
                PathBuf::from(INDEX_FILE_NAME),
                MemoryEntryDraft::new(
                    "Imported MEMORY.md",
                    "Standalone notes from the imported memory index",
                    MemoryType::Reference,
                    body,
                ),
                false,
            )?;
        }
        if !plan.batch.is_empty() {
            plan.report.write = Some(self.apply(plan.batch, WriteSource::User)?);
        }
        Ok(plan.report)
    }

    /// Export active shareable memory as a Markdown index and separate topic files.
    pub fn export_portable_bundle(&self) -> MemoryResult<PortableMemoryBundle> {
        self.ensure_enabled()?;
        let store = self.store();
        if !matches!(
            store.layer(),
            MemoryLayer::UserGlobal | MemoryLayer::ProjectShared
        ) {
            return Err(MemoryError::PermissionDenied {
                reason: "only user and project memory can be exported as portable Markdown".into(),
            });
        }
        let (entries, unreadable) = store.inspect_entries()?;
        let mut bundle = PortableMemoryBundle {
            unreadable: unreadable
                .into_iter()
                .filter_map(|error| {
                    error
                        .path
                        .strip_prefix(&store.paths().root)
                        .ok()
                        .map(Path::to_owned)
                })
                .collect(),
            ..PortableMemoryBundle::default()
        };
        let now_ms = now_millis();
        let mut index = Vec::new();
        for entry in entries {
            let bytes = entry.to_file_bytes();
            let text = String::from_utf8(bytes).expect("memory Markdown is UTF-8");
            if store.entry_status_at(&entry, now_ms, None) != MemoryStatus::Fresh
                || !is_portable_sync_text(&text)
            {
                bundle.omitted.push(entry.id);
                continue;
            }
            bundle
                .files
                .insert(PathBuf::from(format!("topics/{}.md", entry.id)), text);
            index.push(IndexEntry {
                id: entry.id,
                name: entry.name,
                description: entry.description,
                mtype: Some(entry.mtype),
            });
        }
        let index = render_index(&index, 0, &store.config().limits);
        bundle
            .files
            .insert(PathBuf::from(INDEX_FILE_NAME), index.content);
        Ok(bundle)
    }
}

struct ImportPlan {
    report: MemoryImportReport,
    batch: WriteBatch,
    topic_paths: BTreeSet<PathBuf>,
    known: BTreeSet<String>,
    names: BTreeSet<String>,
    candidate_bytes: u64,
    limit: u64,
}

impl ImportPlan {
    fn new(service: &MemoryService, report: MemoryImportReport) -> MemoryResult<Self> {
        let revision = service.store_snapshot()?.revision;
        let (entries, _) = service.store().inspect_entries()?;
        let mut known = BTreeSet::new();
        let mut names = BTreeSet::new();
        for entry in entries {
            known.insert(import_key(&entry.to_draft()));
            if let Some(key) = entry.source_key {
                known.insert(key);
            }
            names.insert(entry.name.to_lowercase());
        }
        Ok(Self {
            report,
            batch: WriteBatch::new().expected(revision),
            topic_paths: BTreeSet::new(),
            known,
            names,
            candidate_bytes: 0,
            limit: service.store().config().limits.max_total_bytes,
        })
    }

    fn add_topic(
        &mut self,
        path: PathBuf,
        mut draft: MemoryEntryDraft,
        reclassified: bool,
    ) -> MemoryResult<()> {
        let key = import_key(&draft);
        if self.known.contains(&key) {
            self.topic_paths.insert(path.clone());
            self.report.already_present.push(path);
        } else if self.names.insert(redact(&draft.name).to_lowercase()) {
            self.candidate_bytes +=
                (draft.body.len() + draft.name.len() + draft.description.len()) as u64;
            if self.candidate_bytes > self.limit {
                return Err(MemoryError::BudgetExceeded {
                    used: self.candidate_bytes,
                    limit: self.limit,
                    extra: self.candidate_bytes - self.limit,
                });
            }
            self.known.insert(key.clone());
            self.topic_paths.insert(path.clone());
            if reclassified {
                self.report.reclassified_as_reference.push(path);
            }
            draft.source_key = Some(key);
            self.batch
                .operations
                .push(crate::store::WriteOperation::Add(draft));
        } else {
            self.report.skipped.push(MemoryImportIssue {
                path,
                message: "a different memory already uses this title".into(),
            });
        }
        Ok(())
    }
}

fn collect_markdown(
    root: &Path,
    relative: &Path,
    files: &mut Vec<PathBuf>,
    skipped: &mut Vec<MemoryImportIssue>,
) -> MemoryResult<()> {
    let dir = root.join(relative);
    let entries = fs::read_dir(&dir).map_err(|error| io_error(&dir, error))?;
    for item in entries {
        let item = item.map_err(|error| io_error(&dir, error))?;
        let name = item.file_name();
        let Some(text) = name.to_str() else { continue };
        if text.starts_with('.') || matches!(text, "state" | "node_modules" | SUMMARY_FILE_NAME) {
            continue;
        }
        let path = relative.join(&name);
        let file_type = item
            .file_type()
            .map_err(|error| io_error(item.path(), error))?;
        if file_type.is_dir() && !file_type.is_symlink() {
            collect_markdown(root, &path, files, skipped)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
        {
            if file_type.is_file() {
                files.push(path);
            } else {
                skipped.push(MemoryImportIssue {
                    path,
                    message: "expected a regular Markdown file".into(),
                });
            }
        }
    }
    Ok(())
}

fn read_source_markdown(root: &Path, relative: &Path, limit: u64) -> Result<String, String> {
    let path = root.join(relative);
    let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err("source is not a regular file within the destination byte limit".into());
    }
    let file = File::open(&path).map_err(|error| error.to_string())?;
    let mut body = String::new();
    file.take(limit.saturating_add(1))
        .read_to_string(&mut body)
        .map_err(|error| error.to_string())?;
    if body.len() as u64 > limit {
        return Err("source exceeds the destination byte limit".into());
    }
    Ok(body)
}

fn parse_markdown_topic(path: &Path, markdown: &str) -> Result<(MemoryEntryDraft, bool), String> {
    let markdown = markdown.trim_start_matches('\u{feff}');
    let (fields, body) = if markdown.lines().next() == Some("---") {
        let (frontmatter, body) = split_frontmatter(markdown)?;
        (parse_fields(&frontmatter)?, body)
    } else {
        (BTreeMap::new(), markdown.to_owned())
    };
    let heading = body.lines().find_map(|line| {
        let line = line.trim_start();
        line.strip_prefix('#')
            .map(|rest| rest.trim_start_matches('#').trim())
    });
    let name = fields
        .get("name")
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
        .or(heading.filter(|value| !value.is_empty()))
        .or_else(|| path.file_stem().and_then(|value| value.to_str()))
        .unwrap_or("Imported memory");
    let name = single_line(name, 120);
    let description = fields
        .get("description")
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            body.lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.starts_with('#'))
        })
        .unwrap_or(&name);
    let mtype = fields
        .get("type")
        .and_then(|value| MemoryType::parse(value))
        .unwrap_or(MemoryType::Reference);
    let mut draft = MemoryEntryDraft::new(name.clone(), single_line(description, 300), mtype, body);
    let reclassified = matches!(
        draft.validate(),
        Err(MemoryError::MissingField {
            field: "body.why" | "body.how_to_apply",
            ..
        })
    );
    if reclassified {
        draft.mtype = MemoryType::Reference;
    }
    draft
        .validate()
        .map_err(|error| redact(&error.to_string()))?;
    Ok((draft, reclassified))
}

fn single_line(text: &str, limit: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

fn import_key(draft: &MemoryEntryDraft) -> String {
    let mut key = format!("{}\n", draft.mtype.as_str());
    for field in [&draft.name, &draft.description, &draft.body] {
        let safe = redact(field);
        key.push_str(&format!("{}:{safe}", safe.len()));
    }
    format!("markdown-import:{}", content_digest(key.as_bytes()))
}

fn standalone_index_text(index: &str, topics: &BTreeSet<PathBuf>) -> Option<String> {
    let index = index.trim_start_matches('\u{feff}');
    let lines: Vec<_> = index
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            if trimmed == INDEX_FORMAT_HEADER
                || trimmed.starts_with("<!-- revision:")
                || trimmed.starts_with(INDEX_WARNING_PREFIX)
            {
                return false;
            }
            let target = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .and_then(|bullet| bullet.split_once("]("))
                .and_then(|(_, target)| target.split_once(')'));
            target.is_none_or(|(path, _)| !topics.contains(Path::new(path)))
        })
        .collect();
    lines
        .iter()
        .any(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .then(|| lines.join("\n"))
}
