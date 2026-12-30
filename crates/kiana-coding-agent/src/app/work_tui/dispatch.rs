//! Navigation never starts a project. The only execution path is an explicit
//! confirmation of the exact card painted in the previous frame.
use super::*;
mod hints;
pub(super) use hints::draw_hints;
use kiana_server::daemon::{DispatchChoice, DispatchReview};

pub(super) enum Review {
    Dispatch(Box<DispatchReview>, Option<String>),
    Private(Value),
    Running(Box<projects::Running>),
}

impl Review {
    pub(super) fn view(&self) -> Value {
        match self {
            Self::Dispatch(card, _) => card.terminal_view(),
            Self::Private(brief) => serde_json::json!({"private":true, "card":brief}),
            Self::Running(reply) => reply.view(),
        }
    }
}

impl Ui {
    pub(super) fn open_card(&mut self, id: Option<&str>, note: Option<&str>) -> Result<()> {
        let card = if id.is_none() && self.session.has_private_brief() {
            Review::Private(self.session.preview_private_brief()?)
        } else {
            Review::Dispatch(
                Box::new(
                    self.client
                        .review_dispatch(self.local.executor.as_deref(), id, note)?,
                ),
                note.map(str::to_owned),
            )
        };
        self.card = Some(card);
        self.queue.pause();
        self.go(Page::Dispatch);
        Ok(())
    }

    pub(super) async fn card_key(&mut self, k: &str) -> Result<()> {
        let Some(review) = self.card.as_ref() else {
            self.previous();
            return Ok(());
        };
        let view = review.view();
        let card = &view["card"];
        let cancel = matches_key(k, "escape");
        let private = view["private"] == true;
        let key = kiana_tui::keys::decode_printable_key(k)
            .unwrap_or_else(|| k.into())
            .to_ascii_lowercase();
        if key == "i" && self.card_painted && hints::can_edit_items(&view) {
            self.form = Some(Form::dispatch_edit(card));
            return Ok(());
        }
        if key == "u" && self.card_painted && compare::eligible(&view) {
            return Box::pin(self.compare("", Some(view))).await;
        }
        let revise = !private
            && !card["ticket"].is_string()
            && (key == "e" || (key == "p" && !card["parent"].is_string()));
        let queue = !private
            && key == "y"
            && card["linked"] == true
            && !card["ticket"].is_string()
            && view["policy"].is_null();
        let confirm = if private {
            key == "y"
        } else {
            matches_key(k, "enter") && view["policy"].is_object()
        };
        if !cancel && !(confirm || revise || queue) {
            return Err("请核对派工卡下方的可用操作。".into());
        }
        if !cancel && !self.card_painted {
            return Err("请放大终端核对派工卡。".into());
        }
        let review = self.card.take().ok_or("请重新打开派工卡。")?;
        self.previous();
        let answer = match review {
            Review::Running(reply) => {
                if confirm {
                    return reply.confirm(self);
                }
                return Ok(());
            }
            Review::Private(data) => {
                let token = data["key"].as_str().ok_or("草稿已失效。")?;
                if !cancel && data["device"].is_string() {
                    let id = self.session.publish_device_brief(token).await?;
                    format!("已发送提议 {id}，接收设备仍须确认。")
                } else if let Some(id) = self.session.resolve_private_brief(token, !cancel)? {
                    format!("已加入清单 {id}，尚未开工。F2 查看。")
                } else {
                    "已放弃草稿。".into()
                }
            }
            Review::Dispatch(review, note) => {
                let choice = if confirm {
                    DispatchChoice::Start
                } else if queue {
                    DispatchChoice::Queue
                } else {
                    DispatchChoice::Discard
                };
                let answer = self
                    .client
                    .resolve_dispatch_async(self.local.executor.as_deref(), *review, choice)
                    .await
                    .map_err(|e| e.to_string())?;
                // A follow-up can contain a private or imported brief. Keep
                // its edit local and preserve the parent and original checks.
                if revise && let (Some(parent), Some(note)) = (card["parent"].as_str(), note) {
                    let failed = self.ticket(parent).is_some_and(|t| t["state"] == "failed");
                    self.form = Some(Form::reissue(parent, failed, &note));
                    return Ok(());
                }
                answer
            }
        };
        self.refresh()?;
        if revise {
            let project = card["project"].as_str().unwrap_or_default();
            let goal = card["objective"].as_str().unwrap_or_default();
            let checks = strings(&card["checks"]);
            let after = strings(&card["after"]);
            let text = format!(
                "项目 {project}，目标为 {goal}\n验收要求为 {checks}\n前置工单为 {after}\n{}",
                delivery_text(card)
            );
            if key == "p" {
                self.send_home(&format!("只读，请只出计划，不要派工。{text}"), false, false)?;
            } else {
                self.root(Page::Home);
                let draft = self.draft();
                let prior = draft.text.clone();
                *draft = Editor::new(format!("{text}\n请按以下要求调整派工卡。{prior}"));
            }
        } else {
            self.message = answer;
        }
        Ok(())
    }
}

pub(super) fn strings(list: &Value) -> String {
    let items: Vec<_> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if items.is_empty() {
        "无".into()
    } else {
        items.join("、")
    }
}

pub(super) fn delivery_text(card: &Value) -> String {
    let mut parts = vec![];
    for (index, task) in std::iter::once(card)
        .chain(card["parallel"].as_array().into_iter().flatten())
        .enumerate()
    {
        let plan = &task["delivery"];
        let Some(form) = plan["deliverable"].as_str() else {
            continue;
        };
        if index > 0 {
            parts.push(format!(
                "并行项目 {} · {}\n验收要求为 {}",
                task["project"].as_str().unwrap_or_default(),
                task["objective"].as_str().unwrap_or_default(),
                strings(&task["checks"])
            ));
        }
        parts.push(format!("交付物　{form}"));
        if let Some(exclusions) = plan["userExclusions"].as_array() {
            parts.push(format!("你明确禁止　{}", strings(&plan["userExclusions"])));
            let (protected, guidance): (Vec<_>, Vec<_>) = plan["outOfScope"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|item| !exclusions.iter().any(|text| text.as_str() == Some(*item)))
                .partition(|item| item.starts_with("protect-file:") || *item == "protect-tests:v1");
            if !protected.is_empty() {
                parts.push(format!(
                    "额外文件保护（参与验收）　{}",
                    protected.join("、")
                ));
            }
            if !guidance.is_empty() {
                parts.push(format!("管家补充（仅提示助手）　{}", guidance.join("、")));
            }
        } else {
            parts.push(format!("不做　{}", strings(&plan["outOfScope"])));
        }
        parts.push(plan["explanation"].as_str().unwrap_or_default().into());
        if plan["sources"].as_array().is_some_and(|v| !v.is_empty()) {
            parts.push(format!(
                "参考资料（不授予权限）　{}",
                strings(&plan["sources"])
            ));
        }
    }
    parts.join("\n")
}

/// Reuse the host's evidence mapping. A local client cannot promote a match.
pub(super) fn coverage_text(item: &Value) -> String {
    fn value(v: &Value) -> &str {
        v.as_str().unwrap_or_default()
    }
    fn lines(rows: &Value, out: &mut Vec<String>) {
        for row in rows.as_array().into_iter().flatten() {
            let number = row["checkNumber"]
                .as_u64()
                .map(|i| format!(" · 验收 {i}"))
                .or_else(|| row["clause"].as_str().map(|s| format!(" · {s}")))
                .unwrap_or_default();
            out.push(format!(
                "{}{}　{}\n  {}",
                value(&row["label"]),
                number,
                value(&row["requirement"]),
                value(&row["reason"])
            ));
        }
    }
    let mut out = vec![];
    lines(&item["coverage"], &mut out);
    for (i, rows) in item["parallelCoverage"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        out.push(format!(
            "并行项目　{}",
            value(&item["parallel"][i]["project"])
        ));
        lines(rows, &mut out);
    }
    if let Some(run) = item["receipt"]["runId"].as_str() {
        out.push(format!(
            "本次 Run　{run} · Work 修订 {}",
            item["receipt"]["progress"]["revision"]
        ));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_keeps_user_scope_separate_from_guidance_and_file_protection() {
        let mut card = serde_json::json!({"delivery": {
            "deliverable":"代码", "userExclusions":["不要改测试文件"],
            "outOfScope":["不要改测试文件","禁止提交代码","protect-file:settings.toml"],
            "explanation":"直接执行"
        }});
        let text = delivery_text(&card);
        assert!(text.contains("你明确禁止　不要改测试文件"));
        assert_eq!(text.matches("不要改测试文件").count(), 1);
        assert!(text.contains("管家补充（仅提示助手）　禁止提交代码"));
        assert!(text.contains("额外文件保护（参与验收）　protect-file:settings.toml"));
        card["delivery"]["userExclusions"] = Value::Null;
        let legacy = delivery_text(&card);
        assert!(legacy.contains("不做　不要改测试文件、禁止提交代码、protect-file:settings.toml"));
        assert!(!legacy.contains("仅提示助手"));
    }
}
