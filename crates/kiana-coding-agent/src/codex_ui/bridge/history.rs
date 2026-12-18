//! Build the currently visible conversation, never the mixed session journal.
use super::*;

// Codex separately asks for archived threads and the current thread's
// children. Returning the active root in either query makes it replay-only.
fn list_includes_root(params: &Value) -> bool {
    params["archived"] != true
        && params["parentThreadId"].is_null()
        && params["sourceKinds"]
            .as_array()
            .is_none_or(|kinds| kinds.is_empty() || kinds.iter().any(|v| v == "cli"))
}

impl Bridge {
    pub(super) async fn thread(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let mut thread = protocol::thread(&self.thread_id, &self.opts.cwd, &self.state);
        thread["status"] = if self.events.active() {
            json!({"type":"active","activeFlags":[]})
        } else {
            json!({"type":"idle"})
        };
        let focus = self.session.work_engine().active_work();
        let title = if self.opts.work {
            let role = self.session.work_pm_label();
            focus.map_or_else(
                || format!("Kiana Work · {role}"),
                |id| format!("Kiana Work #{} · {role}", id.0),
            )
        } else {
            "Kiana Agent".into()
        };
        thread["name"] = json!(title);
        match method {
            "thread/loaded/list" => return Ok(json!({"data":[self.thread_id],"nextCursor":null})),
            "thread/list" if !list_includes_root(params) => {
                return Ok(json!({"data":[],"nextCursor":null,"backwardsCursor":null}));
            }
            "thread/list" => {
                return Ok(json!({"data":[thread],"nextCursor":null,"backwardsCursor":null}));
            }
            "thread/start" if self.opened => {
                return Err("Open a new Kiana terminal for a separate session.".into());
            }
            _ => {}
        }
        if method != "thread/read" || params["includeTurns"] == true {
            let mut turns = Vec::new();
            if self.opts.work {
                let personal = self.session.in_personal_workspace();
                let (guide, summary) = if personal && focus.is_none() {
                    (
                        "可以聊个人安排，也可以交代项目目标。用 `:work agenda` 管理待办，`:work personal` 查看记忆，`:work profile` 设置汇报偏好，`:work portfolio` 跟进委托，`:runtime` 核对模型与遥测。",
                        self.session.desk_summary().unwrap_or_else(|error| error),
                    )
                } else {
                    let guide = if personal {
                        "当前只讨论这项个人工作，可整理计划和记录。用 `:work home` 返回管家首页，再向已登记的项目派工。"
                    } else {
                        "当前在项目现场。用 `:work list` 查看工作，`:work runs 1` 核对执行记录，`:runtime` 查看模型与遥测。跨项目管理请另开终端运行 `kiana work`。"
                    };
                    let summary =
                        kiana_session::panel_commands::execute_work(&self.session, "list")
                            .await
                            .unwrap_or_else(|error| error);
                    (guide, summary)
                };
                let welcome = format!("**{title}**\n\n{guide}\n\n{summary}");
                turns.push(message_turn("pm-home", "assistant", &welcome));
            }
            for entry in self.session.foreground_entries() {
                let Some(message) = entry.message() else {
                    continue;
                };
                let value = serde_json::to_value(message).map_err(|e| e.to_string())?;
                if let Some(turn) = history_turn(entry.id(), &value) {
                    turns.push(turn)
                }
            }
            // UI-only, like the desk guide above. Never place setup guidance
            // in the durable conversation or in the model's context.
            if kiana_session::readonly_commands::selected_model_id(&self.session).is_none() {
                let local =
                    if self.opts.work && self.session.in_personal_workspace() && focus.is_none() {
                        "用 `:work agenda` 管理待办、`:work personal` 查看记忆。"
                    } else if self.opts.work {
                        "用 `:work list` 查看工作。"
                    } else {
                        ""
                    };
                let help = format!(
                    "**尚未选择对话模型**。{local}用 `:runtime` 查看配置。\n\n\
                    在终端运行 `kiana auth login --provider PROVIDER`，把 PROVIDER 换成渠道名。\
                    用 `kiana --list-models` 核对后重新打开 Kiana。请勿在对话中输入密钥。"
                );
                turns.push(message_turn("model-setup", "assistant", &help));
            }
            if method == "thread/turns/list" {
                if params["sortDirection"] != "asc" {
                    turns.reverse()
                }
                return Ok(json!({"data":turns,"nextCursor":null,"backwardsCursor":null}));
            }
            thread["turns"] = json!(turns);
        }
        if method == "thread/read" {
            return Ok(json!({"thread":thread}));
        }
        self.opened = true;
        Ok(protocol::started_thread(thread, &self.state))
    }
}

fn history_turn(id: &str, message: &Value) -> Option<Value> {
    let role = message["role"].as_str()?;
    if !matches!(role, "user" | "assistant") {
        return None;
    }
    let text = super::super::events::content(message);
    (!text.is_empty()).then(|| message_turn(id, role, &text))
}

fn message_turn(id: &str, role: &str, text: &str) -> Value {
    let mut turn = protocol::turn(id, "completed");
    turn["items"] = if role == "user" {
        json!([{"type":"userMessage","id":id,"content":[{"type":"text","text":text,"text_elements":[]}]}])
    } else {
        json!([{"type":"agentMessage","id":id,"text":text}])
    };
    turn
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archived_or_child_queries_never_return_the_live_root() {
        assert!(list_includes_root(
            &json!({"archived":false,"sourceKinds":["cli"]})
        ));
        for query in [
            json!({"archived":true}),
            json!({"sourceKinds":["subAgent"]}),
            json!({"parentThreadId":"root"}),
        ] {
            assert!(!list_includes_root(&query));
        }
    }

    #[test]
    fn history_only_replays_visible_text() {
        assert!(history_turn("a", &json!({"role":"toolResult","content":"ignored"})).is_none());
        let item=history_turn("b",&json!({"role":"assistant","content":[{"type":"thinking","thinking":"private"},{"type":"text","text":"visible"}]})).unwrap();
        assert_eq!(item["items"][0]["text"], "visible");
        assert!(!item.to_string().contains("private"));
    }
}
