//! Map a request to one runtime ID. An unsupported or stale request
//! must fail closed even if the terminal switches focus.
use super::*;

impl Events {
    pub(super) fn dialog(&mut self, event: &Value, output: &mut Vec<Value>) {
        let Some(id) = event["id"].as_str() else {
            return;
        };
        let method = event["method"].as_str().unwrap_or_default();
        if event["pending"].as_bool() == Some(true) {
            if method != "ask_user"
                || self.pending.contains_key(id)
                || self.pending_questions.iter().any(|q| q.id == id)
            {
                output.push(unavailable(id));
                return;
            }
            let Some((mut packet, dialog)) = self.question(id, method, event) else {
                output.push(unavailable(id));
                return;
            };
            let first = event["questions"].as_array().and_then(|q| q.first());
            packet["id"] = json!(id);
            self.pending_questions.push(PendingQuestion {
                id: id.to_owned(),
                header: first
                    .and_then(|q| q["header"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                question: first
                    .and_then(|q| q["question"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                packet,
                source: event.clone(),
                dialog,
            });
            return;
        }
        if matches!(
            method,
            "notify" | "setStatus" | "setWidget" | "setTitle" | "set_editor_text"
        ) {
            return;
        }
        let request = if method == "permission_card" {
            self.approval(event)
        } else {
            self.question(id, method, event)
        };
        let Some((mut packet, dialog)) = request.filter(|(_, dialog)| {
            (self.active || matches!(dialog, Dialog::WorkerCommand) && !self.thread.is_empty())
                && !self.pending.contains_key(id)
        }) else {
            output.push(unavailable(id));
            return;
        };
        if let Dialog::Approval(tool_id, _, _) = &dialog
            && let Some(tool) = self.tools.get_mut(tool_id)
            && let Some(original) = tool.pending_edit.take()
        {
            // approval() matched either canonical builtin arguments or the raw extension input.
            if event["builtin"] == false {
                let mut item = dynamic_tool(tool_id, &tool.name, &original);
                if let Some(step) = tool.item["scriptStep"].as_u64() {
                    item["scriptStep"] = json!(step);
                }
                tool.args = original;
                tool.item = item;
            } else if event["builtin"] == true
                && event["worker"] == false
                && !tool_id.is_empty()
                && event["localEditPreviewId"].as_str() == Some(tool_id.as_str())
                && event["cwd"] == self.cwd
                && let Some(changes) = file_changes(&tool.name, &tool.args, &self.cwd)
            {
                tool.item["changes"] = changes;
            } else {
                tool.item["changes"][0]["previewError"] =
                    json!("无法确认本机修改目标，未读取本机文件");
            }
            let item = tool.item.clone();
            output.push(self.item(&item, false));
        }
        self.pending.insert(id.to_owned(), dialog);
        packet["id"] = json!(id);
        output.push(packet);
    }

    fn approval(&self, event: &Value) -> Option<(Value, Dialog)> {
        let name = event["toolName"].as_str()?;
        let args = &event["args"];
        if event["worker"] == true {
            // Worker execution belongs to its own session. Its trusted in-process
            // broker gives us the full action without a parent tool-start event.
            let id = event["id"].as_str()?;
            return Some((self.command_approval(event, id)?, Dialog::WorkerCommand));
        }
        let builtin = event["builtin"] != false;
        let (id, tool) = self.tools.iter().find(|(id, tool)| {
            let expected = if builtin {
                &tool.args
            } else {
                tool.pending_edit.as_ref().unwrap_or(&tool.args)
            };
            tool.name.eq_ignore_ascii_case(name)
                && expected == args
                && !self
                    .pending
                    .values()
                    .any(|d| matches!(d,Dialog::Approval(pending, _, _) if pending == *id))
        })?;
        let script_step = tool.item["scriptStep"].as_u64();
        let reason = &event["decisionReason"];
        // Older hosts omit provenance; only an explicit `false` marks an
        // extension/host override with a different argument schema.
        let kind = if !builtin && tool.pending_edit.is_some() {
            "dynamicToolCall"
        } else {
            tool.item["type"].as_str()?
        };
        let mut request = match kind {
            "commandExecution" => self.command_approval(event, id)?,
            // Only offer a decision for this exact live network call. A
            // translated select title cannot stand in for its arguments.
            "dynamicToolCall"
                if builtin
                    && matches!(name, "read" | "grep" | "find" | "ls")
                    && args.is_object() =>
            {
                self.notification(
                    "item/read/requestApproval",
                    json!({
                        "itemId":id,"startedAtMs":now_ms(),"tool":name,"arguments":args,
                        "cwd":event["cwd"],"reason":reason,
                        "readDirectory":event["readDirectory"],
                        "readMentioned":event["readMentioned"],
                    }),
                )
            }
            "dynamicToolCall" if matches!(name, "web_search" | "web_fetch") && args.is_object() => {
                self.notification(
                    "item/network/requestApproval",
                    json!({"itemId":id,"startedAtMs":now_ms(),"tool":name,"arguments":args,"reason":reason}),
                )
            }
            "dynamicToolCall" if kiana_core::mcp_servers::is_mcp_tool_name(name) && tool.name==name && args.is_object() => {
                self.notification("item/mcp/requestApproval",
                    json!({"itemId":id,"startedAtMs":now_ms(),"tool":name,"arguments":args,"reason":reason}))
            }
            // A builtin-named tool overridden by an extension/host may use a
            // different argument schema; show every argument instead of the
            // specialized read preview that assumes `path`.
            "dynamicToolCall" if !builtin => self.notification(
                "item/tool/requestApproval",
                json!({
                    "itemId":id,"startedAtMs":now_ms(),"tool":name,"arguments":args,
                    "cwd":event["cwd"],"reason":reason,
                }),
            ),
            "fileChange" => self.notification(
                "item/fileChange/requestApproval",
                json!({
                    "itemId":id,"startedAtMs":now_ms(),"reason":reason
                }),
            ),
            _ => return None,
        };
        if let Some(step) = script_step
            && let Some(params) = request["params"].as_object_mut()
        {
            params.insert("scriptStep".into(), json!(step));
        }
        Some((
            request,
            Dialog::Approval(
                id.to_owned(),
                event["allowSession"] == true
                    && event["dangerous"] != true
                    && event["worker"] != true,
                event["allowProject"] == true
                    && event["allowSession"] == true
                    && event["dangerous"] != true
                    && event["worker"] != true,
            ),
        ))
    }

    fn command_approval(&self, event: &Value, id: &str) -> Option<Value> {
        // Never infer a command from the legacy select title. It is truncated.
        let command = shell_command(event["toolName"].as_str()?, &event["args"])?;
        let cwd = event["cwd"].as_str().filter(|cwd| !cwd.is_empty())?;
        let decisions = if event["dangerous"] == true {
            ["decline", "accept"]
        } else {
            ["accept", "decline"]
        };
        Some(self.notification(
            "item/commandExecution/requestApproval",
            json!({
                "kind":"command","itemId":id,"startedAtMs":now_ms(),"command":command,
                "commandActions":[{"type":"unknown","command":command}],
                "cwd":cwd,"reason":event["decisionReason"],
                "environmentId":null,"availableDecisions":decisions
            }),
        ))
    }

    fn question(&self, id: &str, method: &str, event: &Value) -> Option<(Value, Dialog)> {
        let (questions, choice) = if method == "ask_user" {
            let prompts = event["questions"].as_array().filter(|q| !q.is_empty())?;
            let mut questions = Vec::new();
            for (index, prompt) in prompts.iter().enumerate() {
                let mut options = Vec::new();
                for option in prompt["options"].as_array()? {
                    options.push(json!({"label":option["label"].as_str()?,
                        "description":option["description"].as_str().unwrap_or_default()}));
                }
                questions.push(
                    json!({"id":index.to_string(),"header":prompt["header"].as_str()?,
                    "question":prompt["question"].as_str()?,"isOther":true,"isSecret":false,
                    "options":options}),
                );
            }
            (questions, Dialog::Questions(prompts.clone()))
        } else {
            let mut prompt = event["title"].as_str()?.to_string();
            let (labels, choice) = match method {
                "select" if !prompt.starts_with("Permission required\n") => {
                    let labels = event["options"].as_array()?.clone();
                    (labels.clone(), Dialog::Select(labels))
                }
                "confirm" => {
                    if let Some(message) = event["message"].as_str() {
                        prompt.push('\n');
                        prompt.push_str(message);
                    }
                    (vec![json!("No"), json!("Yes")], Dialog::Confirm)
                }
                "input" | "editor" => (Vec::new(), Dialog::Input),
                _ => return None,
            };
            let options = labels
                .into_iter()
                .map(|label| json!({"label":label,"description":""}))
                .collect::<Vec<_>>();
            (
                vec![
                    json!({"id":"0","header":"Kiana","question":prompt,"isOther":options.is_empty(),
                "isSecret":false,"options":(!options.is_empty()).then_some(options)}),
                ],
                choice,
            )
        };
        let packet = self.notification(
            "item/tool/requestUserInput",
            json!({
                "itemId":id,"questions":questions,"isBlocking":true,"autoResolutionMs":null
            }),
        );
        Some((packet, choice))
    }

    pub(crate) fn answer(&mut self, response: &Value) -> Option<Value> {
        let id = response["id"].as_str()?;
        let dialog = self.pending.remove(id)?;
        self.pending_question_dialogs.remove(id);
        self.pending_questions.retain(|q| q.id != id);
        let result = &response["result"];
        let answers = &result["answers"];
        let first = &answers["0"]["answers"][0];
        let mut reply = json!({"id":id,"type":"extension_ui_response"});
        let valid = response.get("error").is_none();
        if valid
            && result["decision"] == "decline"
            && matches!(&dialog, Dialog::WorkerCommand | Dialog::Approval(..))
        {
            if let Dialog::Approval(tool_id, _, _) = &dialog
                && let Some(tool) = self.tools.get_mut(tool_id)
            {
                tool.declined = true;
            }
            reply["value"] = json!("Reject");
            if let Some(reason) = result["reason"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                reply["reason"] = json!(reason);
            }
            return Some(reply);
        }
        match dialog {
            Dialog::WorkerCommand if valid && result["decision"] == "accept" => {
                reply["value"] = json!("Allow once");
            }
            Dialog::Approval(tool_id, offered, project_offered) => {
                if valid
                    && result.get("reason").is_none()
                    && result["decision"] == "acceptForSession"
                    && result["readDirectory"] == true
                {
                    if offered {
                        if let Some(tool) = self.tools.get_mut(&tool_id) {
                            tool.declined = false;
                        }
                        reply["value"] = json!("Allow read directory");
                        return Some(reply);
                    }
                    return Some(cancelled(id));
                }
                let session = offered && result["decision"] == "acceptForSession";
                let project = project_offered && result["decision"] == "acceptForProject";
                let accepted = valid
                    && result.get("reason").is_none()
                    && (session || project || result["decision"] == "accept");
                if let Some(tool) = self.tools.get_mut(&tool_id) {
                    tool.declined |= !accepted;
                    if accepted {
                        if session && let Some(prefix) = result.get("prefix") {
                            reply["prefix"] = prefix.clone();
                        }
                        reply["value"] = json!(if session {
                            "Allow session"
                        } else if project {
                            "Allow project"
                        } else {
                            "Allow once"
                        });
                        return Some(reply);
                    }
                }
                return Some(cancelled(id));
            }
            Dialog::Questions(prompts) if valid => {
                let Some(values) = translate_answers(&prompts, answers) else {
                    return Some(cancelled(id));
                };
                reply["value"] = json!(values);
            }
            Dialog::Confirm if valid && (first == "Yes" || first == "No") => {
                reply["confirmed"] = json!(first == "Yes")
            }
            Dialog::Select(labels) if valid && labels.contains(first) => {
                reply["value"] = first.clone()
            }
            Dialog::Input if valid && first.is_string() => {
                reply["value"] = json!(user_text(first.as_str()?))
            }
            _ => return Some(cancelled(id)),
        }
        Some(reply)
    }
}

// Both terminal clients prefix freeform answers and option notes.
fn user_text(value: &str) -> &str {
    value.strip_prefix("user_note: ").unwrap_or(value)
}

pub(super) fn translate_answers(prompts: &[Value], answers: &Value) -> Option<Vec<Value>> {
    prompts
        .iter()
        .enumerate()
        .map(|(index, prompt)| {
            let values = answers[index.to_string()]["answers"].as_array()?;
            if values.is_empty() {
                return None;
            }
            let mut selected = Vec::new();
            let mut other = None;
            for value in values {
                let text = value.as_str().filter(|s| !s.trim().is_empty())?;
                if let Some(i) = prompt["options"]
                    .as_array()?
                    .iter()
                    .position(|o| o["label"] == text)
                {
                    if !selected.contains(&i) {
                        selected.push(i);
                    }
                } else if text == "None of the above" && values.len() > 1 {
                    // The actual freeform answer follows the synthetic label.
                    continue;
                } else if other.replace(user_text(text)).is_some() {
                    return None;
                }
            }
            if selected.len() + usize::from(other.is_some()) > 1 && prompt["multiSelect"] != true {
                // A comment on a single selection is not a second choice.
                if selected.len() != 1 || !values.last()?.as_str()?.starts_with("user_note: ") {
                    return None;
                }
                other = None;
            }
            if selected.is_empty() && other.is_none_or(|s| s.trim().is_empty()) {
                return None;
            }
            Some(json!({"selectedIndices":selected,"other":other}))
        })
        .collect()
}
