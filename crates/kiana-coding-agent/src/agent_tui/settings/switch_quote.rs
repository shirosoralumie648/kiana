use super::*;
use crate::terminal_ui::style::{Hint, Mint, Strong, Text, clip, wrap};
use kiana_session_core::cache_stats::{QuoteRange, SwitchQuote};
use kiana_tui::text::visible_width;

pub(super) struct PendingSwitch {
    model: Model,
    current: Model,
    session_id: String,
    leaf_id: Option<String>,
    effort: Option<Level>,
    persist: bool,
    quote: Option<SwitchQuote>,
    tool_gap: bool,
    displayed: bool,
    // 三档选择带过来的原因说明，确认切换后继续显示，不被通用提示盖掉。
    pub(super) notice: Option<String>,
}

impl Ui {
    pub(in crate::agent_tui) async fn preview_model_switch(
        &mut self,
        model: Model,
        effort: Option<Level>,
        persist: bool,
    ) -> Result<(), String> {
        self.idle()?;
        let Some(current) = readonly_commands::selected_model(&self.session).filter(|current| {
            (current.provider.as_str(), current.id.as_str())
                != (model.provider.as_str(), model.id.as_str())
        }) else {
            return self.commit_model_switch(model, effort, persist).await;
        };
        self.selection.quote = Some(PendingSwitch {
            quote: self.session.model_switch_quote(&model),
            tool_gap: self.session.model_runtime().model_profile(&current).tools == Some(true)
                && self.session.model_runtime().model_profile(&model).tools == Some(false),
            model,
            current,
            session_id: self.session.session_id(),
            leaf_id: self
                .session
                .session_manager()
                .get_leaf_id()
                .map(str::to_owned),
            effort,
            persist,
            displayed: false,
            notice: None,
        });
        Ok(())
    }

    pub(in crate::agent_tui) fn model_quote_pending(&self) -> bool {
        self.selection.quote.is_some()
    }

    pub(in crate::agent_tui) async fn model_quote_key(&mut self, key: &str) -> Result<(), String> {
        let is = |name| matches_key(key, name);
        if is("escape") || is("ctrl+c") || is("n") {
            self.selection.quote = None;
            self.notice = "已取消切换，继续使用当前模型。".into();
            return Ok(());
        }
        if !is("enter")
            || !self
                .selection
                .quote
                .as_ref()
                .is_some_and(|quote| quote.displayed)
        {
            return Ok(());
        }
        let pending = self.selection.quote.take().expect("displayed preview");
        let notice = pending.notice.clone();
        self.idle()?;
        let id = format!("{}/{}", pending.model.provider, pending.model.id);
        let live = model_catalog::lookup(&self.session, &id)?;
        let current = self.session.model();
        let manager = self.session.session_manager();
        if self.session.session_id() != pending.session_id
            || manager.get_leaf_id() != pending.leaf_id.as_deref()
            || current.as_ref() != Some(&pending.current)
            || live != pending.model
        {
            return Err("会话或模型目录已有变化，请重新查看切换报价。".into());
        }
        if self.session.model_switch_quote(&live) != pending.quote {
            self.preview_model_switch(live, pending.effort, pending.persist)
                .await?;
            if let Some(next) = self.selection.quote.as_mut() {
                next.notice = notice.clone();
            }
            if let Some(notice) = notice {
                self.notice = notice;
            }
            return Ok(());
        }
        self.commit_model_switch(live, pending.effort, pending.persist)
            .await?;
        if let Some(notice) = notice {
            self.notice = notice;
        }
        Ok(())
    }

    pub(in crate::agent_tui) fn model_quote_frame(&mut self, cols: usize, rows: usize) -> String {
        let pending = self.selection.quote.as_mut().expect("pending preview");
        let theme = self.theme;
        let width = cols.saturating_sub(2).max(1);
        let identity = |model: &Model| {
            crate::terminal_ui::clean(&format!("{}/{}", model.provider, model.id))
                .replace('\n', " ")
        };
        let heading = format!(
            "切换模型报价 · {}",
            if pending.persist {
                "设为默认"
            } else {
                "仅本会话"
            }
        );
        let actions = "Enter 确认切换    Esc 取消";
        let details = quote_lines(pending.quote.as_ref());
        let mut lines = vec![theme.ink(Strong, &clip(&heading, width))];
        for (label, model) in [("当前", &pending.current), ("候选", &pending.model)] {
            lines.extend(
                wrap(&format!("{label}  {}", identity(model)), width)
                    .into_iter()
                    .map(|line| theme.ink(Text, &line)),
            );
        }
        if let Some(effort) = pending.effort
            && pending.model.reasoning == Some(true)
        {
            lines.push(theme.ink(
                Text,
                &clip(
                    &format!(
                        "推理强度  {}",
                        super::level_name_for(Some(&pending.model), effort)
                    ),
                    width,
                ),
            ));
        }
        for detail in details {
            lines.extend(
                wrap(&detail, width)
                    .into_iter()
                    .map(|line| theme.ink(Text, &line)),
            );
        }
        if pending.tool_gap {
            lines.extend(
                wrap(
                    "目录显示候选不支持工具调用，后续工具任务可能无法继续。",
                    width,
                )
                .into_iter()
                .map(|line| theme.ink(Text, &line)),
            );
        }
        pending.displayed = rows > lines.len() && width >= visible_width(actions);
        if !pending.displayed {
            let note = "请放大终端查看完整报价，Esc 取消。";
            return theme.frame(&wrap(note, width), cols, rows, None);
        }
        let y = lines.len();
        self.hits
            .row(0, y, visible_width("Enter 确认切换"), Target::Key("\r"));
        self.hits.row(
            visible_width("Enter 确认切换    "),
            y,
            visible_width("Esc 取消"),
            Target::Key("\x1b"),
        );
        lines.push(theme.ink(Mint, actions));
        if !self.notice.is_empty() && rows > lines.len() {
            lines.push(theme.ink(Hint, &clip(&self.notice, width)));
        }
        theme.frame(&lines, cols, rows, None)
    }
}

fn usd(range: Option<QuoteRange>) -> String {
    range.map_or_else(
        || "无法估算".into(),
        |range| {
            if (range.max - range.min).abs() < 0.0000001 {
                format!("${:.7}", range.min)
            } else {
                format!("${:.7}–${:.7}", range.min, range.max)
            }
        },
    )
}

fn quote_lines(quote: Option<&SwitchQuote>) -> Vec<String> {
    let mut lines = if let Some(usage) = quote.and_then(|quote| quote.usage) {
        vec![
            format!(
                "上次缓存读取 {} token  ·  切换时按重读前缀 {} token 估算",
                usage.cache_read, usage.prefix
            ),
            format!(
                "每轮新增输入约 {} token  ·  输出约 {} token",
                usage.added_input, usage.output
            ),
        ]
    } else {
        vec!["缓存读取、前缀和新增输入输出 · 无法估算".into()]
    };
    for turns in [1, 3, 5] {
        let row = quote.and_then(|quote| quote.rows.iter().find(|row| row.turns == turns));
        lines.push(format!(
            "余 {turns} 轮  ·  继续 {}  ·  切换 {}",
            usd(row.and_then(|row| row.current_usd)),
            usd(row.and_then(|row| row.next_usd))
        ));
    }
    let payback = match quote {
        Some(quote)
            if quote.rows[0]
                .current_usd
                .zip(quote.rows[0].next_usd)
                .is_some() =>
        {
            match (
                quote.possible_savings_after,
                quote.savings_even_at_upper_bound_after,
            ) {
                (Some(first), Some(turns)) if first < turns => {
                    format!("最早可能 {first} 轮回本；{turns} 轮时，按所算区间换用候选更省。")
                }
                (_, Some(turns)) => format!("预计 {turns} 轮时，切换费用区间均划算。"),
                (Some(turns), _) => format!("最早可能在 {turns} 轮回本，取决于缓存命中。"),
                _ if quote.rows[2]
                    .current_usd
                    .zip(quote.rows[2].next_usd)
                    .is_some() =>
                {
                    "在所算的 1–5 轮内未显示回本。".into()
                }
                _ => "余下轮次的回本时间无法估算。".into(),
            }
        }
        _ => "回本时间无法估算，可能缺少价格、缓存或同模型用量。".into(),
    };
    lines.push(payback);
    lines.push("按当前可见会话和本地价格估算，每轮按一次请求，不含额外工具调用。".into());
    lines
}
