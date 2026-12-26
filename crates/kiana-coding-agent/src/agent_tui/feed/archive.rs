//! Load a bounded page only when its transcript row becomes visible and
//! expanded. Keep the preview and the model's actual history untouched.
use super::*;
use std::{cell::RefCell, collections::HashMap};

#[derive(Default)]
pub(super) struct Pages {
    session: Option<AgentSession>,
    pages: RefCell<HashMap<String, Page>>,
}

#[derive(Default)]
struct Page {
    previous: Vec<u64>,
    start: u64,
    next: Option<u64>,
    body: Option<String>,
}

impl Pages {
    pub(super) fn new(session: AgentSession) -> Self {
        Self {
            session: Some(session),
            ..Self::default()
        }
    }
    pub(super) fn turn(&self, item: &Value, next: bool) -> bool {
        let Some(uri) = item["outputArchive"]["uri"].as_str() else {
            return false;
        };
        let mut all = self.pages.borrow_mut();
        let Some(page) = all.get_mut(uri) else {
            return false;
        };
        if next {
            if let Some(start) = page.next.take() {
                page.previous.push(page.start);
                page.start = start;
                page.body = None;
            }
        } else if let Some(start) = page.previous.pop() {
            page.start = start;
            page.body = None;
        }
        true
    }

    pub(super) fn render(
        &self,
        item: &Value,
        t: Theme,
        w: usize,
        expanded: bool,
        lines: &mut Vec<String>,
    ) -> bool {
        let meta = &item["outputArchive"];
        let (Some(uri), Some(total)) = (meta["uri"].as_str(), meta["lines"].as_u64()) else {
            return false;
        };
        let label = if meta["redacted"] == true {
            " · 已脱敏"
        } else {
            ""
        };
        let title = if meta["complete"] == false {
            format!("当前输出已存档（原文之前已截断） · {total} 行{label}")
        } else {
            format!("完整输出已存档 · {total} 行{label}")
        };
        lines.push(format!(
            "   {}",
            t.ink(Hint, &clip(&title, w.saturating_sub(3)))
        ));
        if !expanded {
            return item["status"] != "failed";
        }
        let Some(session) = &self.session else {
            return false;
        };
        let mut pages = self.pages.borrow_mut();
        if pages.len() >= 8 && !pages.contains_key(uri) {
            pages.retain(|_, p| !p.previous.is_empty());
            for page in pages.values_mut() {
                page.body = None;
            }
        }
        let page = pages.entry(uri.into()).or_insert_with(|| Page {
            start: 1,
            ..Page::default()
        });
        if page.body.is_none() {
            match session.archived_output_page(uri, page.start) {
                Ok(output) => {
                    page.next = output.next_offset;
                    let mut body = literal(&output.text);
                    if output.truncated && output.next_offset.is_none() {
                        body.push_str("\n本页达到字节上限。");
                    }
                    page.body = Some(body);
                }
                Err(reason) => page.body = Some(reason),
            }
        }
        let mut hint = format!("从第 {} 行开始", page.start);
        if !page.previous.is_empty() {
            hint.push_str("  [ 上一页");
        }
        if page.next.is_some() {
            hint.push_str("  ] 下一页");
        }
        lines.push(format!(
            "   {}",
            t.ink(Hint, &clip(&hint, w.saturating_sub(3)))
        ));
        for line in prose::code(
            t,
            page.body
                .as_deref()
                .unwrap_or_default()
                .trim_end_matches('\n'),
            w.saturating_sub(3),
        ) {
            lines.push(format!("   {line}"));
        }
        true
    }
}
