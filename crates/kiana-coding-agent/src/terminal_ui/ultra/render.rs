use super::*;
use crate::terminal_ui::{
    mouse::Hits,
    style::{Blue, Hint, Mint, Peach, Strong, Theme, clip, fill, wrap},
};
use kiana_session::{fleet::AgentStatus, work_pm_v2::terminal_compare::Progress};
use kiana_tui::text::visible_width;
const LABELS: [&str; 3] = ["假设", "证伪条件", "做法"];

fn status(s: AgentStatus) -> &'static str {
    match s {
        AgentStatus::Queued => "排队中",
        AgentStatus::Running => "运行中",
        AgentStatus::Pausing | AgentStatus::Paused => "已暂停",
        AgentStatus::Cancelling => "停止中",
        AgentStatus::Completed => "已完成",
        AgentStatus::Failed => "失败",
        AgentStatus::Cancelled => "已停止",
        AgentStatus::HandedOff => "已移交",
    }
}
fn summary(item: &Progress) -> String {
    let s = &item.state;
    format!(
        "{} · ${:.4} · {} token",
        status(s.status),
        s.cost_usd,
        s.tokens
    )
}
fn step(item: &Progress) -> String {
    if let Some(current) = &item.state.current_tool {
        return format!("正在执行 {current}");
    }
    if let Some(last) = &item.read.latest_exec {
        let exit = last
            .exit_code
            .map(|n| format!(" · 退出码 {n}"))
            .unwrap_or_default();
        return format!("{}{} · {}", last.tool, exit, last.summary);
    }
    if item.state.status.is_terminal() {
        "无工具记录".into()
    } else {
        "等待模型响应".into()
    }
}
fn report(item: &Progress) -> String {
    item.read
        .receipt
        .as_ref()
        .map(|r| {
            let mut text = r.conclusion.clone();
            for risk in &r.unknowns_and_risks {
                text.push_str(" · ");
                text.push_str(risk);
            }
            kiana_core::redact::redact(&text, &[])
        })
        .unwrap_or_else(|| "未报告".into())
}

impl View {
    fn actions(&self) -> &'static str {
        if self.confirmation.is_some() {
            return "Y 确认  Esc 取消  PgUp/PgDn 翻页";
        }
        if self.edit.is_some() {
            return "Enter 保存并继续  Esc 取消当前项";
        }
        if self.cleaned {
            return "Enter 返回";
        }
        if self.comparison.is_none() {
            return "Enter 核对  ↑↓ 选择  E 编辑  A 增加  D 删除  B 预算  Esc 放弃";
        }
        if self.job.is_some() {
            return if self.activity == RUNNING {
                "↑↓ 选择  Ctrl+C 停止  Esc 后台运行  PgUp/PgDn 翻页"
            } else {
                "Esc 隐藏"
            };
        }
        if self.review.is_some() && self.adopted.is_none() {
            "Enter 采用这个  C 全部清理  ↑↓ 选择  PgUp/PgDn 翻页  Esc 隐藏  R 保留并关闭"
        } else {
            "C 全部清理  ↑↓ 选择  PgUp/PgDn 翻页  R 保留并关闭  Esc 隐藏"
        }
    }

    fn columns(&self, index: usize, progress: &[Progress]) -> Vec<String> {
        let candidate = &self.draft.candidates[index];
        let marker = if index == self.selected { "›" } else { " " };
        let mut lines = vec![format!("{marker} 方案 {}", index + 1)];
        if self.comparison.is_none() {
            for (i, label) in LABELS.iter().enumerate() {
                lines.push(format!("{label} · {}", candidate.field(i)));
            }
            return lines;
        }
        if let Some(p) = progress.iter().find(|p| p.index == Some(index)) {
            lines.push(summary(p));
            lines.push(step(p));
            lines.push(format!("测试与交付 · {}", report(p)));
            if let Some(review) = &self.review {
                lines.push(match review.change(index) {
                    Ok(c) if c.files.is_empty() => "无改动".into(),
                    Ok(c) => format!("{} 项改动 · {}", c.files.len(), c.summary),
                    Err(reason) => reason.to_owned(),
                })
            }
        } else {
            lines.push("尚未派出".into())
        }
        lines
    }

    fn details(&self, t: Theme, w: usize, progress: &[Progress], lines: &mut Vec<String>) {
        if let Some(reviewer) = progress.iter().find(|p| p.index.is_none()) {
            lines.push(t.ink(Hint, &clip(&format!("只读评审 · {}", summary(reviewer)), w)));
        }
        if let Some(review) = &self.review {
            let choice = review
                .preferred()
                .map(|i| format!("方案 {}", i + 1))
                .unwrap_or_else(|| "暂不推荐".into());
            lines.push(t.ink(Mint, &format!("评审推荐 · {choice}")));
            lines.extend(wrap(&format!("理由 · {}", review.decision.rationale), w));
            if !review.decision.falsified_hypotheses.is_empty() {
                lines.extend(wrap(
                    &format!(
                        "已证伪 · {}",
                        review.decision.falsified_hypotheses.join("、")
                    ),
                    w,
                ));
            }
        }
        if let Some(hash) = &self.adopted {
            lines.push(t.ink(
                Mint,
                &format!(
                    "已合并到 {} · {}",
                    clean(&self.base.branch),
                    &hash[..hash.len().min(12)]
                ),
            ));
        }
        let index = self.selected;
        let candidate = &self.draft.candidates[index];
        lines.push(t.ink(Strong, &format!("方案 {} 详情", index + 1)));
        if self.comparison.is_none() {
            for (i, label) in LABELS.iter().enumerate() {
                lines.extend(wrap(&format!("{label} · {}", candidate.field(i)), w));
            }
        } else if let Some(item) = progress.iter().find(|p| p.index == Some(index)) {
            if let Some(path) = &item.state.worktree {
                lines.extend(wrap(&format!("工作树 · {}", path.display()), w))
            }
            if let Some(review) = &self.review
                && let Ok(c) = review.change(index)
            {
                lines.extend(wrap(
                    &format!("改动 · {}  {}", c.summary, c.files.join("、")),
                    w,
                ));
            }
            lines.extend(wrap(&format!("步骤 · {}", step(item)), w));
            lines.extend(wrap(&format!("测试与交付报告 · {}", report(item)), w));
        }
    }
    fn confirmation(&self, what: Confirm) -> Vec<String> {
        match what {
            Confirm::Start=>vec![
                "确认启动比较？将从当前提交创建独立工作树并请求模型。未提交的修改不会带入。".into(),
                format!("目标 · {}",self.draft.goal),
                format!("渠道与模型 · {}",self.draft.model),
                self.draft.quote()
            ],
            Confirm::Adopt=>{
                let mut result=vec![format!("确认采用方案 {}？创建提交并快进当前分支。冲突时停止。",self.selected+1)];
                if let Some(review)=&self.review && let Ok(c)=review.change(self.selected) {
                    result.push(c.summary.clone());
                    result.extend(c.files.iter().cloned());
                }
                result
            }
            Confirm::Clean=>vec!["确认全部清理？将删除本次比较的所有候选工作树和其中未采用的改动。已合并的提交保留。".into()]
        }
    }
    fn table<T>(
        &mut self,
        t: Theme,
        rows: usize,
        lines: &mut Vec<String>,
        hits: &mut Hits<T>,
        key: fn(&'static str) -> T,
    ) {
        let w = hits.width();
        let v = self;
        let progress = v
            .comparison
            .as_ref()
            .map(Comparison::progress)
            .unwrap_or_default();
        let n = v.draft.candidates.len();
        let per_row = (w / 32).clamp(1, n);
        let width = (w.saturating_sub(per_row - 1) / per_row).max(1);
        let mut body = vec![];
        let mut regions = vec![];
        for start in (0..n).step_by(per_row) {
            let cols = (start..(start + per_row).min(n))
                .map(|i| v.columns(i, &progress))
                .collect::<Vec<_>>();
            let height = cols.iter().map(Vec::len).max().unwrap_or_default();
            for col in 0..cols.len() {
                regions.push((col * (width + 1), body.len(), height, start + col));
            }
            for row in 0..height {
                let cells = cols
                    .iter()
                    .enumerate()
                    .map(|(col, column)| {
                        let text = column.get(row).map(String::as_str).unwrap_or("");
                        let cell = fill(&clip(text, width), width);
                        if row == 0 {
                            t.ink(
                                if start + col == v.selected {
                                    Mint
                                } else {
                                    Blue
                                },
                                &cell,
                            )
                        } else {
                            cell
                        }
                    })
                    .collect::<Vec<_>>();
                body.push(cells.join(" "));
            }
        }
        body.push(t.rule(w));
        v.details(t, w, &progress, &mut body);
        let height = rows.saturating_sub(lines.len() + 2);
        v.scroll = v.scroll.min(body.len().saturating_sub(height));
        for (x, y, h, index) in regions {
            let bottom = (y + h).min(v.scroll + height);
            let top = y.max(v.scroll);
            if bottom > top {
                hits.area(
                    x,
                    lines.len() + top - v.scroll,
                    width,
                    bottom - top,
                    key(["1", "2", "3", "4"][index]),
                );
            }
        }
        lines.extend(body.into_iter().skip(v.scroll).take(height));
    }
}

impl Panel {
    pub(crate) fn frame<T>(
        &mut self,
        t: Theme,
        cols: usize,
        rows: usize,
        hits: &mut Hits<T>,
        key: fn(&'static str) -> T,
    ) -> Option<String> {
        let v = self.view.as_mut().filter(|v| !v.hidden)?;
        let w = cols.saturating_sub(1).max(2);
        *hits = Hits::new(w, rows);
        let mut lines = vec![t.brand(&format!("Ultra-Work  ·  {}", v.activity))];
        let branch = format!(
            "{} @ {} · {}",
            v.base.branch,
            &v.base.head[..v.base.head.len().min(10)],
            v.base.root.display()
        );
        let mut cursor = None;
        let mut actions = v.actions();
        v.painted = false;
        if let Some(edit) = &v.edit {
            let heading = edit
                .field
                .map(|i| format!("方案 {} · 编辑{}", v.selected + 1, LABELS[i]))
                .unwrap_or_else(|| "编辑预算上限 · USD".into());
            lines.push(t.ink(Strong, &heading));
            let editor = edit.text.lines(w, rows.saturating_sub(5).max(1));
            cursor = Some((editor.cursor.0, editor.cursor.1 + lines.len()));
            lines.extend(editor.lines);
        } else if let Some(what) = v.confirmation {
            let mut content = wrap(&branch, w);
            for s in v.confirmation(what) {
                content.extend(wrap(&s, w))
            }
            let height = rows.saturating_sub(4);
            let end = content.len().saturating_sub(height);
            v.scroll = v.scroll.min(end);
            lines.extend(content.into_iter().skip(v.scroll).take(height));
            v.painted = w >= 32 && height >= 3 && v.scroll == end;
            let message = if w < 32 || height < 3 {
                "请放大终端核对。"
            } else if !v.painted {
                "PgDn 翻至末尾核对后可确认。"
            } else {
                "请先核对以上内容，按下方按钮确认。"
            };
            lines.push(t.ink(Peach, message));
            if !v.painted {
                actions = "PgUp/PgDn 翻页  Esc 取消"
            }
        } else {
            lines.push(t.ink(Hint, &clip(&branch, w)));
            lines.push(t.ink(Strong, &clip(&format!("目标 · {}", v.draft.goal), w)));
            lines.extend(wrap(&v.draft.quote(), w));
            v.table(t, rows, &mut lines, hits, key);
        }
        lines.truncate(rows.saturating_sub(2));
        lines.resize(rows.saturating_sub(2), String::new());
        if v.notice.is_empty() {
            lines.push(t.ink(
                Hint,
                if v.comparison.is_some() {
                    "报告来自候选，请核对测试命令与退出码。隐藏后输入 /ultra 返回。"
                } else {
                    "本地起草 · 尚未请求模型  ·  PgUp/PgDn 翻页"
                },
            ));
        } else {
            lines.push(t.ink(Peach, &clip(&v.notice, w)));
        }
        let mut x = 0;
        for item in actions.split("  ") {
            let label = item.split(' ').next().unwrap_or_default();
            let shortcut = match label {
                "Y" => Some("y"),
                "C" => Some("c"),
                "R" => Some("r"),
                "E" => Some("e"),
                "A" => Some("a"),
                "D" => Some("d"),
                "B" => Some("b"),
                "Ctrl+C" => Some("\x03"),
                _ => mouse::key(label),
            };
            let size = visible_width(item);
            if let Some(input) = shortcut
                && x + size <= w
            {
                hits.row(x, lines.len(), size, key(input))
            }
            x += size + 2;
        }
        lines.push(t.ink(Strong, actions));
        Some(t.frame(&lines, cols, rows, cursor))
    }
}
