//! Local changelog selections and the cached release API note.

use std::fs;
use std::io;
use std::path::Path;

use semver::Version;
use serde::Deserialize;
use serde_json::json;

use crate::changelog::LatestKianaRelease;
use crate::updates::write_json_atomically;

const CACHE_FILE: &str = "release-notes-cache.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNoteEntry {
    pub version: Version,
    pub date: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseNotesSource {
    Changelog,
    ApiNote,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseNotesSelection {
    Current,
    Latest,
    All,
    Version(Version),
    /// Versions strictly after `from`, up to and including `to` if supplied.
    Range {
        from: Version,
        to: Option<Version>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNotesQuery {
    pub selection: ReleaseNotesSelection,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReleaseNotesQueryError {
    #[error("expected all, latest, a version, --since VERSION, or FROM..TO")]
    InvalidArguments,
    #[error("invalid release version: {0}")]
    InvalidVersion(String),
    #[error("release notes range ends before it starts")]
    ReversedRange,
}

impl ReleaseNotesQuery {
    /// Parse the arguments following the command name.
    pub fn parse(args: &[&str]) -> Result<Self, ReleaseNotesQueryError> {
        let positionals: Vec<_> = args
            .iter()
            .copied()
            .filter(|arg| *arg != "--json")
            .collect();
        let selection = match positionals.as_slice() {
            [] => ReleaseNotesSelection::Current,
            ["all"] => ReleaseNotesSelection::All,
            ["latest"] => ReleaseNotesSelection::Latest,
            ["--since", from] => ReleaseNotesSelection::Range {
                from: query_version(from)?,
                to: None,
            },
            [value] if !value.starts_with('-') => {
                if let Some((from, to)) = value.split_once("..") {
                    let from = query_version(from)?;
                    let to = query_version(to)?;
                    if to.cmp_precedence(&from).is_lt() {
                        return Err(ReleaseNotesQueryError::ReversedRange);
                    }
                    ReleaseNotesSelection::Range { from, to: Some(to) }
                } else {
                    ReleaseNotesSelection::Version(query_version(value)?)
                }
            }
            _ => return Err(ReleaseNotesQueryError::InvalidArguments),
        };
        Ok(Self {
            selection,
            json: args.contains(&"--json"),
        })
    }

    pub fn render(&self, notes: &ReleaseNotes) -> String {
        if self.json {
            return notes.to_json();
        }
        if notes.entries.is_empty() {
            return match &self.selection {
                ReleaseNotesSelection::Version(version) => {
                    format!("No release notes found for {version}.")
                }
                ReleaseNotesSelection::Current if notes.source == ReleaseNotesSource::Changelog => {
                    format!("No release notes found for {}.", notes.current_version)
                }
                ReleaseNotesSelection::Range { .. } => {
                    "No release notes found in that range.".to_owned()
                }
                _ => "Release notes are unavailable.".to_owned(),
            };
        }
        notes
            .entries
            .iter()
            .map(|entry| {
                let mut section = format!("## {}", entry.version);
                if let Some(date) = &entry.date {
                    section.push_str(" - ");
                    section.push_str(date);
                }
                if !entry.body.is_empty() {
                    section.push_str("\n\n");
                    section.push_str(&entry.body);
                }
                section
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNotes {
    pub current_version: String,
    pub entries: Vec<ReleaseNoteEntry>,
    pub source: ReleaseNotesSource,
}

impl ReleaseNotes {
    /// Use the API note as a fallback when the local changelog has no release entries.
    pub fn read(
        changelog: &Path,
        current_version: &str,
        selection: &ReleaseNotesSelection,
        latest_release: Option<&LatestKianaRelease>,
    ) -> Self {
        let mut entries = fs::read_to_string(changelog)
            .map(|markdown| parse_release_notes(&markdown))
            .unwrap_or_default();
        let source = if entries.is_empty() {
            if let Some(release) = latest_release
                && let Some(version) = parse_version(&release.version)
                && let Some(body) = release
                    .note
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                entries.push(ReleaseNoteEntry {
                    version,
                    date: None,
                    body: body.to_owned(),
                });
                ReleaseNotesSource::ApiNote
            } else {
                ReleaseNotesSource::Unavailable
            }
        } else {
            ReleaseNotesSource::Changelog
        };

        let current = parse_version(current_version);
        entries.sort_by(|left, right| left.version.cmp_precedence(&right.version));
        match selection {
            ReleaseNotesSelection::Current if source == ReleaseNotesSource::ApiNote => {}
            ReleaseNotesSelection::Current => {
                entries.retain(|entry| {
                    current
                        .as_ref()
                        .is_some_and(|version| entry.version.cmp_precedence(version).is_eq())
                });
            }
            ReleaseNotesSelection::Latest => {
                entries = entries.pop().into_iter().collect();
            }
            ReleaseNotesSelection::All => {}
            ReleaseNotesSelection::Version(version) => {
                entries.retain(|entry| entry.version.cmp_precedence(version).is_eq());
            }
            ReleaseNotesSelection::Range { from, to } => {
                entries.retain(|entry| {
                    entry.version.cmp_precedence(from).is_gt()
                        && to
                            .as_ref()
                            .is_none_or(|to| !entry.version.cmp_precedence(to).is_gt())
                });
            }
        }
        Self {
            current_version: current_version.to_owned(),
            entries,
            source,
        }
    }

    pub fn to_json(&self) -> String {
        let entries: Vec<_> = self
            .entries
            .iter()
            .map(|entry| {
                json!({
                    "version": entry.version.to_string(),
                    "date": entry.date,
                    "body": entry.body,
                })
            })
            .collect();
        let source = match self.source {
            ReleaseNotesSource::Changelog => "changelog",
            ReleaseNotesSource::ApiNote => "api_note",
            ReleaseNotesSource::Unavailable => "unavailable",
        };
        kiana_json::js_object::stringify(&json!({
            "currentVersion": self.current_version,
            "entries": entries,
            "source": source,
        }))
    }
}

/// Parse level-two release headings, preserving Markdown in each entry body.
pub fn parse_release_notes(markdown: &str) -> Vec<ReleaseNoteEntry> {
    let mut entries = Vec::new();
    let mut current = None;
    let mut fence: Option<(char, usize)> = None;
    for line in markdown.trim_start_matches('\u{feff}').lines() {
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if indent <= 3
            && let Some(marker @ ('`' | '~')) = trimmed.chars().next()
        {
            let length = trimmed.chars().take_while(|&ch| ch == marker).count();
            match fence {
                None if length >= 3 => fence = Some((marker, length)),
                Some((open, width))
                    if open == marker && length >= width && trimmed[length..].trim().is_empty() =>
                {
                    fence = None;
                }
                _ => {}
            }
        }
        if fence.is_none()
            && indent <= 3
            && let Some(heading) = trimmed
                .strip_prefix("##")
                .filter(|rest| rest.starts_with([' ', '\t']))
        {
            finish_entry(&mut entries, current.take());
            current = parse_heading(heading.trim());
        } else if let Some(entry) = current.as_mut() {
            entry.body.push_str(line);
            entry.body.push('\n');
        }
    }
    finish_entry(&mut entries, current);
    entries
}

fn finish_entry(entries: &mut Vec<ReleaseNoteEntry>, entry: Option<ReleaseNoteEntry>) {
    if let Some(mut entry) = entry {
        entry.body = entry.body.trim().to_owned();
        entries.push(entry);
    }
}

fn parse_heading(heading: &str) -> Option<ReleaseNoteEntry> {
    let (version, tail) = if let Some(bracketed) = heading.strip_prefix('[') {
        bracketed.split_once(']')?
    } else {
        heading
            .split_once(char::is_whitespace)
            .unwrap_or((heading, ""))
    };
    let tail = tail.trim_start_matches(|ch: char| ch.is_whitespace() || matches!(ch, '-' | '('));
    let date = tail
        .split_whitespace()
        .next()
        .map(|token| token.trim_end_matches(')'))
        .filter(|date| {
            date.len() == 10 && chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok()
        });
    Some(ReleaseNoteEntry {
        version: parse_version(version)?,
        date: date.map(str::to_owned),
        body: String::new(),
    })
}

fn parse_version(version: &str) -> Option<Version> {
    Version::parse(version.strip_prefix('v').unwrap_or(version)).ok()
}

fn query_version(version: &str) -> Result<Version, ReleaseNotesQueryError> {
    parse_version(version).ok_or_else(|| ReleaseNotesQueryError::InvalidVersion(version.to_owned()))
}

/// The last persisted API release, available without a network request.
pub fn read_cached_release(agent_dir: &Path) -> Option<LatestKianaRelease> {
    load_cached_release(agent_dir).map(|cached| cached.release)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedRelease {
    pub checked_at_ms: u64,
    pub release: LatestKianaRelease,
}

pub(crate) fn load_cached_release(agent_dir: &Path) -> Option<CachedRelease> {
    let data = fs::read(agent_dir.join(CACHE_FILE)).ok()?;
    serde_json::from_slice(&data).ok()
}

pub(crate) fn save_cached_release(
    agent_dir: &Path,
    release: &LatestKianaRelease,
    checked_at_ms: u64,
) -> io::Result<()> {
    write_json_atomically(
        agent_dir,
        CACHE_FILE,
        &json!({
            "checkedAtMs": checked_at_ms,
            "release": release,
        }),
    )
}
