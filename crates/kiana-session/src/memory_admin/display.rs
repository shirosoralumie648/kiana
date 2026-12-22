//! Human-readable output shared by the CLI and terminal.
use super::*;
use std::fmt::Write as _;

fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

/// 格式化记忆配置和 scope 状态。
pub fn format_status(status: &MemoryStatus) -> String {
    let mut lines = if status.enabled {
        vec![format!(
            "Memory: enabled (autoExtract: {})",
            on_off(status.auto_extract)
        )]
    } else {
        vec![
            "Memory: disabled".into(),
            "Enable it with \"memory\": { \"enabled\": true } in settings, or set KIANA_MEMORY=1."
                .into(),
        ]
    };
    let writes = &status.writes;
    let mut sources = Vec::new();
    if writes.auto_approve_extraction {
        sources.push("extraction");
    }
    if writes.auto_approve_tool {
        sources.push("tool");
    }
    lines.push(format!(
        "Writes: requireApproval={}, rememberApproval={}, autoApproveSources={}",
        on_off(writes.require_approval),
        on_off(writes.remember_approval),
        if sources.is_empty() {
            "none".into()
        } else {
            sources.join(",")
        },
    ));
    for scope in &status.scopes {
        let state = match scope.revision {
            Some(revision) => format!("revision {revision}, {} entries", scope.entries),
            None => "not initialized".into(),
        };
        lines.push(format!(
            "{} scope: {} ({state})",
            scope_label(scope.scope),
            scope.root.display()
        ));
    }
    if let Some(last) = &status.last_extraction
        && last.unmerged_updates > 0
    {
        lines.push(format!(
            "有 {} 项记忆更新未合并。请检查原文、证据或版本，确认后手动更新。",
            last.unmerged_updates
        ));
    }
    if !status.diagnostics.is_empty() {
        lines.push(format!("Warnings ({}):", status.diagnostics.len()));
        lines.extend(
            status
                .diagnostics
                .iter()
                .map(|diagnostic| format!("  - {diagnostic}")),
        );
    }
    lines.join("\n")
}

/// 格式化按 scope 分组的条目清单。
pub fn format_list(scopes: &[MemoryScopeList]) -> String {
    let mut lines = Vec::new();
    for scope in scopes {
        let label = scope_label(scope.scope);
        match scope.revision {
            None => lines.push(format!(
                "{label} memory is not initialized ({}).",
                scope.root.display()
            )),
            Some(_) if scope.entries.is_empty() => {
                lines.push(format!("{label} memory: no entries."))
            }
            Some(revision) => {
                lines.push(format!("{label} memory (revision {revision}):"));
                lines.extend(scope.entries.iter().map(|entry| {
                    let mut line = format!(
                        "  {}  {}  {}  ({} chars)",
                        entry.id, entry.mtype, entry.name, entry.bytes
                    );
                    if entry.recall != RecallState::default() {
                        let _ = write!(line, "  [{}]", entry.recall.label());
                    }
                    line
                }));
            }
        }
    }
    lines.join("\n")
}

/// 格式化条目详情，保留正文原文。
pub fn format_show(entry: &MemoryEntryView) -> String {
    let state = if entry.recall == RecallState::default() {
        String::new()
    } else {
        format!("\nrecall: {}", entry.recall.label())
    };
    format!(
        "id: {}\nname: {}\ndescription: {}\ntype: {}\nrevision: {}\npath: {}{state}\n\n---\n\n{}",
        entry.id,
        entry.name,
        entry.description,
        entry.mtype,
        entry.revision,
        entry.path.display(),
        entry.body
    )
}

/// 格式化审计记录。
pub fn format_audit(view: &MemoryAuditView, limit: usize) -> String {
    let count = limit.min(view.records.len());
    let mut text = format!(
        "Audit ({}, last {count} of {}):",
        view.scope.as_str(),
        view.total
    );
    for record in &view.records[view.records.len() - count..] {
        let revision = record
            .revision
            .map_or_else(|| "-".into(), |revision| revision.to_string());
        let _ = write!(
            text,
            "\nts_ms={} source={} op={} outcome={} entry={} revision={revision}",
            record.ts_ms,
            record.source,
            record.op,
            record.outcome,
            record.entry.as_deref().unwrap_or("-"),
        );
    }
    text
}

/// 格式化重建结果和可选备份路径。
pub fn format_rebuild(view: &MemoryRebuildView) -> String {
    let mut text = if view.changed {
        format!(
            "Rebuilt {} memory index: {} entries, revision {}.",
            view.scope.as_str(),
            view.entries,
            view.revision
        )
    } else {
        format!(
            "{} memory index is up to date (revision {}).",
            scope_label(view.scope),
            view.revision
        )
    };
    if let Some(backup) = &view.backup {
        let _ = write!(text, "\nBacked up previous index to {}.", backup.display());
    }
    text
}
