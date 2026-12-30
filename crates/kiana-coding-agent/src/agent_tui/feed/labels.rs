use super::*;

#[derive(Default)]
pub(super) struct TurnState {
    pub(super) started_ms: Option<u64>,
    pub(super) ended_ms: Option<u64>,
    pub(super) tools: usize,
    pub(super) changed: std::collections::BTreeSet<String>,
}

pub(super) fn tool_arg<'a>(item: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .find_map(|key| item["arguments"][key].as_str())
        .unwrap_or_default()
}

pub(super) fn tool_verb(name: &str, locale: Locale) -> String {
    let key = match name {
        "read" | "read_file" | "web_fetch" => "native.tool.verb.read",
        "bash" | "powershell" => "native.tool.verb.run",
        "edit" | "notebook_edit" => "native.tool.verb.edit",
        "write" => "native.tool.verb.write",
        "grep" | "search" | "web_search" => "native.tool.verb.search",
        "find" => "native.tool.verb.find",
        "ls" => "native.tool.verb.list",
        "lsp" => "native.tool.verb.query",
        "memory" => "native.tool.verb.memory",
        _ => return locale.format("native.tool.verb.call", &[("name", name)]),
    };
    locale.text(key)
}

pub(super) fn tool_target(item: &Value, locale: Locale) -> String {
    match text(&item["type"]) {
        "commandExecution" => text(&item["command"]).to_owned(),
        "fileChange" => item["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| text(&c["path"]))
            .collect::<Vec<_>>()
            .join(&locale.text("native.tool.list_sep")),
        "compaction" => text(&item["label"]).to_owned(),
        "providerFailure" => locale.text("native.tool.error_detail"),
        _ => match text(&item["tool"]) {
            "grep" | "search" | "web_search" | "find" => {
                let pattern = tool_arg(item, &["pattern", "query"]);
                if pattern.is_empty() {
                    String::new()
                } else {
                    format!("\"{pattern}\"")
                }
            }
            "ls" => {
                let path = tool_arg(item, &["path"]);
                if path.is_empty() {
                    locale.text("native.tool.target.project_root")
                } else {
                    path.to_owned()
                }
            }
            "bash" | "powershell" => tool_arg(item, &["command"]).to_owned(),
            "web_fetch" => tool_arg(item, &["url"]).to_owned(),
            "memory" => tool_arg(item, &["query", "path", "action"]).to_owned(),
            "lsp" => tool_arg(item, &["filePath", "file_path", "query", "operation"]).to_owned(),
            _ => tool_arg(
                item,
                &["path", "file_path", "notebook_path", "pattern", "query"],
            )
            .to_owned(),
        },
    }
}

pub(in crate::agent_tui) fn tool_title(item: &Value, locale: Locale) -> String {
    let base = match text(&item["type"]) {
        "commandExecution" => {
            let target = tool_target(item, locale);
            format!("{} {target}", locale.text("native.tool.verb.run"))
        }
        "compaction" => text(&item["label"]).to_owned(),
        "providerFailure" => locale.text("native.tool.error_detail"),
        "fileChange" => {
            let target = tool_target(item, locale);
            format!("{} {target}", locale.text("native.tool.verb.edit"))
        }
        _ => {
            let verb = tool_verb(text(&item["tool"]), locale);
            let target = tool_target(item, locale);
            if target.is_empty() {
                verb
            } else {
                format!("{verb} {target}")
            }
        }
    };
    match item["scriptStep"].as_u64() {
        Some(step) => locale.format(
            "native.tool.script_step",
            &[("step", &step.to_string()), ("title", &base)],
        ),
        None => base,
    }
}

pub(super) fn format_duration(ms: u64, locale: Locale) -> String {
    if ms < 1000 {
        locale.text("native.tool.duration.under")
    } else if ms < 60_000 {
        let seconds = format!("{:.1}", ms as f64 / 1000.0);
        locale.format("native.tool.duration.seconds", &[("seconds", &seconds)])
    } else {
        let minutes = (ms / 60_000).to_string();
        let seconds = ((ms % 60_000) / 1000).to_string();
        locale.format(
            "native.tool.duration.minutes",
            &[("minutes", &minutes), ("seconds", &seconds)],
        )
    }
}

pub(super) fn tool_summary(item: &Value, locale: Locale) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(ms) = item["durationMs"].as_f64() {
        parts.push(format_duration(ms.round() as u64, locale));
    }
    if text(&item["status"]) != "completed" {
        return parts;
    }
    match text(&item["type"]) {
        "commandExecution" => {
            if let Some(code) = item["exitCode"].as_i64() {
                parts
                    .push(locale.format("native.tool.result.exit", &[("code", &code.to_string())]));
            }
        }
        "fileChange" => {
            let (added, removed) = diff_preview::counts(&diff_preview::parse_changes(item));
            if added + removed > 0 {
                parts.push(locale.format(
                    "native.tool.result.changed",
                    &[
                        ("added", &added.to_string()),
                        ("removed", &removed.to_string()),
                    ],
                ));
            }
        }
        _ => match text(&item["tool"]) {
            "read" | "read_file" => {
                let count = tool_output(item).lines().count().to_string();
                parts.push(locale.format("native.tool.result.lines", &[("count", &count)]));
            }
            "grep" | "search" | "web_search" => {
                let output = tool_output(item);
                if let Some((matches, files)) = preview::search_counts(&output) {
                    parts.push(locale.format(
                        "native.tool.result.matches",
                        &[
                            ("matches", &matches.to_string()),
                            ("files", &files.to_string()),
                        ],
                    ));
                } else {
                    let count = output.lines().count().to_string();
                    parts.push(locale.format("native.tool.result.lines", &[("count", &count)]));
                }
            }
            "find" | "ls" => {
                let count = tool_output(item).lines().count().to_string();
                parts.push(locale.format("native.tool.result.lines", &[("count", &count)]));
            }
            "edit" | "write" | "notebook_edit" => {
                let (added, removed) = diff_preview::counts(&diff_preview::parse_changes(item));
                if added + removed > 0 {
                    parts.push(locale.format(
                        "native.tool.result.changed",
                        &[
                            ("added", &added.to_string()),
                            ("removed", &removed.to_string()),
                        ],
                    ));
                }
            }
            _ => {}
        },
    }
    parts
}

pub(super) fn changed_paths(item: &Value) -> Vec<String> {
    match text(&item["type"]) {
        "fileChange" => diff_preview::parse_changes(item)
            .into_iter()
            .map(|change| change.path)
            .collect(),
        "dynamicToolCall" => match text(&item["tool"]) {
            "edit" | "write" | "notebook_edit" => {
                let path = tool_arg(item, &["path", "file_path", "notebook_path"]);
                if path.is_empty() {
                    Vec::new()
                } else {
                    vec![path.to_owned()]
                }
            }
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub(super) fn turn_summary(
    started_ms: u64,
    ended_ms: u64,
    tools: usize,
    changed_files: usize,
    locale: Locale,
) -> String {
    let duration = format_duration(ended_ms.saturating_sub(started_ms), locale);
    let mut parts = vec![locale.format("native.turn.summary.duration", &[("duration", &duration)])];
    append_counts(&mut parts, tools, changed_files, locale);
    parts.join(" · ")
}

pub(super) fn append_counts(
    parts: &mut Vec<String>,
    tools: usize,
    changed_files: usize,
    locale: Locale,
) {
    if tools > 0 {
        parts.push(locale.format(
            if tools == 1 {
                "native.turn.summary.tool"
            } else {
                "native.turn.summary.tools"
            },
            &[("count", &tools.to_string())],
        ));
    }
    if changed_files > 0 {
        parts.push(locale.format(
            if changed_files == 1 {
                "native.turn.summary.file"
            } else {
                "native.turn.summary.files"
            },
            &[("count", &changed_files.to_string())],
        ));
    }
}
