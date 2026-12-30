//! Keep settings controls in the same frame as the selected row. Only
//! visible controls own click targets, including in a narrow terminal.
use super::*;
use crate::terminal_ui::style::*;
use kiana_tui::text::visible_width;

#[path = "render/slider.rs"]
mod slider;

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
        let selected_model = model
            .then(|| items.get(self.selected))
            .flatten()
            .filter(|row| slider::is_model(row));
        let efforts = selected_model.and_then(|row| self.selection.efforts.get(&row.id));
        let show_slider = effort_slider_shown(
            cap,
            selected_model.is_some(),
            self.feed.model_list.vision_only,
        );
        let show_names = cap > 4 && show_slider && efforts.is_some();
        let reserve = usize::from(cap > 1) + usize::from(show_slider) + usize::from(show_names);
        if cap > reserve + 1 {
            let name = if model {
                self.locale.text("native.agent.model_title")
            } else {
                self.locale.text("native.agent.permissions_title")
            };
            // The provider wizard is an action, not a model. Filtering
            // may remove it or move it away from the first position.
            let mut title = if model
                && items
                    .get(self.selected)
                    .is_some_and(|item| item.id == upstream::ADD)
            {
                format!("  {name} · {}", self.locale.text("native.agent.model_add"))
            } else {
                let count = |slice: &[Choice]| {
                    slice
                        .iter()
                        .filter(|item| {
                            !model
                                || !matches!(item.id.as_str(), upstream::ADD | selection::SHOW_ALL)
                        })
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
        if model && self.feed.model_list.vision_only && items.is_empty() {
            lines.push(t.ink(Hint, &clip(EMPTY_VISION_PICKER_MESSAGE, w)));
        }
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
                        &format!(" {icon} ! 跳过权限检查  已禁用 · disableBypassPermissionsMode"),
                        w,
                    ),
                );
            }
        }
        if show_slider {
            if let Some(efforts) = efforts {
                lines.push(slider::line(
                    efforts,
                    t,
                    self.selection.focus_effort,
                    w,
                    hits,
                    y + lines.len(),
                ));
                if show_names {
                    lines.push(slider::names(efforts, t, w, hits, y + lines.len()));
                }
            } else {
                lines.push(slider::unsupported(t, w));
            }
        }
        if cap > 1 {
            lines.push(self.scope_line(w, hits, y + lines.len()));
        }
        lines
    }

    // Hit regions for shortcuts require a fully displayed key label. Keep
    // Enter clickable even when CJK text leaves only a few columns.
    pub(in crate::agent_tui) fn model_hint(&self, width: usize) -> &'static str {
        if self.feed.model_list.vision_only {
            return [
                "↑↓ 选模型  Enter 仅本会话切换  Esc 返回",
                "Enter 仅本会话切换",
                "Enter 切换",
            ]
            .into_iter()
            .find(|s| visible_width(s) <= width)
            .unwrap_or("Esc");
        }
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
        if self.feed.model_list.vision_only {
            return self
                .theme
                .ink(Mint, &clip("仅本会话切换 · 原图保留，不改默认模型", w));
        }
        let temporary = self.locale.text("native.agent.model_temporary");
        let default = self.locale.text("native.agent.model_default");
        // 两个选项连同标记和间隔在当前语言下实际占用的列数。
        let options = 2 + visible_width(&temporary) + 3 + 2 + visible_width(&default);
        if options > w {
            hits.row(0, y, w, Target::Key("\t"));
            let scope = if self.selection.save {
                &default
            } else {
                &temporary
            };
            return self.theme.ink(Peach, &clip(&format!("Tab · {scope}"), w));
        }
        let mut line = if options + 8 <= w {
            "  Tab   ".to_owned()
        } else if options + 4 <= w {
            "Tab ".to_owned()
        } else {
            String::new()
        };
        for (save, text) in [(false, temporary), (true, default)] {
            if save {
                line.push_str("   ");
            }
            let active = save == self.selection.save;
            let label = format!("{} {}", if active { "●" } else { "○" }, text);
            let x = visible_width(&line);
            if x + visible_width(&label) <= w {
                hits.row(x, y, visible_width(&label), Target::Scope(save));
            }
            line.push_str(&self.theme.ink(if active { Mint } else { Hint }, &label));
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
