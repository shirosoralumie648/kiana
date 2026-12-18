//! Command and conversation menus own their current hit regions.
use super::*;
use crate::terminal_ui::style::*;
use kiana_tui::text::visible_width;

fn command_hint(query: &str) -> &'static str {
    if query.contains('\n') {
        "  Enter 执行命令   检测到换行，等待确认"
    } else {
        "  Enter 执行命令"
    }
}

impl Ui {
    pub(super) fn picker_lines(
        &self,
        kind: Picker,
        w: usize,
        cap: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> Vec<String> {
        if cap == 0 {
            return vec![];
        }
        let t = self.theme;
        let items = self.choices();
        if self.sessions.loading() {
            return vec![t.ink(Hint, "  正在读取本项目会话…")];
        }
        if items.is_empty()
            && self.query.text.is_empty()
            && matches!(kind, Picker::Sessions | Picker::Fork)
        {
            let tip = if kind == Picker::Fork {
                "还没有可用的分支起点"
            } else {
                "当前项目还没有保存的会话"
            };
            return vec![t.ink(Hint, &format!("  {tip}  ·  Esc 返回"))];
        }
        if items.is_empty() && kind == Picker::Models && self.query.text.is_empty() {
            return wrap(
                "尚无可用模型。Ctrl+R 刷新目录，或在终端运行 kiana auth login --provider 渠道名。",
                w,
            )
            .into_iter()
            .take(cap)
            .enumerate()
            .map(|(offset, s)| {
                let hint = "Ctrl+R 刷新";
                if let Some((prefix, _)) = s.split_once(hint) {
                    hits.row(
                        visible_width(prefix),
                        y + offset,
                        visible_width(hint),
                        Target::Key("\x12"),
                    );
                }
                t.ink(Peach, &s)
            })
            .collect();
        }
        if items.is_empty()
            && self.query.text.is_empty()
            && matches!(kind, Picker::History | Picker::Skills)
        {
            return vec![t.ink(
                Hint,
                if kind == Picker::Skills {
                    "  当前会话没有已加载的技能  ·  Esc 返回"
                } else {
                    "  还没有输入历史  ·  Esc 返回"
                },
            )];
        }
        let name = match kind {
            Picker::Actions => "命令",
            Picker::Models => "选择模型",
            Picker::Effort => "推理强度",
            Picker::Skills => "当前会话技能",
            Picker::History => "输入历史",
            Picker::Files => "项目文件",
            Picker::Sessions => "本项目会话",
            Picker::Fork => "从问题之前创建分支 · 文件保持原状",
        };
        let path = if kind == Picker::Files {
            format!("   ./{}", clip(&self.files.dir, w / 2))
        } else {
            String::new()
        };
        let mut title = format!(
            "  {name}   {} / {}{path}",
            (self.selected + 1).min(items.len()),
            items.len()
        );
        let mut lines = vec![];
        if cap > 1 {
            if kind == Picker::Models {
                for (hint, key) in [("Ctrl+R 刷新", "\x12"), ("Ctrl+O 详情", "\x0f")] {
                    let x = visible_width(&title) + 3;
                    let width = visible_width(hint);
                    if x + width <= w {
                        hits.row(x, y, width, Target::Key(key));
                        title.push_str("   ");
                        title.push_str(hint);
                    }
                }
            }
            lines.push(t.ink(Hint, &title))
        }
        if kind == Picker::Actions && self.query.text.contains(char::is_whitespace) {
            hits.row(2, y + lines.len(), 14, Target::Key("\r"));
            lines.push(t.ink(Mint, command_hint(&self.query.text)));
        } else {
            hits.choices(
                y + lines.len(),
                self.selected,
                items.len(),
                cap - lines.len(),
                Target::Choice,
            );
            lines.extend(menu::choices(
                t,
                &items,
                self.selected,
                w,
                cap - lines.len(),
            ))
        }
        lines
    }
}
