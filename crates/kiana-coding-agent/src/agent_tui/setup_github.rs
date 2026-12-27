//! 生成 `.github/workflows/kiana.yml` 的预览草稿。只有用户按 Y 才写，
//! 写前核对原文件未变化，并把密钥放哪说清楚（密钥不进 YAML）。
use super::*;
use crate::terminal_ui::{clean, style::*};
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_policy::{PermissionDecision, PermissionMode, PermissionRequest};
use std::{
    fs,
    path::{Path, PathBuf},
};

const FILE: &str = ".github/workflows/kiana.yml";
const TEMPLATE: &str = include_str!("../../../../examples/github-action/review.yml");
const LIMIT: usize = 64 * 1024;

pub(super) struct Draft {
    path: PathBuf,
    base: Option<String>,
    proposal: String,
    patch: String,
    offset: usize,
    page: usize,
    can_apply: bool,
}

fn existing(path: &Path) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() && meta.len() <= LIMIT as u64 => {
            let text = fs::read_to_string(path).map_err(|_| "无法读取原工作流文件。")?;
            if text.contains('\0') || text.len() > LIMIT {
                return Err("现有工作流文件不是可预览的文本。".into());
            }
            Ok(Some(text))
        }
        _ => Err(".github/workflows/kiana.yml 必须是 64 KiB 以内的普通文本文件。".into()),
    }
}

fn permits(session: &AgentSession, name: &str, path: &Path) -> bool {
    let request =
        PermissionRequest::from_tool_call(name, &json!({"path":path}), session.session_cwd());
    !matches!(
        session.permission_evaluator()(&request),
        Some(PermissionDecision::Deny { .. })
    )
}

fn can_write(session: &AgentSession, path: &Path) -> bool {
    session.permission_mode() != Some(PermissionMode::ReadOnly)
        && permits(session, "write", path)
        && session.settings_manager().is_project_trusted()
        && session.execution_policy().check_write_path(path).is_ok()
}

impl Ui {
    pub(super) fn setup_github(&mut self) -> Result<(), String> {
        self.idle()?;
        if !self.local_project || self.work {
            return Err("请从 Agent 项目目录使用 /setup-github。".into());
        }
        if !self.session.settings_manager().is_project_trusted() {
            return Err("请先使用 /trust 核对项目信任。".into());
        }
        let path = Path::new(&self.cwd).join(FILE);
        if !can_write(&self.session, &path) {
            return Err("当前权限不允许写入 .github/workflows/kiana.yml。".into());
        }
        if !permits(&self.session, "read", &path) {
            return Err("当前权限不允许读取 .github/workflows/kiana.yml。".into());
        }
        let base = existing(&path)?;
        let proposal = TEMPLATE.to_string();
        let patch = if base.as_deref() == Some(proposal.as_str()) {
            "当前内容无需更改。".to_string()
        } else {
            clean(
                &kiana_tools::edit_diff::generate_diff_string(
                    base.as_deref().unwrap_or_default(),
                    &proposal,
                )
                .diff,
            )
        };
        self.setup_github = Some(Draft {
            path,
            base,
            proposal,
            patch,
            offset: 0,
            page: 1,
            can_apply: false,
        });
        Ok(())
    }

    pub(super) async fn setup_github_key(
        &mut self,
        rpc: &mut Rpc,
        key: &str,
    ) -> Result<(), String> {
        let Some(draft) = self.setup_github.as_mut() else {
            return Ok(());
        };
        let is = |s| matches_key(key, s);
        if is("escape") || is("ctrl+c") || is("enter") || matches!(key, "n" | "N") {
            self.setup_github = None;
            self.notice = "已放弃草稿，文件未变。".into();
        } else if matches!(key, "y" | "Y") && draft.can_apply {
            if !can_write(&self.session, &draft.path) {
                return Err("当前权限不允许写入 .github/workflows/kiana.yml。".into());
            }
            if !permits(&self.session, "read", &draft.path) {
                return Err("当前权限不允许读取 .github/workflows/kiana.yml。".into());
            }
            if existing(&draft.path)? != draft.base {
                return Err("原文件已变化，请按 Esc 后重新运行 /setup-github。".into());
            }
            if let Some(parent) = draft.path.parent() {
                fs::create_dir_all(parent).map_err(|_| "无法创建 .github/workflows 目录。")?;
            }
            write_atomic(
                &draft.path,
                draft.proposal.as_bytes(),
                AtomicWriteMode::ProjectShared,
            )
            .map_err(|_| "写入 .github/workflows/kiana.yml 失败，请检查目录权限。")?;
            self.setup_github = None;
            self.feed
                .note(false, "已写入 .github/workflows/kiana.yml。");
            self.reload_project(rpc).await?;
        } else if is("pageup") || is("up") {
            draft.offset = draft
                .offset
                .saturating_sub(if is("up") { 1 } else { draft.page });
        } else if is("pagedown") || is("down") {
            draft.offset = draft
                .offset
                .saturating_add(if is("down") { 1 } else { draft.page });
        }
        Ok(())
    }
}

impl Draft {
    pub(super) fn frame(
        &mut self,
        t: Theme,
        cols: usize,
        rows: usize,
        notice: &str,
        hits: &mut Hits<Target>,
    ) -> String {
        let width = cols.saturating_sub(4).max(1);
        let mut lines = vec![
            format!(
                "  {}",
                t.ink(Strong, ".github/workflows/kiana.yml  ·  写入前预览")
            ),
            format!(
                "  {}",
                t.ink(
                    Hint,
                    "密钥放 GitHub 仓库 Settings → Secrets and variables → Actions：GitHub 加密保存，运行时才注入 ${{ secrets.* }}，fork PR 不传递，不写进 YAML。"
                )
            ),
        ];
        let content = wrap(&self.patch, width);
        self.page = rows.saturating_sub(4).max(1);
        self.offset = self.offset.min(content.len().saturating_sub(self.page));
        for line in content.iter().skip(self.offset).take(self.page) {
            let ink = match line.trim_start().chars().next() {
                Some('+') => Mint,
                Some('-') => Red,
                _ => Text,
            };
            lines.push(format!("  {}", t.ink(ink, line)));
        }
        lines.resize(rows.saturating_sub(1), String::new());
        self.can_apply = !self.proposal.is_empty() && rows >= 6 && width >= 20;
        let keys = if !self.can_apply {
            "Esc 关闭"
        } else {
            "Y 写入   Esc 放弃   ↑↓ 翻阅"
        };
        if notice.is_empty() {
            hits.shortcuts(2, lines.len(), keys, pointer::shortcut);
        }
        lines.push(format!(
            "  {}",
            t.ink(Hint, if notice.is_empty() { keys } else { notice })
        ));
        t.frame(&lines, cols, rows, None)
    }
}
