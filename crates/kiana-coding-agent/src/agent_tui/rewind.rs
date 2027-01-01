//! Branch-local restore UI. A delayed selection carries its original leaf
//! and snapshot to the RPC owner. Never re-resolve by list index on submit.
mod originals;
use super::*;
pub(super) use originals::{Originals, Recall};

#[derive(Default)]
pub(super) struct Restore {
    listing: Value,
    point: Value,
}

fn count(value: &Value, field: &str) -> usize {
    value[field].as_array().map_or(0, Vec::len)
}

fn skipped(value: &Value) -> usize {
    count(value, "userEdits") + count(value, "untracked") + count(value, "unsupported")
}

impl Ui {
    fn may_restore(&self) -> Result<(), String> {
        self.ensure_writable()?;
        self.idle()?;
        if self.work || !self.local_project {
            return Err("请在 Agent 项目目录中回退。".into());
        }
        if self.approval.is_some() || self.approvals.active() || self.session.is_compacting() {
            return Err("请先处理当前审批或等待压缩结束。".into());
        }
        Ok(())
    }

    pub(super) async fn rewind_menu(&mut self, rpc: &mut Rpc, undo: bool) -> Result<(), String> {
        self.may_restore()?;
        let listing = rpc
            .call(json!({"type":"list_checkpoints"}))
            .await
            .map_err(|e| e.to_string())?;
        let points = listing["points"]
            .as_array()
            .filter(|items| !items.is_empty())
            .ok_or("当前对话没有可以回退的回合。")?;
        if undo {
            let point = points[0].clone();
            let has_checkpoint = point["checkpoint"].is_string();
            self.restore = Restore { listing, point };
            if has_checkpoint {
                return self.restore_point(rpc, "both").await;
            }
            self.open_panel(
                Panel::Restore,
                vec![
                    Choice::new("cancel", "取消", "保留当前文件和对话"),
                    Choice::new("conversation", "只回退对话", "这一轮没有代码快照"),
                ],
            );
            return Ok(());
        }
        let rows = points
            .iter()
            .map(|item| {
                let title = item["text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("图片消息");
                let scope = if item["checkpoint"].is_string() {
                    "代码和对话"
                } else {
                    "仅对话"
                };
                Choice::new(item["entryId"].as_str().unwrap_or_default(), title, scope)
            })
            .collect();
        self.restore = Restore {
            listing,
            point: Value::Null,
        };
        self.open_panel(Panel::Rewind, rows);
        Ok(())
    }

    pub(super) async fn redo_checkpoint(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        self.may_restore()?;
        let listing = rpc
            .call(json!({"type":"list_checkpoints"}))
            .await
            .map_err(|e| e.to_string())?;
        let undo_id = listing["undoId"]
            .as_str()
            .filter(|_| listing["canUndo"] == true)
            .ok_or("当前没有可撤回的撤销。")?;
        let result = rpc
            .call(json!({
                "type":"undo_checkpoint",
                "sessionId":listing["sessionId"],
                "expectedLeafId":listing["leafId"],
                "undoId":undo_id,
            }))
            .await
            .map_err(|e| e.to_string())?;
        self.queue.pause();
        if result["conversation"] == true {
            self.reset_conversation(self.scope());
        }
        self.feed.note(false, "已撤回上次撤销。");
        self.show_retained_originals(&result);
        Ok(())
    }

    fn point_request(&self, name: &str) -> Value {
        json!({"type":name, "sessionId":self.restore.listing["sessionId"],
            "expectedLeafId":self.restore.listing["leafId"],
            "entryId":self.restore.point["entryId"],"checkpoint":self.restore.point["checkpoint"]})
    }

    pub(super) async fn choose_point(&mut self, rpc: &mut Rpc, entry: &str) -> Result<(), String> {
        self.may_restore()?;
        self.restore.point = self.restore.listing["points"]
            .as_array()
            .and_then(|items| items.iter().find(|p| p["entryId"] == entry))
            .ok_or("所选回合已失效。")?
            .clone();
        let mut choices = vec![Choice::new("cancel", "取消", "保留当前文件和对话")];
        if self.restore.point["checkpoint"].is_string() {
            let preview = rpc
                .call(self.point_request("preview_checkpoint"))
                .await
                .map_err(|e| e.to_string())?;
            let mut changes = format!(
                "{} 个文件，跳过 {} 个",
                count(&preview, "affected"),
                skipped(&preview)
            );
            if let Some(first) = preview["unrestored"]
                .as_array()
                .and_then(|items| items.first())
            {
                changes.push_str(&format!(
                    "（未恢复如 {}：{}）",
                    first["path"].as_str().unwrap_or_default(),
                    first["reason"].as_str().unwrap_or_default()
                ));
            }
            choices.push(Choice::new(
                "both",
                "回退代码和对话",
                &format!("当前项目 · {changes}"),
            ));
            choices.push(Choice::new("code", "只回退代码", &changes));
        }
        choices.push(Choice::new("conversation", "只回退对话", "文件保持原状"));
        self.open_panel(Panel::Restore, choices);
        Ok(())
    }

    pub(super) async fn restore_point(&mut self, rpc: &mut Rpc, mode: &str) -> Result<(), String> {
        if mode == "cancel" {
            self.close_picker();
            self.restore = Restore::default();
            return Ok(());
        }
        self.may_restore()?;
        let mut request = self.point_request("restore_checkpoint");
        request["mode"] = json!(mode);
        let result = rpc.call(request.clone()).await.map_err(|e| e.to_string())?;
        self.close_picker();
        self.restore = Restore::default();
        if result["cancelled"] == true {
            return Err("回退已由扩展取消。".into());
        }
        self.queue.pause();
        self.restore_input(&request, &result);
        let conversation = if result["conversation"] == true {
            "对话已回退"
        } else {
            "对话未变"
        };
        let code = if mode == "conversation" {
            "文件保持原状".into()
        } else {
            format!(
                "已恢复 {} 个文件，跳过 {} 个（含手动修改 {} 个，范围为当前项目）",
                count(&result, "restored"),
                skipped(&result),
                count(&result, "userEdits")
            )
        };
        let detail_note = unrestored_summary(&result);
        self.feed
            .note(false, format!("{detail_note}{conversation}  ·  {code}"));
        if let Some(lines) = unrestored_lines(&result) {
            self.feed.note(false, lines);
        }
        self.show_retained_originals(&result);
        Ok(())
    }

    fn show_retained_originals(&mut self, result: &Value) {
        let Some(items) = result["retainedOriginals"].as_array() else {
            return;
        };
        let mut backups = String::new();
        for item in items {
            if let (Some(path), Some(recovery_path)) =
                (item["path"].as_str(), item["recoveryPath"].as_str())
            {
                backups.push_str(&format!("\n- {path:?} → {recovery_path:?}"));
            }
        }
        if !backups.is_empty() {
            self.feed.note(
                false,
                format!(
                    "已保留原文件备份。请关闭仍打开这些文件的编辑器并检查备份内容，确认后可删除备份。{backups}"
                ),
            );
        }
    }
}

fn unrestored_items(value: &Value) -> &[Value] {
    value["unrestored"].as_array().map_or(&[], Vec::as_slice)
}

fn unrestored_summary(value: &Value) -> String {
    let items = unrestored_items(value);
    if items.is_empty() {
        return String::new();
    }
    let shown: Vec<String> = items
        .iter()
        .take(5)
        .map(|item| {
            format!(
                "{}（{}）",
                item["path"].as_str().unwrap_or_default(),
                item["reason"].as_str().unwrap_or_default()
            )
        })
        .collect();
    let more = if items.len() > shown.len() {
        format!(
            "，其余 {} 个见下方清单（可点击折叠）",
            items.len() - shown.len()
        )
    } else {
        String::new()
    };
    format!("没恢复：{}{more}。 ", shown.join("、"))
}

fn unrestored_lines(value: &Value) -> Option<String> {
    let items = unrestored_items(value);
    if items.is_empty() {
        return None;
    }
    let mut text = String::from("未恢复文件清单（点击本条可折叠）：");
    for item in items {
        text.push_str(&format!(
            "\n- {}：{}",
            item["path"].as_str().unwrap_or_default(),
            item["reason"].as_str().unwrap_or_default()
        ));
    }
    Some(text)
}
