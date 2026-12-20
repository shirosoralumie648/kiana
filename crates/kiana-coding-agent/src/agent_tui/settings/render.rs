//! Keep settings controls in the same frame as the selected row. Only
//! visible controls own click targets, including in a narrow terminal.
use super::*;
use crate::terminal_ui::style::*;
use kiana_tui::text::visible_width;

impl Ui {
    pub(in crate::agent_tui) fn settings_lines(
        &self,
        kind: Picker,
        items: &[Choice],
        w: usize,
        cap: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> Vec<String> {
        let mut lines = vec![];
        let t = self.theme;
        let model = kind == Picker::Models;
        let efforts = model
            .then(|| items.get(self.selected))
            .flatten()
            .and_then(|row| self.selection.efforts.get(&row.id));
        let reserve = usize::from(cap > 1) + usize::from(cap > 2 && efforts.is_some());
        if cap > reserve + 1 {
            let name = if model {
                "选择模型"
            } else {
                "查看或切换权限"
            };
            // The provider wizard is an action, not a model. Filtering
            // may remove it or move it away from the first position.
            let mut title = if model
                && items
                    .get(self.selected)
                    .is_some_and(|item| item.id == upstream::ADD)
            {
                format!("  {name}   渠道管理")
            } else {
                let count = |slice: &[Choice]| {
                    slice
                        .iter()
                        .filter(|item| !model || item.id != upstream::ADD)
                        .count()
                };
                let selected = count(&items[..(self.selected + 1).min(items.len())]);
                format!("  {name}   {selected} / {}", count(items))
            };
            if !model {
                let n = self.session.permission_session_allow_count();
                if n > 0 {
                    title.push_str(&format!("   本会话已允许 {n} 项"));
                    if self.session.permission_shell_network_allowed() {
                        title.push_str("（含联网）");
                    }
                }
            }
            let tools: &[(&str, &str)] = if model {
                &[("Ctrl+R 刷新", "\x12"), ("Ctrl+O 详情", "\x0f")]
            } else {
                &[("Ctrl+O 权限与沙箱报告", "\x0f")]
            };
            for &(hint, key) in tools {
                let x = visible_width(&title) + 3;
                if x + visible_width(hint) <= w {
                    hits.row(x, y, visible_width(hint), Target::Key(key));
                    title.push_str("   ");
                    title.push_str(hint);
                }
            }
            lines.push(t.ink(Hint, &clip(&title, w)));
        }
        let start = lines.len();
        let shown = cap - reserve - start;
        hits.choices(y + start, self.selected, items.len(), shown, Target::Choice);
        lines.extend(menu::choices(t, items, self.selected, w, shown));
        if !model && self.bypass_disabled() {
            let first = window(self.selected, items.len(), shown);
            if let Some(i) = items.iter().position(|row| row.id == "bypass")
                && i >= first
                && i - first < shown
            {
                let icon = if self.selected == i { "›" } else { " " };
                lines[start + i - first] = t.ink(
                    Rule,
                    &clip(
                        &format!(" {icon} 跳过权限检查  已禁用 · disableBypassPermissionsMode"),
                        w,
                    ),
                );
            }
        }
        if cap > 2
            && let Some(efforts) = efforts
        {
            lines.push(self.effort_line(efforts, w, hits, y + lines.len()));
        }
        if cap > 1 {
            lines.push(self.scope_line(w, hits, y + lines.len()));
        }
        lines
    }

    // Hit regions for shortcuts require a fully displayed key label. Keep
    // Enter clickable even when CJK text leaves only a few columns.
    pub(in crate::agent_tui) fn model_hint(&self, width: usize) -> &'static str {
        let labels = if self.has_effort_choice() {
            [
                "↑↓ 模型   ←→ 强度   Tab 保存范围   Enter 确认   Esc 返回",
                "↑↓ 模型  ←→ 强度  Enter 确认",
                "↑↓  ←→  Tab  Enter",
            ]
        } else {
            [
                "↑↓ 模型   Tab 保存范围   Enter 确认   Esc 返回",
                "↑↓ 模型  Tab 范围  Enter 确认",
                "↑↓  Tab  Enter  Esc",
            ]
        };
        labels
            .into_iter()
            .find(|s| visible_width(s) <= width)
            .unwrap_or("Enter  Esc")
    }

    fn scope_line(&self, w: usize, hits: &mut Hits<Target>, y: usize) -> String {
        if w < 23 {
            hits.row(0, y, w, Target::Key("\t"));
            return self.theme.ink(
                Peach,
                if self.selection.save {
                    "Tab · 设为默认"
                } else {
                    "Tab · 仅本会话"
                },
            );
        }
        let mut line = match w {
            31.. => "  Tab   ".to_owned(),
            27.. => "Tab ".to_owned(),
            _ => String::new(),
        };
        for (save, text) in [(false, "仅本会话"), (true, "设为默认")] {
            if save {
                line.push_str("   ");
            }
            let active = save == self.selection.save;
            let label = format!("{} {text}", if active { "●" } else { "○" });
            let x = visible_width(&line);
            if x + visible_width(&label) <= w {
                hits.row(x, y, visible_width(&label), Target::Scope(save));
            }
            line.push_str(&self.theme.ink(if active { Mint } else { Hint }, &label));
        }
        line
    }

    fn effort_line(
        &self,
        options: &Efforts,
        w: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> String {
        let t = self.theme;
        let title = if self.selection.focus_effort {
            "› 推理强度"
        } else {
            "  推理强度"
        };
        let mut line = t.ink(
            if self.selection.focus_effort {
                Mint
            } else {
                Hint
            },
            title,
        );
        let names: Vec<_> = options.levels.iter().copied().map(level_name).collect();
        let all =
            visible_width(title) + names.iter().map(|s| visible_width(s) + 4).sum::<usize>() <= w;
        if !all {
            let level = format!("‹ {} ›", names[options.selected]);
            let x = if w >= 24 { visible_width(&line) + 2 } else { 0 };
            if x == 0 {
                line.clear();
            } else {
                line.push_str("  ");
            }
            hits.row(x, y, 1, Target::Key("\x1b[D"));
            hits.row(x + visible_width(&level) - 1, y, 1, Target::Key("\x1b[C"));
            line.push_str(&t.ink(Mint, &level));
            return line;
        }
        for (idx, name) in names.iter().enumerate() {
            let selected = idx == options.selected;
            let label = if selected {
                format!("[{name}]")
            } else {
                format!(" {name} ")
            };
            let x = visible_width(&line) + 2;
            hits.row(x, y, visible_width(&label), Target::Effort(idx));
            line.push_str("  ");
            line.push_str(&t.ink(if selected { Mint } else { Text }, &label));
        }
        line
    }

    pub(in crate::agent_tui) fn bypass_frame(&mut self, cols: usize, rows: usize) -> String {
        let w = cols.saturating_sub(2).max(1);
        let t = self.theme;
        let title = if self.selection.save {
            "把跳过权限检查设为默认？"
        } else {
            "本会话跳过权限检查？"
        };
        let mut lines = vec![center(&t.ink(Red, title), w), String::new()];
        let message = "将放行所有工具调用，不再逐次询问。命令可能删除文件或发送数据。显式拒绝规则和沙箱限制仍生效。";
        lines.extend(
            wrap(message, w.min(62))
                .iter()
                .map(|s| center(&t.ink(Text, s), w)),
        );
        if self.selection.save {
            lines.extend(
                wrap("新会话也会使用这一默认权限。", w)
                    .iter()
                    .map(|s| center(&t.ink(Peach, s), w)),
            );
        }
        let actions = "Esc 取消     Y 确认跳过";
        if w < visible_width(actions).max(visible_width(title)) || rows < lines.len() + 2 {
            self.selection.bypass = Confirmation::Requested;
            return t.frame(&wrap("请放大终端核对权限，Esc 取消", w), cols, rows, None);
        }
        let pad = (rows - lines.len() - 2) / 2;
        let mut out = vec![String::new(); pad];
        out.append(&mut lines);
        out.push(String::new());
        let x = (w - visible_width(actions)) / 2;
        self.hits
            .row(x, out.len(), visible_width("Esc 取消"), Target::Key("\x1b"));
        self.hits.row(
            x + visible_width("Esc 取消     "),
            out.len(),
            visible_width("Y 确认跳过"),
            Target::Key("y"),
        );
        out.push(center(&t.ink(Strong, actions), w));
        self.selection.bypass = Confirmation::Displayed;
        t.frame(&out, cols, rows, None)
    }
}
