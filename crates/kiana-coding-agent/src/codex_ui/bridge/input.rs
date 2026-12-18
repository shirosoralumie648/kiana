//! Interpret user submissions and apply session-scoped model changes.
use super::*;
use kiana_ai::types::ModelThinkingLevel;
use kiana_session::agent_session::ModelMutationOptions;

pub(super) async fn prompt(params: &Value) -> Result<Value, String> {
    let mut message = String::new();
    let mut images = Vec::new();
    for item in params["input"].as_array().ok_or("Missing turn input")? {
        match item["type"].as_str() {
            Some("text") => message.push_str(item["text"].as_str().ok_or("Expected text")?),
            Some("image") => {
                let (mime, data) = item["url"]
                    .as_str()
                    .and_then(|url| url.strip_prefix("data:"))
                    .and_then(|url| url.split_once(";base64,"))
                    .filter(|(mime, data)| mime.starts_with("image/") && !data.is_empty())
                    .ok_or("Kiana requires an inline image")?;
                images.push(json!({"type":"image","mimeType":mime,"data":data}));
            }
            Some("localImage") => {
                let path = item["path"].as_str().ok_or("Expected a local image path")?;
                let bytes = tokio::fs::read(path)
                    .await
                    .map_err(|error| format!("Cannot read attached image: {error}"))?;
                let mime = kiana_core::mime::detect_supported_image_mime_type(&bytes)
                    .ok_or("Unsupported or invalid local image")?;
                match kiana_core::image_process::process_image(&bytes, &mime, None) {
                    kiana_core::image_process::ProcessImageResult::Ok {
                        data, mime_type, ..
                    } => images.push(json!({"type":"image","mimeType":mime_type,"data":data})),
                    kiana_core::image_process::ProcessImageResult::Err { message } => {
                        return Err(message);
                    }
                }
            }
            _ => return Err("Expected text or inline image input".into()),
        }
    }
    if message.trim().is_empty() && images.is_empty() {
        return Err("Empty submission".into());
    }
    Ok(json!({"type":"prompt","message":message,"images":images}))
}

// A plain-text prefix reaches remote app-servers even in a stock Codex
// client that handles unknown slash commands locally.
pub(super) fn work_command(text: &str) -> Option<&str> {
    let (name, args) = text
        .trim()
        .split_once(char::is_whitespace)
        .unwrap_or((text.trim(), ""));
    matches!(name, ":work" | "/work").then_some(args.trim())
}

impl Bridge {
    pub(super) async fn settings(&mut self, params: &Value) -> Result<(), String> {
        if self.events.active() {
            return Err("Finish this turn before updating settings".into());
        }
        if [
            "permissions",
            "approvalPolicy",
            "sandboxPolicy",
            "approvalsReviewer",
            "cwd",
            "environments",
        ]
        .iter()
        .any(|key| !params[*key].is_null())
        {
            return Err("Working directory and permissions are managed by Kiana".into());
        }
        self.configure_model(params).await
    }

    pub(super) async fn configure_model(&mut self, params: &Value) -> Result<(), String> {
        let collaboration = &params["collaborationMode"];
        let mode = &collaboration["settings"];
        let id = params["model"].as_str().or_else(|| mode["model"].as_str());
        let raw = params["effort"]
            .as_str()
            .or_else(|| mode["reasoning_effort"].as_str());
        let effort = raw
            .map(|value| {
                if value == "none" {
                    Ok(ModelThinkingLevel::Off)
                } else {
                    serde_json::from_value::<ModelThinkingLevel>(json!(value))
                        .map_err(|_| "Unknown thinking level")
                }
            })
            .transpose()?;
        let options = ModelMutationOptions::default();
        match collaboration["mode"].as_str() {
            Some("plan") if !self.session.plan_state().plan_mode => self
                .session
                .enter_plan_mode()
                .map_err(|error| error.to_string())?,
            Some("default") if self.session.plan_state().plan_mode => self
                .session
                .leave_plan_mode_off()
                .map_err(|error| error.to_string())?,
            Some("plan" | "default") | None => {}
            Some(mode) => return Err(format!("Unsupported collaboration mode: {mode}")),
        }
        if let Some(id) =
            id.filter(|id| Some(*id) != protocol::model_id(&self.state["model"]).as_deref())
        {
            let value = self
                .models
                .iter()
                .find(|m| protocol::model_id(m).as_deref() == Some(id))
                .ok_or_else(|| format!("Unavailable Kiana model: {id}"))?;
            let model = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            if let Some(level) = effort {
                self.session
                    .set_model_with_thinking(model, level, options)
                    .await
            } else {
                self.session.set_model(model, options).await
            }
            .map_err(|e| e.to_string())?;
            self.state["model"] = value.clone();
        } else if let Some(level) = effort
            && self.session.thinking_level() != level
        {
            self.session.set_thinking_level(level, options);
        }
        self.state["thinkingLevel"] = json!(self.session.thinking_level());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn input_preserves_multiline_and_inline_images() {
        let p=prompt(&json!({"input":[{"type":"text","text":"中文\n第二行"},{"type":"image","url":"data:image/png;base64,AAAA"}]})).await.unwrap();
        assert_eq!(p["message"], "中文\n第二行");
        assert_eq!(p["images"][0]["data"], "AAAA");
        assert!(
            prompt(&json!({"input":[{"type":"image","url":"https://example.invalid"}]}))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn input_reads_and_processes_local_image_attachments() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/files/tiny.png");
        let result = prompt(&json!({"input":[{"type":"localImage","path":path}]}))
            .await
            .unwrap();
        assert_eq!(result["images"][0]["mimeType"], "image/png");
        assert!(!result["images"][0]["data"].as_str().unwrap().is_empty());
        assert!(
            prompt(&json!({"input":[{"type":"localImage","path":"/not/an/image"}]}))
                .await
                .is_err()
        );
    }
    #[test]
    fn work_commands_require_an_explicit_word() {
        assert_eq!(work_command(":work list"), Some("list"));
        assert_eq!(work_command(":worker"), None);
        assert_eq!(work_command("explain :work"), None);
    }
}
