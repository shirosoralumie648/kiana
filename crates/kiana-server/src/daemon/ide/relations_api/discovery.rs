//! Bounded workspace file discovery that reports why scanning stopped.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::paths;

pub(super) const MAX_DISCOVERY_FILES: usize = 64;
pub(super) const MAX_DISCOVERY_DEPTH: usize = 6;
pub(super) const PEEK_BUDGET: usize = 256;

const SKIP_DISCOVERY_DIRS: &[&str] = &[
    ".git",
    ".kiana",
    "target",
    "targets",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "__pycache__",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum StopReason {
    FileLimit,
    DepthLimit,
    LookaheadIncomplete,
    Unreadable,
}

impl StopReason {
    pub(super) fn note(self) -> String {
        match self {
            Self::FileLimit => format!(
                "discovery_truncated reason=file_limit: reached {MAX_DISCOVERY_FILES}-file scan limit, remaining files were not checked"
            ),
            Self::DepthLimit => format!(
                "discovery_truncated reason=depth_limit: subdirectories deeper than depth {MAX_DISCOVERY_DEPTH} were not checked"
            ),
            Self::LookaheadIncomplete => {
                "discovery_incomplete reason=lookahead_incomplete: lookahead budget was exhausted before confirming whether uncollected files remain"
                    .to_owned()
            }
            Self::Unreadable => {
                "discovery_incomplete reason=unreadable: some directories could not be read during workspace scan"
                    .to_owned()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PeekOutcome {
    Found,
    ConfirmedEmpty,
    Truncated,
    Unreadable,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct DiscoveryOutcome {
    pub reasons: BTreeSet<StopReason>,
}

impl DiscoveryOutcome {
    pub(super) fn notes(&self) -> Vec<String> {
        if self.reasons.is_empty() {
            return Vec::new();
        }
        let mut notes = vec![
            "partial workspace scan: not all files were checked; symbol results may be incomplete"
                .to_owned(),
        ];
        notes.extend(self.reasons.iter().map(|reason| reason.note()));
        notes
    }
}

pub(super) fn discover_workspace_files(
    root: &Path,
    out: &mut BTreeSet<String>,
) -> DiscoveryOutcome {
    let mut outcome = DiscoveryOutcome::default();
    discover_dir(root, root, 0, out, &mut outcome);
    outcome
}

fn discover_dir(
    root: &Path,
    current: &Path,
    depth: usize,
    out: &mut BTreeSet<String>,
    outcome: &mut DiscoveryOutcome,
) {
    if depth > MAX_DISCOVERY_DEPTH {
        let mut budget = PEEK_BUDGET;
        // Lookahead past the depth cap looks for concrete uncollected files; hitting
        // the peek budget instead of confirming an empty chain still degrades.
        let peek = lookahead(root, current, out, &mut budget);
        record_lookahead(peek, StopReason::DepthLimit, outcome);
        return;
    }
    if out.len() >= MAX_DISCOVERY_FILES {
        record_file_limit_lookahead(root, current, out, outcome);
        return;
    }
    let Ok(read_dir) = fs::read_dir(current) else {
        outcome.reasons.insert(StopReason::Unreadable);
        return;
    };
    let mut entries: Vec<PathBuf> = read_dir
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        if out.len() >= MAX_DISCOVERY_FILES {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if meta.is_dir() {
            if SKIP_DISCOVERY_DIRS.contains(&name) {
                continue;
            }
            discover_dir(root, &path, depth + 1, out, outcome);
        } else if meta.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            // Include oversized candidates so refresh can explain the missing
            // symbols to both workspace and per-file callers without reading them.
            let wire = paths::wire_path(rel);
            if !wire.is_empty() {
                out.insert(wire);
            }
        }
    }
    if out.len() >= MAX_DISCOVERY_FILES {
        record_file_limit_lookahead(root, current, out, outcome);
    }
}

fn record_file_limit_lookahead(
    root: &Path,
    current: &Path,
    out: &BTreeSet<String>,
    outcome: &mut DiscoveryOutcome,
) {
    let mut budget = PEEK_BUDGET;
    let peek = lookahead(root, current, out, &mut budget);
    record_lookahead(peek, StopReason::FileLimit, outcome);
}

fn record_lookahead(peek: PeekOutcome, found_reason: StopReason, outcome: &mut DiscoveryOutcome) {
    match peek {
        PeekOutcome::Found => {
            outcome.reasons.insert(found_reason);
        }
        PeekOutcome::Truncated => {
            outcome.reasons.insert(StopReason::LookaheadIncomplete);
        }
        PeekOutcome::Unreadable => {
            outcome.reasons.insert(StopReason::Unreadable);
        }
        PeekOutcome::ConfirmedEmpty => {}
    }
}

/// Peeks at up to `budget` entries under `dir` for a file under `root` whose wire
/// path is not already in `out`. Returns `Found` as soon as such a file is found,
/// `ConfirmedEmpty` only when every non-skipped entry in the subtree was examined
/// and none matched, `Unreadable` when a directory in the subtree could not be
/// read, and `Truncated` when `budget` runs out before an unexamined entry or
/// subtree, so emptiness cannot be confirmed.
fn lookahead(root: &Path, dir: &Path, out: &BTreeSet<String>, budget: &mut usize) -> PeekOutcome {
    let Ok(read_dir) = fs::read_dir(dir) else {
        // An unopenable subtree may hide uncollected files, so emptiness cannot be
        // confirmed; report it as unreadable instead of treating it as clean.
        return PeekOutcome::Unreadable;
    };
    for entry in read_dir {
        let Ok(entry) = entry else {
            return PeekOutcome::Unreadable;
        };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if meta.is_dir() {
            if SKIP_DISCOVERY_DIRS.contains(&name) {
                continue;
            }
            if *budget == 0 {
                return PeekOutcome::Truncated;
            }
            *budget -= 1;
            match lookahead(root, &path, out, budget) {
                PeekOutcome::ConfirmedEmpty => {}
                found_or_cut => return found_or_cut,
            }
        } else if meta.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            if *budget == 0 {
                return PeekOutcome::Truncated;
            }
            *budget -= 1;
            let wire = paths::wire_path(rel);
            if !wire.is_empty() && !out.contains(&wire) {
                return PeekOutcome::Found;
            }
        }
    }
    PeekOutcome::ConfirmedEmpty
}
