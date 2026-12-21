//! Local-only review. The search editor, matches and opened body are owned
//! by this picker. They never enter the composer, command history or feed.
use super::*;
use crate::terminal_ui::{clean, style::*};
use kiana_session::MemoryScope;
use kiana_session::memory_admin::{
    MemoryAdminError,
    literal_search::{MemoryLiteralMatch, MemoryLiteralResults},
};

const LIMITS: &str =
    "只查了所选本地记忆。未检查旧会话、备份或远端副本，也无法排除从其他信息推断的可能。";

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Page {
    #[default]
    Scope,
    Query,
    Matches,
    Detail,
    Confirm,
    Result,
}

#[derive(Default)]
pub(super) struct Review {
    page: Page,
    scope: Option<MemoryScope>,
    private: Editor,
    matches: Vec<MemoryLiteralMatch>,
    active: usize,
    text: String,
    offset: usize,
}

fn label(scope: MemoryScope) -> &'static str {
    match scope {
        MemoryScope::Project => "项目记忆",
        MemoryScope::User => "个人记忆",
    }
}

impl Review {
    pub(super) fn placeholder(&self) -> &'static str {
        match self.page {
            Page::Query => "输入要查找的文字  ·  输入隐藏  ·  只在本地查找",
            Page::Confirm => "取消为默认选项，确认后会删除关联的派生条目",
            Page::Detail => "正文只在当前面板显示",
            _ => "↑↓ 选择或点击条目  ·  Esc 退出检查",
        }
    }

    pub(super) fn hint(&self) -> &'static str {
        match self.page {
            Page::Detail => "PgUp/PgDn 浏览正文   ↑↓ 选择   Enter 确认   Esc 退出",
            Page::Query => "Enter 查找   Ctrl+U 清空   Esc 取消",
            _ => "↑↓ 选择   Enter 确认   Esc 退出",
        }
    }

    fn heading(&self) -> String {
        let heading = match self.page {
            Page::Scope => "检查其他记忆  ·  先选择一个范围",
            Page::Query => "区分大小写的字面查找",
            Page::Matches => "匹配条目  ·  选中后查看正文",
            Page::Detail => "查看记忆",
            Page::Confirm => "确认忘记这条记忆及其派生条目？",
            Page::Result => "检查结果",
        };
        match self.scope {
            Some(s) => format!("{}  ·  {heading}", label(s)),
            None => heading.into(),
        }
    }

    fn active(&self) -> Result<&MemoryLiteralMatch, String> {
        self.matches
            .get(self.active)
            .ok_or_else(|| "请重新检查。".into())
    }
}

impl Ui {
    pub(super) fn start_memory_review(&mut self) {
        self.review = Review::default();
        self.review_page(
            Page::Scope,
            "选择后再输入文字。不会调用模型或保存查询。".into(),
            vec![
                Choice::new("project", "项目记忆", "只查当前项目"),
                Choice::new("user", "个人记忆", "只查本机个人记忆"),
            ],
        );
    }

    fn review_page(&mut self, page: Page, text: String, rows: Vec<Choice>) {
        self.review.page = page;
        self.review.private = Editor::default();
        self.review.text = clean(&text);
        self.review.offset = 0;
        self.open_panel(super::Panel::Memory, rows);
    }

    fn review_result(&mut self, text: String) {
        self.review.matches.clear();
        self.review_page(
            Page::Result,
            text,
            vec![
                Choice::new("again", "检查其他记忆", "重新选择范围"),
                Choice::new("exit", "关闭", "Esc"),
            ],
        );
    }

    fn review_error(&mut self, error: MemoryAdminError) {
        let text = match error {
            MemoryAdminError::PinnedEntryChanged | MemoryAdminError::NotFound { .. } => {
                "条目已更改或移除，请重新检查。未执行删除。"
            }
            MemoryAdminError::Absent { .. } => "所选范围尚未初始化。",
            _ => "读取记忆失败。请检查该范围的权限和文件格式。",
        };
        self.review_result(text.into());
    }

    fn search_local_memory(&mut self) -> Result<(), String> {
        let scope = self.review.scope.ok_or("请先选择范围。")?;
        let editor = std::mem::take(&mut self.review.private);
        self.query = Editor::default();
        if editor.rejected || editor.text.len() > 4096 {
            return Err("查询太长，请重新输入不超过 4096 字节的文字。".into());
        }
        if editor.text.is_empty() {
            return Err("请输入查找文字。".into());
        }
        match self
            .session
            .memory_admin()
            .search_literal(scope, &editor.text)
        {
            Ok(MemoryLiteralResults::Uninitialized) => {
                self.review_result(format!("{}尚未初始化。", label(scope)))
            }
            Ok(MemoryLiteralResults::Matches(hits)) if hits.is_empty() => {
                self.review_result(format!("没有字面匹配。{LIMITS}"))
            }
            Ok(MemoryLiteralResults::Matches(hits)) => {
                self.review.matches = hits;
                self.review.active = 0;
                self.review_matches();
            }
            Err(e) => self.review_error(e),
        }
        Ok(())
    }

    fn review_matches(&mut self) {
        let mut rows: Vec<_> = self
            .review
            .matches
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                Choice::new(
                    i.to_string(),
                    &entry.name,
                    &format!("{}  ·  {}", entry.id, label(entry.scope)),
                )
            })
            .collect();
        rows.push(Choice::new("again", "重新选择范围", ""));
        self.review_page(Page::Matches, LIMITS.into(), rows);
        self.selected = self.review.active;
    }

    fn review_detail(&mut self, confirm: bool) -> Result<(), String> {
        let hit = self.review.active()?;
        let view = match self.session.memory_admin().load_literal_match(hit) {
            Ok(view) => view,
            Err(error) => {
                self.review_error(error);
                return Ok(());
            }
        };
        let id = format!("{}  ·  {}  ·  修订 {}", view.name, view.id, view.revision);
        if confirm {
            self.review_page(
                Page::Confirm,
                id,
                vec![
                    Choice::new("back", "取消", "回到列表"),
                    Choice::new("confirm", "确认忘记", "包括此范围内的派生条目"),
                ],
            );
        } else {
            self.review_page(
                Page::Detail,
                format!("{id}\n{}\n{}", view.description, view.body),
                vec![
                    Choice::new("back", "返回列表", ""),
                    Choice::new("forget", "忘记此条…", "下一步核对范围与版本"),
                ],
            );
        }
        Ok(())
    }

    fn forget_selection(&mut self) -> Result<(), String> {
        self.idle()?;
        let hit = self.review.active()?;
        let scope = label(hit.scope);
        match self.session.forget_confirmed_memory(hit) {
            Ok(n) => {
                self.review_result(format!("{scope}已忘记 {n} 条，含关联的派生条目。{LIMITS}"))
            }
            Err(e @ (MemoryAdminError::PinnedEntryChanged | MemoryAdminError::NotFound { .. })) => {
                self.review_error(e)
            }
            Err(_) => {
                self.review_result("未能确认删除结果，请核对当前范围、写入权限和记忆设置。".into())
            }
        }
        Ok(())
    }

    pub(super) fn memory_review_key(&mut self, key: &str) -> Result<(), String> {
        let is = |name| matches_key(key, name);
        if is("escape") || is("ctrl+c") {
            self.close_picker();
            return Ok(());
        }
        let page = self.review.page;
        if page == Page::Query {
            if is("enter") {
                return self.search_local_memory();
            }
            if is("ctrl+u") {
                self.review.private = Editor::default();
            } else {
                self.review.private.key(key);
            }
            self.query = Editor::new(if self.review.private.text.is_empty() {
                ""
            } else {
                "••••••••"
            });
        } else if is("up") || is("down") {
            self.selected = menu::cycle(self.selected, self.picker_rows.len(), is("down"));
        } else if page == Page::Detail && (is("pageup") || is("pagedown")) {
            self.review.offset = if is("pageup") {
                self.review.offset.saturating_sub(1)
            } else {
                self.review
                    .offset
                    .saturating_add(1)
                    .min(self.review.text.len())
            };
        } else if is("enter") {
            let row = self.picker_rows.get(self.selected).ok_or("请重新选择。")?;
            match (page, row.id.as_str()) {
                (_, "again") => self.start_memory_review(),
                (_, "exit") => self.close_picker(),
                (Page::Scope, id @ ("project" | "user")) => {
                    self.review.scope = Some(if id == "project" {
                        MemoryScope::Project
                    } else {
                        MemoryScope::User
                    });
                    self.review_page(
                        Page::Query,
                        "仅匹配本地名称、编号、简介和正文。".into(),
                        vec![Choice::new("search", "查找", "Enter")],
                    );
                }
                (Page::Matches, _) => {
                    self.review.active = self.selected;
                    return self.review_detail(false);
                }
                (Page::Detail | Page::Confirm, "back") => self.review_matches(),
                (Page::Detail, "forget") => return self.review_detail(true),
                (Page::Confirm, "confirm") => return self.forget_selection(),
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn memory_review_lines(
        &self,
        width: usize,
        cap: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        let t = self.theme;
        if cap > 1 {
            lines.push(t.ink(Mint, &clip(&self.review.heading(), width)));
        }
        let room = cap.saturating_sub(lines.len() + self.picker_rows.len().clamp(1, 2));
        if room > 0 {
            let detail = wrap(&self.review.text, width);
            let start = self.review.offset.min(detail.len().saturating_sub(room));
            for text in detail.iter().skip(start).take(room) {
                lines.push(t.ink(
                    if self.review.page == Page::Detail {
                        Text
                    } else {
                        Hint
                    },
                    text,
                ));
            }
        }
        let room = cap.saturating_sub(lines.len());
        hits.choices(
            y + lines.len(),
            self.selected,
            self.picker_rows.len(),
            room,
            Target::Choice,
        );
        lines.extend(menu::choices(
            t,
            &self.picker_rows,
            self.selected,
            width,
            room,
        ));
        lines
    }
}
