use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path};

use kiana_ai::types::{AssistantContentBlock, Message};
use kiana_session::cockpit_projection::MAX_PIN_BYTES;
use kiana_session::work_pm_v2::peek::WorkspaceRoot;
use kiana_tools::path_utils::expand_path;

pub(super) fn request_files(messages: &[Message], cwd: &Path) -> BTreeSet<String> {
    let mut pending = BTreeMap::new();
    let mut files = BTreeSet::new();
    for message in messages {
        match message {
            Message::Assistant(assistant) => {
                pending.extend(assistant.content.iter().filter_map(|block| match block {
                    AssistantContentBlock::ToolCall(call) if call.name == "read" => {
                        Some((call.id.as_str(), call.arguments.get("path")?.as_str()?))
                    }
                    _ => None,
                }));
            }
            Message::ToolResult(result) if result.tool_name == "read" => {
                if let Some(path) = pending.remove(result.tool_call_id.as_str())
                    && !result.is_error
                    && let Some(relative) = workspace_relative(&expand_path(path), cwd)
                {
                    files.insert(relative);
                }
            }
            _ => {}
        }
    }
    files
}

fn workspace_relative(path: &str, cwd: &Path) -> Option<String> {
    let path = Path::new(path);
    let relative = if path.is_absolute() {
        path.strip_prefix(cwd).ok()?
    } else {
        path
    };
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) => {
                let name = name.to_str()?;
                if name.contains(['\\', ':'])
                    || name.chars().any(char::is_control)
                    || name
                        .trim_end_matches([' ', '.'])
                        .eq_ignore_ascii_case(".git")
                {
                    return None;
                }
                parts.push(name);
            }
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub(super) fn read_pinned(workspace: &WorkspaceRoot, path: &str) -> Option<String> {
    let relative = workspace_relative(path, Path::new(""))?;
    let (_, file) = workspace.open_file(Path::new(&relative)).ok()?;
    if file.metadata().ok()?.len() > MAX_PIN_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_PIN_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_PIN_BYTES || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
#[cfg(unix)]
#[test]
fn a_pinned_path_cannot_be_redirected_outside_the_workspace() {
    use std::fs;
    use std::os::unix::fs::symlink;

    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    let root = WorkspaceRoot::open(workspace.path()).unwrap();
    let guide = workspace.path().join("guide.txt");
    fs::write(&guide, "A workspace file.").unwrap();
    assert_eq!(
        read_pinned(&root, "guide.txt").as_deref(),
        Some("A workspace file.")
    );
    fs::remove_file(&guide).unwrap();
    symlink(outside.path(), &guide).unwrap();
    assert!(read_pinned(&root, "guide.txt").is_none());
}
