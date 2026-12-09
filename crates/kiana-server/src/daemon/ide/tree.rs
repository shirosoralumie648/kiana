//! Builds the IDE workspace tree while filtering excluded entries.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::daemon::query_param;

use super::git::{self, Facts};
use super::paths::{Directory, is_git_metadata, relative_path, resolve, wire_path};
use super::{IdeError, Space};
use kiana_session::cockpit_projection::FileTouch;

const MAX_DEPTH: u8 = 32;
const MAX_NODES: usize = 10_000;

pub(super) fn read(space: &Space, query: Option<&str>) -> Result<Value, IdeError> {
    let root = &space.root;
    let relative = relative_path(&query_param(query, "path").unwrap_or_default())?;
    let directory = resolve(root, &relative, false)?;
    let depth = query_param(query, "depth")
        .map_or(Ok(2), |value| value.parse::<u64>())
        .map_err(|_| IdeError::invalid("Tree depth must be a non-negative integer"))?
        .min(u64::from(MAX_DEPTH)) as u8;
    let include_ignored = match query_param(query, "include_ignored").as_deref() {
        Some("true") => true,
        None | Some("false") => false,
        _ => return Err(IdeError::invalid("include_ignored must be true or false")),
    };
    let facts = git::facts(root, !include_ignored)?;
    let touches = crate::lock_unpoisoned(&space.touches).latest_in_space(&space.id);
    let mut budget = MAX_NODES;
    let footprint = |path: &str| touches.get(path);
    let entries = descend(
        &directory,
        &relative,
        depth,
        &facts,
        &footprint,
        &mut budget,
    )?;
    Ok(Value::Array(entries))
}

fn descend<'a>(
    directory: &Path,
    relative: &Path,
    depth: u8,
    git: &Facts,
    footprint: &impl Fn(&str) -> Option<&'a FileTouch>,
    budget: &mut usize,
) -> Result<Vec<Value>, IdeError> {
    let mut entries = Vec::new();
    if depth == 0 || *budget == 0 {
        return Ok(entries);
    }
    let anchored = Directory::pin(directory)?;
    let mut children = fs::read_dir(anchored.path())?
        .take(*budget)
        .collect::<Result<Vec<_>, _>>()?;
    children.sort_unstable_by_key(fs::DirEntry::file_name);
    for child in children {
        if *budget == 0 {
            break;
        }
        let name = child.file_name();
        if is_git_metadata(&name) || name.to_str().is_none() {
            continue;
        }
        let relative = relative.join(name);
        let path = wire_path(&relative);
        if ignored(&git.ignored, &relative) {
            continue;
        }
        let metadata = match child.path().symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let (kind, size) = if metadata.is_symlink() {
            ("symlink", None)
        } else if metadata.is_dir() {
            ("directory", None)
        } else if metadata.is_file() {
            ("file", Some(metadata.len()))
        } else {
            continue;
        };
        *budget -= 1;
        let mut entry = json!({
            "path": path, "kind": kind, "size": size,
            "git_status": git.labels.get(&path),
            "agent_touch": footprint(&path).map(|touch| touch.touch),
        });
        if kind == "directory" && depth > 1 {
            entry["children"] = Value::Array(descend(
                &directory.join(child.file_name()),
                &relative,
                depth - 1,
                git,
                footprint,
                budget,
            )?);
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn ignored(paths: &std::collections::BTreeSet<String>, relative: &Path) -> bool {
    relative
        .ancestors()
        .any(|path| paths.contains(&wire_path(path)))
}
