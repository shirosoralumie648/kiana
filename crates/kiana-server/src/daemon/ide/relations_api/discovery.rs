//! Bounded workspace file discovery that reports why scanning stopped.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::paths;

pub(super) const MAX_DISCOVERY_FILES: usize = 64;
pub(super) const MAX_DISCOVERY_DEPTH: usize = 6;
const PEEK_BUDGET: usize = 256;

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
            Self::Unreadable => {
                "discovery_incomplete reason=unreadable: some directories could not be read during workspace scan"
                    .to_owned()
            }
        }
    }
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
        if has_uncollected_file(root, current, depth, out, &mut budget, false) {
            outcome.reasons.insert(StopReason::DepthLimit);
        }
        return;
    }
    if out.len() >= MAX_DISCOVERY_FILES {
        let mut budget = PEEK_BUDGET;
        if has_uncollected_file(root, current, depth, out, &mut budget, false) {
            outcome.reasons.insert(StopReason::FileLimit);
        }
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
        let mut budget = PEEK_BUDGET;
        if has_uncollected_file(root, current, depth, out, &mut budget, true) {
            outcome.reasons.insert(StopReason::FileLimit);
        }
    }
}

fn has_uncollected_file(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &BTreeSet<String>,
    budget: &mut usize,
    respect_depth_limit: bool,
) -> bool {
    if *budget == 0 || (respect_depth_limit && depth > MAX_DISCOVERY_DEPTH) {
        return false;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return false;
    };
    for entry in read_dir.filter_map(|entry| entry.ok()) {
        if *budget == 0 {
            return false;
        }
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
            *budget -= 1;
            if has_uncollected_file(root, &path, depth + 1, out, budget, respect_depth_limit) {
                return true;
            }
        } else if meta.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            *budget -= 1;
            let wire = paths::wire_path(rel);
            if !wire.is_empty() && !out.contains(&wire) {
                return true;
            }
        }
    }
    false
}
