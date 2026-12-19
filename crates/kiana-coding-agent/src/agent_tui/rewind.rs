//! Branch-local restore UI. A delayed selection carries its original leaf
//! and snapshot to the RPC owner. Never re-resolve by list index on submit.
use super::*;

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
            let first = points[0].clone();
            let mode = if first["checkpoint"].is_string() {
                "both"
            } else {
                "conversation"
            };
            self.restore = Restore {
                listing,
                point: first,
            };
            return self.restore_point(rpc, mode).await;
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
            let changes = format!(
                "{} 个文件，跳过 {} 个",
                count(&preview, "affected"),
                skipped(&preview)
            );
            choices.push(Choice::new("both", "回退代码和对话", &changes));
            choices.push(Choice::new("code", "只回退代码", &changes));
        }
        choices.push(Choice::new("conversation", "只回退对话", "文件保持原状"));
        self.open_panel(Panel::Restore, choices);
        Ok(())
    }

    pub(super) async fn restore_point(&mut self, rpc: &mut Rpc, mode: &str) -> Result<(), String> {
        if mode == "cancel" {
            self.close_picker();
            return Ok(());
        }
        self.may_restore()?;
        let mut request = self.point_request("restore_checkpoint");
        request["mode"] = json!(mode);
        let result = rpc.call(request).await.map_err(|e| e.to_string())?;
        self.close_picker();
        self.restore = Restore::default();
        if result["cancelled"] == true {
            return Err("回退已由扩展取消。".into());
        }
        self.queue.pause();
        if result["conversation"] == true {
            self.reset_conversation(self.scope());
        }
        let conversation = if result["conversation"] == true {
            "对话已回退"
        } else {
            "对话未变"
        };
        let code = if mode == "conversation" {
            "文件保持原状".into()
        } else {
            format!(
                "已恢复 {} 个文件，跳过 {} 个（含手动修改 {} 个）",
                count(&result, "restored"),
                skipped(&result),
                count(&result, "userEdits")
            )
        };
        self.feed.note(false, format!("{conversation}  ·  {code}"));
        Ok(())
    }
}
