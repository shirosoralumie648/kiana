//! 保留副本的 `apply`/`discard` 编排、`/tasks` 子命令分发与自动合入钩子。

use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;

use super::super::{WorkspaceOwnership, cleanup_ownership, repository_root};
use super::apply::{
    DeltaBundle, apply_all_to_target, capture_bundle, ownership_in, precheck_target,
    prepare_merged_tree, run_post_merge_checks, target_git_root, workspace_fingerprint,
};
use super::store::{is_valid_id, remove_handoff_sidecar};
use super::view::{
    format_isolated_diff, format_pending_isolated_section, list_pending_isolated_copies,
};
use crate::agent_session::AgentSession;
use crate::subagent::WorkIsolation;

const PENDING_ISOLATION_BANNER: &str = "还没有放进你的项目";

/// 查找保留副本的状态目录集合（同时覆盖会话 cwd 与仓库顶层）。
pub(crate) struct HandoffScope {
    state_dirs: Vec<PathBuf>,
}

impl HandoffScope {
    pub(crate) fn from_cwd(cwd: &Path) -> Self {
        let mut state_dirs = vec![cwd.join(".kiana").join("subagents")];
        if let Ok(git_root) = repository_root(cwd) {
            let root_dir = git_root.join(".kiana").join("subagents");
            if root_dir != state_dirs[0] {
                state_dirs.push(root_dir);
            }
        }
        Self { state_dirs }
    }

    pub(super) fn all_ownership(&self) -> Vec<WorkspaceOwnership> {
        let mut all = Vec::new();
        for dir in &self.state_dirs {
            all.extend(ownership_in(dir));
        }
        all.sort_by(|left, right| left.id.cmp(&right.id));
        all.dedup_by(|left, right| left.id == right.id);
        all
    }
}

pub(super) fn resolve_unique<'a>(
    copies: &'a [WorkspaceOwnership],
    id: &str,
) -> Result<&'a WorkspaceOwnership, String> {
    if let Some(found) = copies.iter().find(|o| o.id == id) {
        return Ok(found);
    }
    let matches: Vec<_> = copies
        .iter()
        .filter(|o| !id.is_empty() && o.id.starts_with(id))
        .collect();
    match matches.as_slice() {
        [single] => Ok(single),
        [] => Err(format!(
            "找不到保留副本 `{id}`。可先运行 `/tasks` 查看未放进项目的副本编号。"
        )),
        _ => Err(format!(
            "副本编号前缀 `{id}` 不唯一（匹配到 {} 个），请写更完整的编号。",
            matches.len()
        )),
    }
}

fn resolve_many(
    copies: &[WorkspaceOwnership],
    ids: &[String],
) -> Result<Vec<WorkspaceOwnership>, String> {
    let mut selected: Vec<WorkspaceOwnership> = Vec::new();
    if ids.is_empty() || ids.iter().any(|id| id == "--all") {
        if copies.is_empty() {
            return Err("当前没有待处理的保留副本。".to_string());
        }
        return Ok(copies.to_vec());
    }
    for id in ids {
        let one = resolve_unique(copies, id)?.clone();
        if !selected.iter().any(|existing| existing.id == one.id) {
            selected.push(one);
        }
    }
    Ok(selected)
}

/// 把保留副本的改动合回用户项目：冲突预检 → 临时 worktree 合并并跑检查 → 写回并清理副本。
pub(super) fn apply_isolated_copies(
    scope: &HandoffScope,
    ids: &[String],
    extra_checks: &[String],
    cancel: Option<CancellationToken>,
) -> Result<String, String> {
    let all = scope.all_ownership();
    let targets = resolve_many(&all, ids)?;
    let first_root = target_git_root(&targets[0])?;
    for target in &targets {
        if target_git_root(target)? != first_root {
            return Err(
                "这些副本来自不同的 git 仓库顶层，请按仓库分批执行 `/tasks apply`。".to_string(),
            );
        }
    }
    let original_root = targets[0].original_root.clone();
    let mut bundles: Vec<DeltaBundle> = Vec::new();
    for target in &targets {
        bundles.push(capture_bundle(target)?);
    }
    precheck_target(&first_root, &bundles)?;
    let fingerprint = workspace_fingerprint(&first_root);
    let (guard, subdir) = prepare_merged_tree(&first_root, &original_root, &bundles)?;

    let check_commands = if !extra_checks.is_empty() {
        extra_checks.to_vec()
    } else {
        let mut commands: Vec<String> = Vec::new();
        for bundle in &bundles {
            for command in &bundle.check_commands {
                if !commands.contains(command) {
                    commands.push(command.clone());
                }
            }
        }
        commands
    };
    let check_dir = if guard.path.join(&subdir).is_dir() {
        guard.path.join(&subdir)
    } else {
        guard.path.clone()
    };
    let ids_label: Vec<String> = targets.iter().map(|o| o.id.clone()).collect();
    run_post_merge_checks(&check_dir, &check_commands, &ids_label, cancel.as_ref())?;
    if workspace_fingerprint(&first_root) != fingerprint {
        return Err(
            "合并验证期间项目文件又发生了变化，为安全起见没有写入；副本已保留，请重新执行 `/tasks apply`。"
                .to_string(),
        );
    }
    apply_all_to_target(&first_root, &bundles)?;

    let file_count: usize = bundles.iter().map(|b| b.files.len()).sum();
    let check_note = if check_commands.is_empty() {
        "未配置合并后检查命令（可用 `--check \"<命令>\"` 指定），本次已完成冲突检查。".to_string()
    } else {
        format!("合并后 {} 条检查命令已通过。", check_commands.len())
    };
    let mut cleaned = 0usize;
    let mut cleanup_notes = Vec::new();
    for target in &targets {
        match cleanup_copy(target) {
            Ok(()) => cleaned += 1,
            Err(error) => cleanup_notes.push(format!("`{}` 清理残留（{}）", target.id, error)),
        }
    }
    let mut summary = format!(
        "已放进你的项目：{} 个副本（涉及 {} 个文件改动）已合回 {}。\n{}\n已删除 {} 个隔离副本。",
        targets.len(),
        file_count,
        first_root.display(),
        check_note,
        cleaned,
    );
    if !cleanup_notes.is_empty() {
        summary.push_str(&format!(
            "\n注意：部分副本目录清理未完成，可再运行 `/tasks discard <id>`：{}",
            cleanup_notes.join("；")
        ));
    }
    Ok(summary)
}

fn cleanup_copy(ownership: &WorkspaceOwnership) -> Result<(), String> {
    cleanup_ownership(ownership).map_err(|e| e.to_string())?;
    let record = ownership.record_path();
    if record.exists() {
        std::fs::remove_file(&record).map_err(|e| e.to_string())?;
    }
    remove_handoff_sidecar(&ownership.state_dir, &ownership.id).map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn discard_isolated_copy(scope: &HandoffScope, id: &str) -> Result<String, String> {
    let all = scope.all_ownership();
    let ownership = resolve_unique(&all, id)?;
    let path = ownership
        .worktree_path
        .clone()
        .unwrap_or_else(|| ownership.workspace_root.clone());
    cleanup_copy(ownership)?;
    Ok(format!(
        "已丢弃副本 `{}` 并删除目录 {}（未改动你的项目）。",
        ownership.id,
        path.display()
    ))
}

pub(super) fn isolated_auto_apply_from_value(value: &serde_json::Value) -> bool {
    value
        .pointer("/workbench/subagentAutoApply")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
        || value
            .pointer("/subagents/autoApply")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
}

fn isolated_auto_apply_enabled(settings_manager: &kiana_config::settings::SettingsManager) -> bool {
    isolated_auto_apply_from_value(settings_manager.resolved().value())
}

/// 任务结束时模型可见的隔离改动说明（issue #288 要点 1、2）。
pub(crate) fn isolation_outcome_notice(isolation: &WorkIsolation) -> String {
    if !isolation.retained {
        if let Some(error) = &isolation.retain_error {
            return format!("\n\n隔离副本保留失败：{error}（目录 {}）。", isolation.path);
        }
        return format!(
            "\n\n隔离工作区（{}）没有留下待合入改动，已自动清理。",
            isolation.path
        );
    }
    let count = isolation
        .delta
        .as_ref()
        .map(|summary| summary.changed_files.len());
    let changed_line = match count {
        Some(n) if n > 0 => format!("改了 {n} 个文件，{PENDING_ISOLATION_BANNER}。"),
        Some(_) => format!("隔离副本里有已提交或未跟踪改动，{PENDING_ISOLATION_BANNER}。"),
        None => format!("隔离副本有改动（暂未统计文件数），{PENDING_ISOLATION_BANNER}。"),
    };
    let id_hint = handoff_id_for_path(Path::new(&isolation.path))
        .map(|id| format!("副本编号：`{id}`\n"))
        .unwrap_or_else(|| format!("副本目录：`{}`\n", isolation.path));
    format!(
        "\n\n{changed_line}\n\
         {id_hint}\
         - 放进项目：`/tasks apply <编号>`（可用 `/tasks` 查看完整编号；放进来前会检查冲突与合并后测试，不覆盖你未提交的改动）\n\
         - 先看差异：`/tasks diff <编号>`\n\
         - 丢掉：`/tasks discard <编号>`\n\
         如果提示与未提交改动冲突，可以把冲突位置交给助手解决后再合。设置 `workbench.subagentAutoApply: true` 可在没有冲突时自动放进项目。"
    )
}

fn handoff_id_for_path(path: &Path) -> Option<String> {
    let canonical = std::fs::canonicalize(path).ok()?;
    let mut cursor = Some(canonical.as_path());
    while let Some(dir) = cursor {
        let is_state_layout = dir
            .parent()
            .and_then(Path::file_name)
            .map(|p| p == "worktrees" || p == "clones")
            .unwrap_or(false);
        if is_state_layout
            && let Some(name) = dir.file_name().map(|n| n.to_string_lossy().into_owned())
            && is_valid_id(&name)
        {
            return Some(name);
        }
        cursor = dir.parent();
    }
    None
}

/// 开启「没有冲突就自动放进来」时，在 task 回执生成后自动尝试合回。
pub(crate) async fn maybe_auto_apply(
    session: &AgentSession,
    report: &mut crate::subagent::TaskOutcome,
    isolation: Option<WorkIsolation>,
) {
    if !isolated_auto_apply_enabled(&session.settings_manager()) {
        return;
    }
    let Some(isolation) = isolation.filter(|i| i.retained) else {
        return;
    };
    let cwd = PathBuf::from(session.session_manager().get_cwd());
    let copy_path = PathBuf::from(&isolation.path);
    let result = tokio::task::spawn_blocking(move || {
        let scope = HandoffScope::from_cwd(&cwd);
        match handoff_id_for_path(&copy_path) {
            Some(id) => apply_isolated_copies(&scope, &[id], &[], None),
            None => Err("找不到副本编号，已保留副本供手动处理。".to_string()),
        }
    })
    .await
    .unwrap_or_else(|error| Err(format!("自动合入任务异常：{error}")));

    match result {
        Ok(summary) => {
            report.content = without_pending_notice(&report.content, &isolation.path);
            report.content.push_str(&format!(
                "\n\n自动合入（已开启 workbench.subagentAutoApply）：{summary}"
            ));
            report.details["isolationApply"] =
                serde_json::json!({"applied": true, "summary": summary});
        }
        Err(error) => {
            report.content.push_str(&format!(
                "\n\n自动放进项目没有成功（副本已保留，项目未被部分写入）：{error}"
            ));
            report.details["isolationApply"] =
                serde_json::json!({"applied": false, "error": error});
            if error.contains("合并后没有通过") {
                report.is_error = true;
            }
        }
    }
}

fn without_pending_notice(content: &str, path: &str) -> String {
    let kept: Vec<&str> = content
        .split("\n\n")
        .filter(|block| {
            !(block.contains(PENDING_ISOLATION_BANNER)
                && (block.contains(path) || block.contains("副本编号")))
        })
        .collect();
    kept.join("\n\n")
}

/// 执行 `/tasks <args...>` 的副本子命令（未知参数返回 `Err("Usage: /tasks")`）。
pub(crate) async fn execute_tasks_subcommand(
    session: &AgentSession,
    args: &str,
) -> Result<String, String> {
    let Some(argv) = split_command_args(args) else {
        return Err("参数引号未闭合。".to_string());
    };
    let cwd = PathBuf::from(session.session_manager().get_cwd());
    tokio::task::spawn_blocking(move || {
        let scope = HandoffScope::from_cwd(&cwd);
        run_tasks_argv(&scope, &argv)
    })
    .await
    .map_err(|error| format!("执行任务子命令失败：{error}"))?
}

pub(super) fn run_tasks_argv(scope: &HandoffScope, argv: &[String]) -> Result<String, String> {
    let Some(command) = argv.first().map(String::as_str) else {
        return Ok(pending_listing(scope));
    };
    match command {
        "diff" if argv.len() == 2 => format_isolated_diff(scope, &argv[1]),
        "discard" if argv.len() >= 2 => {
            let mut lines = Vec::new();
            let mut failed = 0usize;
            for id in &argv[1..] {
                match discard_isolated_copy(scope, id) {
                    Ok(text) => lines.push(text),
                    Err(error) => {
                        failed += 1;
                        lines.push(format!("`{id}`：{error}"));
                    }
                }
            }
            if failed == argv.len() - 1 {
                Err(lines.join("\n"))
            } else {
                Ok(lines.join("\n"))
            }
        }
        "apply" if argv.len() >= 2 => {
            let (ids, checks) = parse_apply_args(&argv[1..])?;
            apply_isolated_copies(scope, &ids, &checks, None)
        }
        "list" if argv.len() == 1 => Ok(pending_listing(scope)),
        _ => Err("Usage: /tasks".to_string()),
    }
}

fn pending_listing(scope: &HandoffScope) -> String {
    let section = format_pending_isolated_section(&list_pending_isolated_copies(scope));
    if section.is_empty() {
        "当前没有未放进项目的隔离副本。".to_string()
    } else {
        section
    }
}

fn parse_apply_args(tokens: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    let mut ids = Vec::new();
    let mut checks = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        if token == "--check" {
            let Some(cmd) = tokens.get(index + 1) else {
                return Err("Usage: /tasks".to_string());
            };
            checks.push(cmd.clone());
            index += 2;
        } else if let Some(cmd) = token.strip_prefix("--check=") {
            if cmd.is_empty() {
                return Err("Usage: /tasks".to_string());
            }
            checks.push(cmd.to_string());
            index += 1;
        } else if token.starts_with('-') {
            return Err("Usage: /tasks".to_string());
        } else {
            ids.push(token.clone());
            index += 1;
        }
    }
    if ids.is_empty() && checks.is_empty() {
        return Err("Usage: /tasks".to_string());
    }
    if ids.is_empty() {
        ids.push("--all".to_string());
    }
    Ok((ids, checks))
}

/// 按空白分词，但保留单引号/双引号内的空格（供 `--check "command"` 使用）。
pub(super) fn split_command_args(input: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some('\'') => current.push(ch),
            Some(_) => {
                if ch == '\\' {
                    if let Some(next) = chars.peek().copied()
                        && (next == '"' || next == '\\')
                    {
                        current.push(chars.next()?);
                    } else {
                        current.push(ch);
                    }
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    in_token = true;
                } else if ch.is_whitespace() {
                    if in_token {
                        out.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else {
                    current.push(ch);
                    in_token = true;
                }
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_token {
        out.push(current);
    }
    Some(out)
}
