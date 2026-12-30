//! One Kiana RPC run can contain many tool and model steps. Only
//! agent_settled ends it. Both terminal clients share this projection,
//! in particular its matching of request IDs to actual tool arguments.
mod display;
mod preview;
pub(crate) use display::loop_stop_summary;
mod requests;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use self::preview::{file_changes, shell_command};
pub(crate) fn turn(id: &str, status: &str) -> Value {
    let running = status == "inProgress";
    json!({
        "id": id, "items": [], "itemsView": "full", "status": status,
        "startedAt": running.then(||now_ms()/1000), "completedAt": (!running).then(||now_ms()/1000),
        "durationMs": null, "error": null
    })
}

#[derive(Default)]
pub(crate) struct Events {
    thread: String,
    turn: String,
    cwd: String,
    active: bool,
    sequence: usize,
    text: String,
    text_id: Option<String>,
    retry_reuse: Option<String>,
    tools: BTreeMap<String, Tool>,
    announced: BTreeMap<String, Value>,
    pending: BTreeMap<String, Dialog>,
    pending_questions: Vec<PendingQuestion>,
    /// IDs of `pending` entries opened from a pending question row: they wait
    /// for a late answer, so a turn boundary must not drop them.
    pending_question_dialogs: BTreeSet<String>,
    failure: Option<String>,
    loop_failure_detail: Option<String>,
    interrupted: bool,
    last_assistant: Option<Value>,
    memory_context: bool,
    memory_writes: usize,
}

struct Tool {
    item: Value,
    name: String,
    args: Value,
    output: String,
    declined: bool,
    // Until provenance is known, keep the original input for same-name custom tools.
    pending_edit: Option<Value>,
}

fn dynamic_tool(id: &str, name: &str, args: &Value) -> Value {
    json!({
        "type":"dynamicToolCall","id":id,"namespace":"kiana","tool":name,
        "status":"inProgress","arguments":args,"contentItems":null,"success":null,"durationMs":null
    })
}

enum Dialog {
    Approval(String, bool, bool),
    WorkerCommand,
    Questions(Vec<Value>),
    Input,
    Select(Vec<Value>),
    Confirm,
}

/// A question the session already answered with its default. It stays
/// available for a late answer without blocking the current turn.
pub(crate) struct PendingQuestion {
    pub(crate) id: String,
    pub(crate) header: String,
    pub(crate) question: String,
    pub(crate) packet: Value,
    pub(crate) source: Value,
    dialog: Dialog,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(crate) fn content(message: &Value) -> String {
    if let Some(text) = message["content"].as_str() {
        return text.to_owned();
    }
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect()
}

fn assistant_failure(message: &Value) -> Option<String> {
    // An automatic retry may recover from a provider error.
    let failure = (message["stopReason"] == "error").then(|| {
        message["errorMessage"]
            .as_str()
            .unwrap_or("Model request failed")
            .to_owned()
    });
    if message["stopReason"] == "length"
        && message["diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|item| item["type"] == kiana_ai::model_refusal::MODEL_REFUSAL_DIAGNOSTIC)
    {
        return Some("模型拒答，输出达到长度上限".to_owned());
    }
    failure
}

fn cancelled(id: &str) -> Value {
    json!({"type":"extension_ui_response","id":id,"cancelled":true})
}

fn unavailable(id: &str) -> Value {
    json!({"type":"extension_ui_response","id":id,"cancelled":true,"unavailable":true})
}

impl Events {
    pub(crate) fn set_cwd(&mut self, cwd: &str) {
        self.cwd = cwd.to_owned();
    }

    pub(crate) fn start(&mut self, thread: &str, turn: &str) {
        // A Work broker request can outlive the PM turn that spawned it. An
        // opened pending question dialog is waiting for its late answer, so
        // it outlives the turn too.
        self.pending.retain(|id, d| {
            self.thread == thread
                && (matches!(d, Dialog::WorkerCommand)
                    || self.pending_question_dialogs.contains(id))
        });
        self.pending_question_dialogs
            .retain(|id| self.pending.contains_key(id));
        // A pending question belongs to its session and survives the turn
        // that asked it; switching sessions drops it.
        self.pending_questions.retain(|_| self.thread == thread);
        *self = Self {
            thread: thread.to_owned(),
            turn: turn.to_owned(),
            active: true,
            cwd: std::mem::take(&mut self.cwd),
            pending: std::mem::take(&mut self.pending),
            pending_questions: std::mem::take(&mut self.pending_questions),
            pending_question_dialogs: std::mem::take(&mut self.pending_question_dialogs),
            ..Self::default()
        };
    }

    pub(crate) fn active(&self) -> bool {
        self.active
    }

    pub(crate) fn turn_id(&self) -> &str {
        &self.turn
    }

    pub(crate) fn pending_ids(&self) -> Vec<String> {
        self.pending.keys().cloned().collect()
    }

    pub(crate) fn pending_questions(&self) -> &[PendingQuestion] {
        &self.pending_questions
    }

    /// Move a pending question into the active dialog slot so the existing
    /// answer path handles it. Returns its request packet and source event.
    pub(crate) fn open_pending_question(&mut self, index: usize) -> Option<(Value, Value)> {
        let record = self.pending_questions.get(index)?;
        if self.pending.contains_key(&record.id) {
            return None;
        }
        let record = self.pending_questions.remove(index);
        self.pending_question_dialogs.insert(record.id.clone());
        self.pending.insert(record.id.clone(), record.dialog);
        Some((record.packet, record.source))
    }

    pub(crate) fn resolve_request(&mut self, id: &str) {
        self.pending_questions.retain(|q| q.id != id);
        self.pending_question_dialogs.remove(id);
    }

    pub(crate) fn local_result(&mut self, result: Result<String, String>) -> Vec<Value> {
        let mut output = vec![];
        match result {
            Ok(text) => {
                let _ = self.end_message(&text, &mut output);
            }
            Err(error) => self.failure = Some(error),
        }
        self.finish(&mut output);
        output
    }

    fn notification(&self, method: &str, mut params: Value) -> Value {
        params["threadId"] = json!(self.thread);
        params["turnId"] = json!(self.turn);
        json!({"method": method, "params":params})
    }

    fn item(&self, item: &Value, completed: bool) -> Value {
        if completed {
            self.notification(
                "item/completed",
                json!({"item":item,"completedAtMs":now_ms()}),
            )
        } else {
            self.notification("item/started", json!({"item":item,"startedAtMs":now_ms()}))
        }
    }

    fn agent_message(&self, id: &str, text: &str) -> Value {
        json!({
            "type":"agentMessage","id":id,"text":text,"phase":null,"memoryCitation":null,
            "delivery":null,"questions":null,"moderation":null
        })
    }

    fn append(&mut self, delta: &str, output: &mut Vec<Value>) {
        if delta.is_empty() {
            return;
        }
        if self.text_id.is_none() {
            let id = self.retry_reuse.take().unwrap_or_else(|| {
                self.sequence += 1;
                format!("{}-message-{}", self.turn, self.sequence)
            });
            // Reusing the id of a partial answer keeps one message row in
            // the client while a retry replaces its text in place.
            output.push(self.item(&self.agent_message(&id, ""), false));
            self.text_id = Some(id);
        }
        self.text.push_str(delta);
        output.push(self.notification(
            "item/agentMessage/delta",
            json!({"itemId": self.text_id, "delta":delta}),
        ));
    }

    fn end_message(&mut self, complete: &str, output: &mut Vec<Value>) -> Option<String> {
        let claimed_unsaved = self.memory_context
            && self.memory_writes == 0
            && kiana_session::memory_intent::claims_memory_saved(complete);
        let noted;
        let complete = if claimed_unsaved {
            noted = format!(
                "{complete}\n\n> 提示：本轮没有成功的记忆写入，“已记住”并未保存到记忆。可输入 /memory 查看。"
            );
            noted.as_str()
        } else {
            complete
        };
        if let Some(rest) = complete.strip_prefix(&self.text) {
            self.append(rest, output);
        }
        let ended = self.text_id.take();
        if let Some(id) = &ended {
            let text = if complete.is_empty() {
                &self.text
            } else {
                complete
            };
            output.push(self.item(&self.agent_message(id, text), true));
        }
        self.text.clear();
        ended
    }

    fn finish(&mut self, output: &mut Vec<Value>) {
        if !self.active {
            return;
        }
        self.active = false;
        let _ = self.end_message("", output);
        self.pending.retain(|id, dialog| {
            if matches!(dialog, Dialog::WorkerCommand)
                || self.pending_question_dialogs.contains(id)
            {
                return true;
            }
            output.push(json!({"method":"serverRequest/resolved","params":{"threadId": self.thread,"requestId":id}}));
            false
        });
        for (_, mut tool) in std::mem::take(&mut self.tools) {
            if tool.pending_edit.is_some() {
                output.push(self.item(&tool.item, false));
            }
            tool.item["status"] = json!("failed");
            output.push(self.item(&tool.item, true));
        }
        let status = if self.interrupted {
            "interrupted"
        } else if self.failure.is_some() {
            "failed"
        } else {
            "completed"
        };
        let mut result = turn(&self.turn, status);
        if let Some(message) = self.failure.take().filter(|_| !self.interrupted) {
            let error = json!({"message":message,"codexErrorInfo":null,"additionalDetails":null,"misalignment":null,
                "kianaLoopStop": self.loop_failure_detail.take()});
            output.push(self.notification("error", json!({"error":error,"willRetry":false})));
            result["error"] = error;
        }
        output.push(
            json!({"method":"turn/completed","params":{"threadId":self.thread,"turn":result}}),
        );
    }

    pub(crate) fn fail(&mut self, message: &str) -> Vec<Value> {
        self.failure = Some(message.to_owned());
        let mut output = Vec::new();
        self.finish(&mut output);
        output
    }

    pub(crate) fn event(&mut self, event: &Value) -> Vec<Value> {
        let mut output = Vec::new();
        let kind = event["type"].as_str().unwrap_or_default();
        if kind == "extension_ui_request" {
            self.dialog(event, &mut output);
            return output;
        }
        if kind == "extension_ui_closed" {
            if let Some(id) = event["id"].as_str() {
                self.pending_questions.retain(|q| q.id != id);
                self.pending_question_dialogs.remove(id);
                if self.pending.remove(id).is_some() {
                    output.push(json!({"method":"serverRequest/resolved","params":{"threadId":self.thread,"requestId":id}}));
                }
            }
            return output;
        }
        if !self.active {
            return output;
        }
        match kind {
            "response" if event["command"] == "prompt" => {
                if event["success"] == false {
                    return self.fail(
                        event["error"]
                            .as_str()
                            .unwrap_or("Kiana rejected the prompt"),
                    );
                }
                if event["data"]["disposition"] == "handled" {
                    self.finish(&mut output);
                }
            }
            "message_update" => {
                let change = &event["assistantMessageEvent"];
                if change["type"] == "text_delta" {
                    self.append(change["delta"].as_str().unwrap_or_default(), &mut output);
                }
            }
            "message_end" if event["message"]["role"] == "assistant" => {
                let message = &event["message"];
                self.last_assistant = Some(message.clone());
                let partial = !content(message).trim().is_empty();
                let ended = self.end_message(&content(message), &mut output);
                self.retry_reuse = (message["stopReason"] == "error" && partial)
                    .then_some(ended)
                    .flatten();
                for call in message["content"].as_array().into_iter().flatten() {
                    if call["type"] == "toolCall"
                        && let Some(id) = call["id"].as_str()
                    {
                        self.announced.insert(id.to_owned(), call.clone());
                    }
                }
                self.set_message_failure(message);
                self.interrupted = message["stopReason"] == "aborted";
            }
            // The scheduler can reject unknown or invalid tools before
            // emitting execution events. Their real result is still a message.
            "message_end" if event["message"]["role"] == "toolResult" => {
                let result = &event["message"];
                if let Some(id) = result["toolCallId"].as_str()
                    && let Some(call) = self.announced.remove(id)
                {
                    self.start_tool(
                        &json!({"toolCallId":id,"toolName":call["name"],"args":call["arguments"]}),
                        &mut output,
                    );
                    self.end_tool(
                        &json!({"toolCallId":id,"result":result,"isError":result["isError"]}),
                        &mut output,
                    );
                }
            }
            "turn_end" if event["message"]["rawStopReason"] == "loopDetected" => {
                self.loop_failure_detail = Some(
                    event["message"]["errorMessage"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                );
                self.failure = Some(loop_stop_summary(&event["message"]));
            }
            "tool_execution_start" => self.start_tool(event, &mut output),
            "tool_execution_update" => self.update_tool(event, &mut output),
            "tool_execution_end" => self.end_tool(event, &mut output),
            "auto_retry_end" => {
                if event["success"] == false {
                    let message = event["finalError"].as_str().unwrap_or_default();
                    if !message.is_empty() {
                        self.failure = Some(message.to_owned());
                    }
                }
            }
            "agent_settled" => {
                self.interrupted |= event["aborted"] == true;
                if !self.interrupted
                    && self.failure.is_none()
                    && self.last_assistant.as_ref().is_some_and(|message| {
                        kiana_core::content_retry::classify_empty_reply_json(message).is_some()
                    })
                {
                    self.failure = Some(kiana_core::content_retry::no_answer_failure_message(0));
                }
                self.finish(&mut output);
            }
            _ => {}
        }
        output
    }

    fn start_tool(&mut self, event: &Value, output: &mut Vec<Value>) {
        let Some(id) = event["toolCallId"].as_str() else {
            return;
        };
        let Some(name) = event["toolName"].as_str() else {
            return;
        };
        let script_step = event["parentToolCallId"].as_str().and_then(|parent| {
            let tool = self.tools.get(parent)?;
            if tool.name != "codemode" {
                return None;
            }
            id.strip_prefix(parent)?
                .strip_prefix('/')?
                .parse::<u64>()
                .ok()
        });
        if name == "memory" {
            self.memory_context = true;
        }
        self.announced.remove(id);
        let live_edit = name.eq_ignore_ascii_case("edit") && !self.cwd.is_empty();
        let (args, pending_edit) = preview::prepare_input(name, &event["args"], live_edit);
        let mut item = if pending_edit.is_some() {
            json!({"type":"fileChange","id":id,"status":"inProgress","changes":[{
                "path":args["path"],"kind":{"type":"update","move_path":null},"diff":null
            }]})
        } else if live_edit {
            dynamic_tool(id, name, &args)
        } else if let Some(command) = shell_command(name, &args) {
            json!({
                "type":"commandExecution","id":id,"command":command,"cwd":self.cwd,
                "source":"agent","status":"inProgress","pluginId":null,"scriptPath":null,
                "processId":null,"commandActions":[{"type":"unknown","command":command}],
                "aggregatedOutput":null,"exitCode":null,"durationMs":null
            })
        } else if let Some(changes) = file_changes(name, &args, &self.cwd) {
            json!({"type":"fileChange","id":id,"changes":changes,"status":"inProgress"})
        } else {
            dynamic_tool(id, name, &args)
        };
        if let Some(step) = script_step {
            item["scriptStep"] = json!(step);
        }
        if pending_edit.is_none() {
            output.push(self.item(&item, false));
        }
        self.tools.insert(
            id.to_owned(),
            Tool {
                item,
                name: name.to_owned(),
                args,
                output: String::new(),
                declined: false,
                pending_edit,
            },
        );
    }

    fn update_tool(&mut self, event: &Value, output: &mut Vec<Value>) {
        let Some(id) = event["toolCallId"].as_str() else {
            return;
        };
        let Some(tool) = self.tools.get_mut(id) else {
            return;
        };
        if tool.item["type"] != "commandExecution" {
            return;
        }
        // Shell partialResult contains the cumulative snapshot.
        let snapshot = content(&event["partialResult"]);
        if let Some(delta) = snapshot
            .strip_prefix(&tool.output)
            .filter(|d| !d.is_empty())
        {
            tool.output.push_str(delta);
            output.push(self.notification(
                "item/commandExecution/outputDelta",
                json!({"itemId":id,"delta":delta}),
            ));
        }
    }

    fn end_tool(&mut self, event: &Value, output: &mut Vec<Value>) {
        let Some(id) = event["toolCallId"].as_str() else {
            return;
        };
        let Some(mut tool) = self.tools.remove(id) else {
            return;
        };
        if tool.pending_edit.is_some() {
            // No prompt (preflight failure or automatic approval). Use only the
            // actual result below. Never reconstruct a proposed patch from disk.
            output.push(self.item(&tool.item, false));
        }
        let result = &event["result"];
        let text = content(result);
        if let Some(archive) = result["details"]
            .get("outputArchive")
            .filter(|a| a["uri"].is_string())
        {
            tool.item["outputArchive"] = archive.clone();
        }
        let success = event["isError"] != true && !tool.declined;
        if tool.name == "memory" && success {
            self.memory_writes += 1;
        }
        let item = &mut tool.item;
        display::summarize_tool(item, result, tool.declined);
        item["status"] = json!(if success {
            "completed"
        } else if tool.declined {
            "declined"
        } else {
            "failed"
        });
        if item["type"] == "commandExecution" {
            item["aggregatedOutput"] = json!(if text.is_empty() { tool.output } else { text });
            item["exitCode"] = result["structuredContent"]["exit_code"].clone();
            item["durationMs"] = event["durationMs"].clone();
        } else if item["type"] == "fileChange" && !success {
            // A planned patch is only an intention. Never render it as the
            // applied result after a rejection, a validation error or a failed write.
            item["failure"] = json!(text);
            if let Some(files) = item["changes"].as_array_mut() {
                for file in files {
                    file["diff"] = Value::Null;
                    if let Some(object) = file.as_object_mut() {
                        object.remove("previewError");
                    }
                }
            }
        } else if item["type"] == "fileChange" && success {
            preview::calibrate(item, &result["details"]);
        } else if item["type"] == "dynamicToolCall" {
            item["contentItems"] = json!([{"type":"inputText","text":text}]);
            item["success"] = json!(success);
            item["durationMs"] = event["durationMs"].clone();
        }
        let image_count = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "image")
            .count();
        if image_count > 0 {
            item["imageCount"] = json!(image_count);
        }
        output.push(self.item(item, true));
    }
}

#[cfg(test)]
mod tests;
