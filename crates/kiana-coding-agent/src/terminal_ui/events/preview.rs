//! Convert Kiana tool arguments into the command and patch previews used by approval dialogs.

use std::collections::HashSet;
use std::path::Path;

use kiana_tools::streaming_parser::Hunk;
use serde_json::{Value, json};

pub(super) fn shell_command<'a>(name: &str, args: &'a Value) -> Option<&'a str> {
    match name.to_ascii_lowercase().as_str() {
        "bash" | "shell" | "powershell" => {
            args["command"].as_str().filter(|s| !s.trim().is_empty())
        }
        _ => None,
    }
}

pub(super) fn file_changes(name: &str, args: &Value) -> Option<Value> {
    if name == "apply_patch" {
        let hunks = kiana_tools::preview_patch(args["patch"].as_str()?, Default::default()).ok()?;
        let mut changes = Vec::new();
        let mut seen = HashSet::new();
        for hunk in hunks {
            let (path, kind, diff) = match hunk {
                Hunk::AddFile { path, contents } => (path, json!({"type":"add"}), contents),
                Hunk::DeleteFile { path } => (path, json!({"type":"delete"}), String::new()),
                Hunk::UpdateFile {
                    path,
                    move_path,
                    chunks,
                } => {
                    let mut diff = String::new();
                    for chunk in chunks {
                        append_hunk(
                            &mut diff,
                            &chunk.old_lines.join("\n"),
                            &chunk.new_lines.join("\n"),
                        )?;
                    }
                    (path, json!({"type":"update", "move_path":move_path}), diff)
                }
            };
            // The compatibility client indexes changes by path. A duplicate can
            // hide the first action in the approval dialog.
            if !seen.insert(Path::new(&path).to_owned()) {
                return None;
            }
            changes.push(json!({"path":path,"kind":kind,"diff":diff}));
        }
        return (!changes.is_empty()).then_some(Value::Array(changes));
    }
    let path = args["path"].as_str().filter(|s| !s.is_empty())?;
    let mut diff = String::new();
    match name.to_ascii_lowercase().as_str() {
        "write" => {
            let diff = args["content"].as_str()?;
            return Some(json!([{"path":path, "kind":{"type":"add"}, "diff":diff}]));
        }
        "edit" => {
            for edit in args["edits"].as_array()?.iter() {
                let old = edit["oldText"].as_str()?;
                let new = edit["newText"].as_str()?;
                append_hunk(&mut diff, old, new)?;
            }
        }
        _ => return None,
    }
    if diff.is_empty() {
        return None;
    }
    Some(json!([{"path":path,"kind":{"type":"update","move_path":null},"diff":diff}]))
}

/// The preview has only the matched snippets, without absolute source line
/// numbers. Use snippet-relative ranges to keep each unified hunk parseable.
fn append_hunk(diff: &mut String, old: &str, new: &str) -> Option<()> {
    let patch = kiana_tools::edit_diff::generate_unified_patch("snippet", old, new);
    let start = patch.find("@@ -")?;
    diff.push_str(&patch[start..]);
    Some(())
}
