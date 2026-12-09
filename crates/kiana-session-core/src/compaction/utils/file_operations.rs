//! Extracts file operations from tool activity for compaction summaries.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use indexmap::IndexSet;
use kiana_ai::types::JsonValue;

use super::{FileLists, FileOperations, FileValue, escape_boundary_tags};

const PATH_FIELDS: [&str; 6] = [
    "path",
    "file_path",
    "filePath",
    "target_file",
    "targetFile",
    "paths",
];
const PATCH_PATH_HEADERS: [&str; 4] = [
    "*** Add File: ",
    "*** Delete File: ",
    "*** Update File: ",
    "*** Move to: ",
];
const MAX_SUMMARY_FILES: usize = 20;

pub(super) fn add_file_op(
    tool_name: &str,
    args: Option<&JsonValue>,
    file_ops: &mut FileOperations,
) {
    let Some(args) = args else { return };
    let normalized_name = tool_name.to_ascii_lowercase();
    let (paths, multi_file) = match normalized_name.as_str() {
        "read" | "read_file" | "read_files" | "read_multiple_files" => (&mut file_ops.read, false),
        "write" | "write_file" => (&mut file_ops.written, false),
        "edit" | "edit_file" => (&mut file_ops.edited, false),
        "apply_patch" | "applypatch" | "patch" | "multi_edit" | "multiedit" => {
            (&mut file_ops.edited, true)
        }
        _ => return,
    };
    paths.extend(argument_paths(args).map(FileValue::from));
    if multi_file {
        add_multi_file_paths(args, paths);
    }
}

fn argument_paths(args: &JsonValue) -> impl Iterator<Item = &str> {
    PATH_FIELDS
        .into_iter()
        .filter_map(|field| args.get(field).and_then(JsonValue::as_str))
        .chain(
            args.get("paths")
                .and_then(JsonValue::as_array)
                .into_iter()
                .flatten()
                .filter_map(JsonValue::as_str),
        )
        .filter(|path| !path.is_empty())
}

fn add_multi_file_paths(args: &JsonValue, paths: &mut IndexSet<FileValue>) {
    for field in ["files", "edits", "changes"] {
        for file in args
            .get(field)
            .and_then(JsonValue::as_array)
            .into_iter()
            .flatten()
        {
            paths.extend(argument_paths(file).map(FileValue::from));
        }
    }

    let patch = args
        .get("patch")
        .or_else(|| args.get("input"))
        .unwrap_or(args);
    if let Some(patch) = patch.as_str() {
        add_patch_paths(patch.lines(), paths);
    } else if let Some(lines) = patch.as_array() {
        add_patch_paths(
            lines
                .iter()
                .filter_map(JsonValue::as_str)
                .flat_map(str::lines),
            paths,
        );
    }
}

fn add_patch_paths<'a>(lines: impl Iterator<Item = &'a str>, paths: &mut IndexSet<FileValue>) {
    paths.extend(
        lines
            .map(str::trim_end)
            .take_while(|line| *line != "*** End Patch")
            .filter_map(|line| {
                PATCH_PATH_HEADERS
                    .into_iter()
                    .find_map(|header| line.strip_prefix(header))
            })
            .filter(|path| !path.is_empty())
            .map(FileValue::from),
    );
}

/// Build the structured summary's single Files list from the full, unmodified metadata.
pub(crate) fn summary_file_items(lists: &FileLists) -> Vec<String> {
    summary_file_items_at(lists, std::env::current_dir().ok().as_deref())
}

fn summary_file_items_at(lists: &FileLists, cwd: Option<&Path>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for (files, operation) in [
        (&lists.modified_files, "modified"),
        (&lists.read_files, "read"),
    ] {
        let mut paths: Vec<_> = files
            .iter()
            .filter_map(|file| file.as_json().as_str())
            .filter(|path| !path.is_empty())
            .map(|path| display_path(path, cwd))
            .collect();
        paths.sort();
        for (_, path) in paths {
            if seen.insert(path.clone()) && items.len() < MAX_SUMMARY_FILES {
                let path = path.replace('\r', "\\r").replace('\n', "\\n");
                items.push(format!("{} ({operation})", escape_boundary_tags(&path)));
            }
        }
    }
    let omitted = seen.len() - items.len();
    if omitted > 0 {
        items.push(format!("… (+{omitted} more files)"));
    }
    items
}

fn display_path(raw: &str, cwd: Option<&Path>) -> (bool, String) {
    let path = Path::new(raw);
    let local_path = cwd
        .and_then(|cwd| path.strip_prefix(cwd).ok())
        .filter(|path| !path.as_os_str().is_empty())
        .filter(|path| !path.components().any(|part| part == Component::ParentDir));
    let path = local_path.unwrap_or(path);
    let normalized: PathBuf = path
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    let text = if normalized.as_os_str().is_empty() {
        raw.into()
    } else {
        normalized.to_string_lossy().into_owned()
    };
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text
    };
    (path.is_absolute(), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_paths_prefer_relative_spellings_and_count_unique_omissions() {
        let root = Path::new(if cfg!(windows) {
            "C:/workspace"
        } else {
            "/workspace"
        });
        let local = root.join("src/main.rs").to_string_lossy().into_owned();
        let mut lists = FileLists {
            modified_files: vec![local.clone().into(), "./src/main.rs".into()],
            read_files: vec![
                local.into(),
                "./src/main.rs".into(),
                "./src/other.rs".into(),
            ],
        };
        assert_eq!(
            summary_file_items_at(&lists, Some(root)),
            ["src/main.rs (modified)", "src/other.rs (read)"]
        );

        for i in 0..20 {
            lists
                .modified_files
                .push(format!("tests/t-{i:02}.rs").into());
        }
        let items = summary_file_items_at(&lists, Some(root));
        assert_eq!(items.len(), MAX_SUMMARY_FILES + 1);
        assert_eq!(items.first().unwrap(), "src/main.rs (modified)");
        assert_eq!(items.last().unwrap(), "… (+2 more files)");
    }

    #[test]
    fn summary_paths_keep_external_paths_absolute_and_escape_embedded_newlines() {
        let root = Path::new(if cfg!(windows) {
            "C:/workspace"
        } else {
            "/workspace"
        });
        let external = root.with_file_name("workspace-other").join("main.rs");
        let external = external.to_string_lossy().replace('\\', "/");
        let lists = FileLists {
            modified_files: Vec::new(),
            read_files: vec![external.clone().into(), "./dir/file\nname.rs".into()],
        };
        assert_eq!(
            summary_file_items_at(&lists, Some(root)),
            [
                "dir/file\\nname.rs (read)".to_owned(),
                format!("{external} (read)")
            ]
        );
    }
}
