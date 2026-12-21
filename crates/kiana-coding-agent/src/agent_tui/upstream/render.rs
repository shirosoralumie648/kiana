//! Render the same visible window for the mouse and keyboard. Secret input
//! is kept out of the ordinary editor, including its selection and undo state.
use super::*;
use crate::terminal_ui::{clean, style::*};

impl Wizard {
    fn connection(&self) -> Vec<Choice> {
        let auth = if self.no_key {
            "无需密钥"
        } else {
            "API 密钥"
        };
        let placeholder = if self.no_key {
            "无需填写"
        } else if self.secret.key.is_some() {
            "••••••••"
        } else if self.previous.is_some() {
            "留空沿用原密钥（仅原地址）"
        } else {
            "粘贴密钥，输入会隐藏"
        };
        let label = APIS
            .iter()
            .find(|v| v.0 == self.protocol)
            .map_or("", |p| p.1);
        let mut rows = vec![
            Choice::new("0", "渠道名称", &self.name.text),
            Choice::new("1", "服务地址", &self.url.text),
            Choice::new("2", "协议", &format!("‹ {label} ›")),
            Choice::new("3", "认证", &format!("‹ {auth} ›")),
            Choice::new("4", "密钥", placeholder),
            Choice::new("5", "测试连接并获取模型", ""),
        ];
        if self.previous.is_some() {
            rows.push(Choice::new(
                "6",
                "编辑已保存模型",
                &format!("{} 个模型", self.models.len()),
            ));
            rows.push(Choice::new("7", "删除此渠道", "需要确认"));
        } else {
            if let Some((id, label)) = self.login_button() {
                rows.push(Choice::new(
                    "6",
                    label,
                    &format!("{id} · 使用内置渠道，保留自定义配置"),
                ));
            }
            for (i, name) in self.saved.iter().enumerate() {
                rows.push(Choice::new(
                    (self.saved_start() + i).to_string(),
                    "管理已有渠道",
                    name,
                ));
            }
            if self.hosted {
                rows.push(Choice::new(
                    rows.len().to_string(),
                    "kiana · 云端目录",
                    "已登录，查看托管模型",
                ));
            }
        }
        rows
    }
    fn layout(&self) -> (String, Vec<Choice>, &'static str) {
        match self.page {
            Page::Presets => (
                "添加上游 · 选择服务".into(),
                presets()
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let hint = self
                            .accounts
                            .iter()
                            .find(|(item, _)| item.id == p.id)
                            .map_or_else(
                                || p.url.clone(),
                                |(_, method)| format!("{} · API 密钥 · {}", method.label(), p.url),
                            );
                        Choice::new(i.to_string(), &p.name, &hint)
                    })
                    .chain(self.hosted.then(|| {
                        Choice::new(
                            presets().len().to_string(),
                            "kiana · 云端目录",
                            "已登录，查看托管模型",
                        )
                    }))
                    .collect(),
                "↑↓ 选择   Enter 继续   直接输入自定义名称   Esc 返回",
            ),
            Page::Connect => (
                if self.previous.is_some() {
                    format!("编辑上游  ·  {}", self.name.text)
                } else {
                    "添加上游".to_owned()
                },
                self.connection(),
                "↑↓ 选项   ←→ 切换   Enter 继续   Ctrl+U 清空   Esc 返回",
            ),
            Page::Models => {
                let count = self.models.iter().filter(|m| m.selected).count();
                (
                    format!("选择模型  ·  已选 {count} / {}", self.models.len()),
                    self.models
                        .iter()
                        .enumerate()
                        .map(|(i, row)| row.choice(i))
                        .collect(),
                    "空格 勾选   Enter 编辑   Ctrl+A 全选   Ctrl+S 保存   Esc 返回",
                )
            }
            Page::Detail => (
                format!("编辑模型  ·  {}", self.models[self.row].id()),
                self.models[self.row].fields(),
                if self.editing.is_some() {
                    "Enter 确认   Ctrl+U 清空   Esc 放弃"
                } else {
                    "↑↓ 选择字段   Enter 修改   ←→ 切换   Esc 返回"
                },
            ),
            Page::Confirm => (
                format!("上下文长度未知  ·  {}", self.models[self.row].id()),
                ["32K", "128K（推荐）", "200K", "1M", "自己填"]
                    .iter()
                    .enumerate()
                    .map(|(i, label)| Choice::new(i.to_string(), label, ""))
                    .collect(),
                "↑↓ 选择   Enter 确认并保存   Y 使用所选预算   Esc 返回",
            ),
            Page::Delete => (
                format!("删除渠道  ·  {}", self.name.text),
                vec![],
                "Y 确认删除   Esc 取消",
            ),
        }
    }

    fn help(&self) -> String {
        if self.job.is_some() {
            return "正在请求模型列表…  Esc 取消".into();
        }
        match self.page {
            Page::Presets => "选择常见服务或直接输入自定义渠道名称。",
            Page::Connect => match self.focus {
                0 => "仅保存到个人目录 models.d/，名称不能重复。",
                1 => "填写 API 根地址，例如 http://127.0.0.1:8080/v1",
                2 => "协议也可以在模型详情中逐个更改。",
                3 => "本地服务可用方向键切到「无需密钥」。",
                4 => "密钥仅写入凭据存储。更换服务地址需重新填写。",
                _ => "连接测试只读取模型列表。选择模型后才能保存。",
            },
            Page::Detail if self.focus == 6 => "每百万 token 美元价，依次填输入,输出,缓存读,缓存写",
            Page::Detail if self.focus == 4 => "以逗号分隔 off,minimal,low,medium,high,xhigh,max",
            Page::Detail => "字段来源  ·  上游返回 / 参考值 / 你改的 / 未知",
            Page::Confirm => "所选模型中有长度未知的项。之后可在 /model info 里改。",
            Page::Delete => "确认移除本机渠道文件与关联的已保存密钥？",
            Page::Models => "仅保存勾选项。第一个勾选的模型会在当前会话启用。",
        }
        .to_string()
    }

    pub(in crate::agent_tui) fn frame(
        &self,
        t: Theme,
        cols: usize,
        rows: usize,
        hits: &mut Hits<Target>,
    ) -> String {
        let (title, items, keys) = self.layout();
        let mut lines = vec![format!("  {}", t.ink(Strong, &clean(&title)))];
        let width = cols.saturating_sub(4).max(1);
        let editor = self.editing.as_ref().or(match (self.page, self.focus) {
            (Page::Connect, 0) => Some(&self.name),
            (Page::Connect, 1) => Some(&self.url),
            _ => None,
        });
        let cap = rows
            .saturating_sub(4 + usize::from(editor.is_some()))
            .max(1);
        let start = window(self.focus, items.len(), cap);
        for (i, line) in menu::choices(
            t,
            &items,
            self.focus,
            width,
            if items.is_empty() { 0 } else { cap },
        )
        .into_iter()
        .enumerate()
        {
            if self.job.is_none() && self.editing.is_none() && !items.is_empty() {
                hits.row(2, lines.len(), width, Target::Upstream(start + i));
            }
            let line = if self.page == Page::Connect && self.no_key && start + i == 4 {
                t.ink(Hint, "   密钥  无需填写")
            } else {
                line
            };
            lines.push(format!("  {line}"));
        }
        if let Some(editor) = editor {
            let edit = menu::compose(t, editor, "›", "", width, 1, false);
            lines.extend(edit.lines.into_iter().take(1).map(|s| format!("  {s}")));
        }
        let text = if self.error.is_empty() {
            self.help()
        } else {
            clean(&self.error)
        };
        let tone = if self.error.is_empty() { Peach } else { Red };
        for line in wrap(&text, width)
            .into_iter()
            .take(rows.saturating_sub(lines.len() + 1))
        {
            lines.push(format!("  {}", t.ink(tone, &line)));
        }
        lines.resize(rows.saturating_sub(1), String::new());
        let keys = if self.job.is_some() {
            "Esc 取消"
        } else {
            keys
        };
        hits.shortcuts(2, lines.len(), keys, pointer::shortcut);
        lines.push(format!("  {}", t.ink(Hint, keys)));
        t.frame(&lines, cols, rows, None)
    }
}

impl Ui {
    pub(in crate::agent_tui) async fn upstream_click(&mut self, index: usize) {
        let Some(w) = self.upstream.as_mut() else {
            return;
        };
        if w.page == Page::Connect && (index == 0 && w.previous.is_some() || index == 4 && w.no_key)
        {
            return;
        }
        w.focus = index;
        let key = match (w.page, index) {
            (Page::Connect, 0 | 1 | 4) => return,
            (Page::Presets, _) => "\r",
            (Page::Connect, 2 | 3) => "right",
            (Page::Models, _) => " ",
            _ => "\r",
        };
        self.upstream_input(if key == "right" { "\x1b[C" } else { key })
            .await;
    }
}
