//! Convert Kiana tool arguments into the command and patch previews used by approval dialogs.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use kiana_ext_api::tool_types::ReplaceEdit;
use kiana_tools::streaming_parser::{Hunk, UpdateFileChunk};
use serde_json::{Value, json};

const CONTEXT_LINES: usize = 2;

pub(super) fn prepare_input(
    name: &str,
    original: &Value,
    live_edit: bool,
) -> (Value, Option<Value>) {
    // The scheduler emits raw input before the tool normalizes provider
    // aliases. Match the same canonical arguments used by the policy hook.
    let mut args = original.clone();
    let prepared = match name {
        "edit" => kiana_tools::edit::prepare_edit_arguments(&mut args),
        "apply_patch" => kiana_tools::prepare_apply_patch_arguments(&mut args),
        _ => None,
    };
    let args = prepared.unwrap_or(args);
    // tool_execution_start precedes policy, hooks and the read gate. Wait for
    // an authenticated approval request before opening an edit target.

    let pending_edit = (live_edit
        && args["path"].as_str().is_some_and(|path| !path.is_empty())
        && args["edits"].as_array().is_some_and(|edits| {
            !edits.is_empty()
                && edits
                    .iter()
                    .all(|edit| edit["oldText"].is_string() && edit["newText"].is_string())
        }))
    .then(|| original.clone());
    let args = if live_edit && pending_edit.is_none() {
        original.clone()
    } else {
        args
    };
    (args, pending_edit)
}

pub(super) fn shell_command<'a>(name: &str, args: &'a Value) -> Option<&'a str> {
    match name.to_ascii_lowercase().as_str() {
        "bash" | "shell" | "powershell" => {
            args["command"].as_str().filter(|s| !s.trim().is_empty())
        }
        _ => None,
    }
}

fn change(path: &str, kind: Value, diff: Option<String>, error: Option<String>) -> Value {
    let mut value = json!({"path":path,"kind":kind,"diff":diff});
    if let Some(error) = error {
        value["previewError"] = json!(error);
    }
    value
}

fn read_source(path: &str, cwd: &str) -> Result<String, String> {
    if cwd.is_empty() {
        return Err("历史记录里没有工作目录，无法读取文件生成预览".into());
    }
    let resolved = kiana_tools::path_utils::resolve_to_cwd(path, cwd);
    let bytes = fs::read(&resolved).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "文件不存在或已被删除".to_owned(),
        _ => format!("读取文件失败：{error}"),
    })?;
    let text = String::from_utf8(bytes).map_err(|_| "文件不是有效的 UTF-8 文本".to_owned())?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

fn unified(path: &str, old: &str, new: &str) -> String {
    let old = kiana_tools::edit_diff::normalize_to_lf(old);
    let new = kiana_tools::edit_diff::normalize_to_lf(new);
    if old == new {
        // 内容相同没有可显示的真实差异，避免把只有文件头的 patch 当成新增内容。
        return String::new();
    }
    kiana_tools::edit_diff::generate_unified_patch_with_context(path, &old, &new, CONTEXT_LINES)
}

pub(super) fn file_changes(name: &str, args: &Value, cwd: &str) -> Option<Value> {
    if name == "apply_patch" {
        let hunks = kiana_tools::preview_patch(
            args["patch"].as_str()?,
            kiana_tools::streaming_parser::ParseMode::Lenient,
        )
        .ok()?;
        let mut changes = Vec::new();
        let mut seen = HashSet::new();
        for hunk in hunks {
            let (path, kind, diff, error) = match hunk {
                Hunk::AddFile { path, contents } => (
                    path.clone(),
                    json!({"type":"add"}),
                    Some(unified(&path, "", &contents)),
                    None,
                ),
                Hunk::DeleteFile { path } => match read_source(&path, cwd) {
                    Ok(old) => (
                        path.clone(),
                        json!({"type":"delete"}),
                        Some(unified(&path, &old, "")),
                        None,
                    ),
                    Err(error) => (path.clone(), json!({"type":"delete"}), None, Some(error)),
                },
                Hunk::UpdateFile {
                    path,
                    move_path,
                    chunks,
                } => {
                    let kind = json!({"type":"update", "move_path":move_path});
                    match read_source(&path, cwd).and_then(|old| {
                        apply_chunks(&old, &chunks, &path).map(|new| unified(&path, &old, &new))
                    }) {
                        Ok(diff) => (path, kind, Some(diff), None),
                        Err(error) => (path, kind, None, Some(error)),
                    }
                }
            };
            // The compatibility client indexes changes by path. A duplicate can
            // hide the first action in the approval dialog.
            if !seen.insert(Path::new(&path).to_owned()) {
                return None;
            }
            changes.push(change(&path, kind, diff, error));
        }
        return (!changes.is_empty()).then_some(Value::Array(changes));
    }
    let path = args["path"].as_str().filter(|s| !s.is_empty())?;
    match name.to_ascii_lowercase().as_str() {
        "write" => {
            let content = args["content"].as_str()?;
            let diff = unified(path, "", content);
            return Some(json!([change(
                path,
                json!({"type":"add"}),
                Some(diff),
                None
            )]));
        }
        "edit" => {
            let edits: Vec<ReplaceEdit> = args["edits"]
                .as_array()?
                .iter()
                .map(|edit| {
                    Some(ReplaceEdit {
                        old_text: edit["oldText"].as_str()?.to_owned(),
                        new_text: edit["newText"].as_str()?.to_owned(),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            if edits.is_empty() {
                return None;
            }
            let kind = json!({"type":"update","move_path":null});
            let (diff, error) = match read_source(path, cwd) {
                Ok(content) => match kiana_tools::plan_file_edits(path, &content, &edits) {
                    kiana_tools::FileEditOutcome::Applied(plan) => (
                        Some(unified(path, &plan.base_content, &plan.new_content)),
                        None,
                    ),
                    kiana_tools::FileEditOutcome::Rejected(rejection) => {
                        let reason =
                            kiana_tools::edit::preflight::EditBlock::from(&rejection.error);
                        (None, Some(format!("匹配失败：{reason}")))
                    }
                },
                Err(error) => (None, Some(error)),
            };
            return Some(json!([change(path, kind, diff, error)]));
        }
        _ => return None,
    }
}

/// 成功后用执行结果里的完整 diff 校准预览（审批时文件可能已经被改过）。
pub(super) fn calibrate(item: &mut Value, details: &Value) {
    let Some(changes) = item["changes"].as_array_mut() else {
        return;
    };
    if let Some(patch) = details["patch"].as_str().filter(|p| !p.is_empty())
        && changes.len() == 1
        && changes[0]["kind"]["type"] == "update"
        && changes[0]["kind"]["move_path"].is_null()
    {
        changes[0]["diff"] = json!(patch);
        if let Some(object) = changes[0].as_object_mut() {
            object.remove("previewError");
        }
        return;
    }
    let Some(files) = details["files"].as_array() else {
        return;
    };
    for change in changes {
        if change["kind"]["move_path"].is_string() {
            // 移动会拆成 moveFrom/moveTo 两条，保留移动前按整份文件算出的内容差异。
            continue;
        }
        let path = change["path"].as_str().unwrap_or_default();
        let kind = change["kind"]["type"].as_str().unwrap_or_default();
        let Some(file) = files
            .iter()
            .find(|file| file["path"] == path && file["change"] == kind)
        else {
            continue;
        };
        if let Some(diff) = file["diff"].as_str().filter(|d| !d.is_empty()) {
            change["diff"] = json!(diff);
            if let Some(object) = change.as_object_mut() {
                object.remove("previewError");
            }
        }
    }
}

// ---- apply_patch 的 hunk 应用：与执行路径保持一致，只改在内存里 ----

#[derive(Clone, Copy)]
enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
        }
    }
}

struct SourceLine {
    text: String,
    ending: Option<LineEnding>,
}

struct SourceFile {
    lines: Vec<SourceLine>,
    preferred_ending: LineEnding,
}

impl SourceFile {
    fn parse(contents: &str) -> Self {
        let mut lines = Vec::new();
        let mut preferred_ending = None;
        let mut line_start = 0usize;
        let mut cursor = 0usize;
        let bytes = contents.as_bytes();
        while cursor < bytes.len() {
            let (ending, ending_len) = match bytes[cursor] {
                b'\r' if bytes.get(cursor + 1) == Some(&b'\n') => (LineEnding::CrLf, 2),
                b'\r' => (LineEnding::Cr, 1),
                b'\n' => (LineEnding::Lf, 1),
                _ => {
                    cursor += 1;
                    continue;
                }
            };
            preferred_ending.get_or_insert(ending);
            lines.push(SourceLine {
                text: contents[line_start..cursor].to_string(),
                ending: Some(ending),
            });
            cursor += ending_len;
            line_start = cursor;
        }
        if line_start < contents.len() {
            lines.push(SourceLine {
                text: contents[line_start..].to_string(),
                ending: None,
            });
        }
        Self {
            lines,
            preferred_ending: preferred_ending.unwrap_or(LineEnding::Lf),
        }
    }

    fn line_texts(&self) -> Vec<String> {
        self.lines.iter().map(|line| line.text.clone()).collect()
    }

    fn apply_replacements(&mut self, replacements: &[(usize, usize, Vec<String>)]) {
        let mut source_lines = std::mem::take(&mut self.lines).into_iter();
        let mut new_lines = Vec::new();
        let mut source_index = 0usize;
        for (start_index, old_len, new_segment) in replacements {
            debug_assert!(*start_index >= source_index);
            for line in source_lines.by_ref().take(start_index - source_index) {
                new_lines.push(line);
            }
            for _ in source_lines.by_ref().take(*old_len) {}
            new_lines.extend(new_segment.iter().map(|text| SourceLine {
                text: text.clone(),
                ending: Some(self.preferred_ending),
            }));
            source_index = start_index + old_len;
        }
        new_lines.extend(source_lines);
        self.lines = new_lines;
        for line in &mut self.lines {
            line.ending.get_or_insert(self.preferred_ending);
        }
    }

    fn into_contents(self) -> String {
        let mut contents = String::new();
        for line in self.lines {
            contents.push_str(&line.text);
            if let Some(ending) = line.ending {
                contents.push_str(ending.as_str());
            }
        }
        contents
    }
}

fn apply_chunks(contents: &str, chunks: &[UpdateFileChunk], path: &str) -> Result<String, String> {
    let mut source = SourceFile::parse(contents);
    let lines = source.line_texts();
    let replacements = compute_replacements(&lines, path, chunks)?;
    source.apply_replacements(&replacements);
    Ok(source.into_contents())
}

fn compute_replacements(
    original_lines: &[String],
    path: &str,
    chunks: &[UpdateFileChunk],
) -> Result<Vec<(usize, usize, Vec<String>)>, String> {
    let mut replacements: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let mut line_index = 0usize;

    for chunk in chunks {
        if let Some(context) = &chunk.change_context {
            match seek_sequence(
                original_lines,
                std::slice::from_ref(context),
                line_index,
                false,
            ) {
                Some(index) => line_index = index + 1,
                None => return Err(format!("匹配失败：找不到上下文「{context}」")),
            }
        }

        if chunk.old_lines.is_empty() {
            replacements.push((original_lines.len(), 0, chunk.new_lines.clone()));
            continue;
        }

        let mut pattern: &[String] = &chunk.old_lines;
        let mut new_slice: &[String] = &chunk.new_lines;
        let mut found = seek_sequence(original_lines, pattern, line_index, chunk.is_end_of_file);
        if found.is_none() && pattern.last().is_some_and(String::is_empty) {
            pattern = &pattern[..pattern.len() - 1];
            if new_slice.last().is_some_and(String::is_empty) {
                new_slice = &new_slice[..new_slice.len() - 1];
            }
            found = seek_sequence(original_lines, pattern, line_index, chunk.is_end_of_file);
        }

        let Some(start_index) = found else {
            return Err(format!(
                "匹配失败：在 {path} 里找不到要修改的行：{}",
                chunk.old_lines.join("\n")
            ));
        };

        let mut old_start = 0usize;
        let mut new_start = 0usize;
        for &(old_context, new_context) in &chunk.context_line_indices {
            if old_context >= pattern.len() || new_context >= new_slice.len() {
                break;
            }
            if old_start != old_context || new_start != new_context {
                replacements.push((
                    start_index + old_start,
                    old_context - old_start,
                    new_slice[new_start..new_context].to_vec(),
                ));
            }
            old_start = old_context + 1;
            new_start = new_context + 1;
        }
        if old_start != pattern.len() || new_start != new_slice.len() {
            replacements.push((
                start_index + old_start,
                pattern.len() - old_start,
                new_slice[new_start..].to_vec(),
            ));
        }
        line_index = start_index + pattern.len();
    }

    replacements.sort_by_key(|(index, _, _)| *index);
    Ok(replacements)
}

fn seek_sequence(lines: &[String], pattern: &[String], start: usize, eof: bool) -> Option<usize> {
    if pattern.is_empty() {
        return Some(start.min(lines.len()));
    }
    if pattern.len() > lines.len() {
        return None;
    }
    let search_start = if eof && lines.len() >= pattern.len() {
        (lines.len() - pattern.len()).max(start)
    } else {
        start
    };
    let last_start = lines.len() - pattern.len();

    for index in search_start..=last_start {
        if lines[index..index + pattern.len()] == *pattern {
            return Some(index);
        }
    }
    for index in search_start..=last_start {
        if lines[index..index + pattern.len()]
            .iter()
            .zip(pattern)
            .all(|(line, expected)| line.trim_end() == expected.trim_end())
        {
            return Some(index);
        }
    }
    for index in search_start..=last_start {
        if lines[index..index + pattern.len()]
            .iter()
            .zip(pattern)
            .all(|(line, expected)| line.trim() == expected.trim())
        {
            return Some(index);
        }
    }
    for index in search_start..=last_start {
        if lines[index..index + pattern.len()]
            .iter()
            .zip(pattern)
            .all(|(line, expected)| normalize_punctuation(line) == normalize_punctuation(expected))
        {
            return Some(index);
        }
    }
    None
}

fn normalize_punctuation(text: &str) -> String {
    text.trim()
        .chars()
        .map(|character| match character {
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' => '\'',
            '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' => '"',
            '\u{00a0}' | '\u{2002}' | '\u{2003}' | '\u{2004}' | '\u{2005}' | '\u{2006}'
            | '\u{2007}' | '\u{2008}' | '\u{2009}' | '\u{200a}' | '\u{202f}' | '\u{205f}'
            | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}
