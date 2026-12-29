//! 处理技能展开、扩展命令、输入处理和消息排队。
//! 会话门面与 Core 的 prompt 流程使用这里的命令和输入处理方法。

use super::*;
use crate::requirements::RequirementSource;

impl Core {
    // -- prompt / 运行循环 --------------------------------------------------

    pub(super) fn prompt_templates_snapshot(&self) -> Vec<PromptTemplate> {
        self.refresh_command_sources_from_loader();
        let mut prompts = lock(&self.commands).prompts.clone();
        let cwd = lock(&self.session_manager).get_cwd().to_owned();
        for builtin in
            kiana_resources::prompts::builtin_prompt_templates_for_dir(std::path::Path::new(&cwd))
        {
            if !prompts.iter().any(|prompt| prompt.name == builtin.name) {
                prompts.push(builtin);
            }
        }
        prompts
    }

    /// `_expandSkillCommand`（技能来自命令快照）：`/skill:<name> [args]` → `<skill>` 块。
    /// 技能正文从 `SKILL.md` 读取并剥掉 frontmatter；读取失败按 Node fs 异常的 message
    /// 文案上报，frontmatter 解析失败按解析错误的 Display 文案上报；两者都发
    /// `skill_expansion` 扩展错误并原样返回命令文本（不中断）。
    pub(super) fn expand_skill_command(&self, text: &str) -> String {
        if !text.starts_with("/skill:") {
            return text.to_string();
        }
        self.refresh_command_sources_from_loader();
        // 用户显式停用一个技能：`/skill:deactivate <name>` / `/skill:off <name>`。
        for prefix in ["/skill:deactivate", "/skill:off"] {
            if let Some(name) = text.strip_prefix(prefix).map(str::trim)
                && !name.is_empty()
            {
                let deactivated = lock(&self.skill_tool)
                    .as_ref()
                    .is_some_and(|tool| tool.deactivate(name));
                if deactivated {
                    self.sync_skill_runtime();
                    return format!("Skill \"{name}\" deactivated.");
                }
                return text.to_string();
            }
        }
        let (skill_name, args) = match text.find(' ') {
            Some(index) => (&text[7..index], js_trim(&text[index + 1..]).to_string()),
            None => (&text[7..], String::new()),
        };
        let skill = lock(&self.commands)
            .skills
            .iter()
            .find(|skill| skill.name == skill_name)
            .cloned();
        let Some(skill) = skill else {
            return text.to_string();
        };
        // 用户路径必须尊重 `user-invocable`。定义里没有这个技能时保持旧行为（loader 尚未
        // 同步的极端情况），但定义存在时 false 直接拒绝。
        let definition = lock(&self.skill_definitions)
            .iter()
            .find(|definition| definition.name() == skill.name)
            .cloned();
        if definition
            .as_ref()
            .is_some_and(|definition| !definition.metadata.user_invocable)
        {
            self.emit_skill_expansion_error(
                &skill.file_path,
                format!("Skill {} is not user-invocable", skill.name),
            );
            return text.to_string();
        }
        // TS `readFileSync(path, "utf-8")`：按 UTF-8 解码非法字节为 U+FFFD（不是报错），
        // 读取失败则抛出 Node fs 异常（message 形如
        // `ENOENT: no such file or directory, open '<path>'`）。
        let content = match std::fs::read(&skill.file_path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) => {
                // Node 的 `readFileSync` 先 open 再 read：open 失败用 `open`，读取目录等
                // read 阶段失败用 `read`。
                let syscall = if error.kind() == std::io::ErrorKind::IsADirectory {
                    "read"
                } else {
                    "open"
                };
                let message = node_fs_error_message(syscall, &skill.file_path, &error);
                self.emit_skill_expansion_error(&skill.file_path, message);
                return text.to_string();
            }
        };
        // TS 把 `readFileSync` 与 `stripFrontmatter` 放在同一个 try 里：frontmatter
        // 解析失败（yaml 抛错）同样上报错误并原样返回命令。
        let body = match kiana_core::frontmatter::strip_frontmatter(&content) {
            Ok(body) => js_trim(&body).to_string(),
            Err(error) => {
                self.emit_skill_expansion_error(&skill.file_path, error.to_string());
                return text.to_string();
            }
        };
        // 用户路径与模型 `skill` 工具共用同一套 activation/参数校验：`allowed-tools` 只在
        // 激活存活期间生效，`arguments` 的必填/未知校验也在这里执行。
        if let Some(definition) = definition.as_ref() {
            // `context: fork` 需要起子代理，同步路径原样返回，交给异步入口处理。
            if definition.metadata.context == kiana_resources::skills::SkillContext::Fork {
                return text.to_string();
            }
            if let Err(error) = self.validate_skill_overrides(definition) {
                self.emit_skill_failure(&skill.file_path, error.clone());
                return error;
            }
            self.emit_skill_support_notice(definition);
            let tool = self.ensure_skill_tool();
            if let Err(error) = tool.activate_user(&skill.name, &args) {
                self.emit_skill_expansion_error(&skill.file_path, error);
                return text.to_string();
            }
            self.sync_skill_runtime();
        }
        let skill_block = format!(
            "<skill name=\"{}\" location=\"{}\">\nReferences are relative to {}.\n\n{}\n</skill>",
            skill.name, skill.file_path, skill.base_dir, body
        );
        if args.is_empty() {
            skill_block
        } else {
            format!("{skill_block}\n\n{args}")
        }
    }

    /// `_extensionRunner.emitError({ extensionPath, event: "skill_expansion", error })`。
    pub(super) fn emit_skill_expansion_error(&self, extension_path: &str, error: String) {
        if let Some(runner) = self.runner() {
            runner.emit_error(ExtensionError {
                extension_path: extension_path.to_string(),
                event: "skill_expansion".to_string(),
                error,
                stack: None,
            });
        }
    }

    /// `_tryExecuteExtensionCommand`。
    pub(super) async fn try_execute_extension_command(&self, text: &str) -> bool {
        let (command_name, args) = match text.find(' ') {
            Some(index) => (text[1..index].to_string(), text[index + 1..].to_string()),
            None => (text[1..].to_string(), String::new()),
        };
        let Some(runner) = self.runner() else {
            return false;
        };
        let Some(command) = runner.get_command(&command_name) else {
            return false;
        };
        let context = runner.create_command_context();
        (command.handler)(args, context).await;
        true
    }

    /// `_runInputHandlers`。
    pub(super) async fn run_input_handlers(
        &self,
        text: String,
        images: Option<Vec<ImageContent>>,
        source: InputSource,
        streaming_behavior: Option<StreamingBehavior>,
    ) -> Option<(String, Option<Vec<ImageContent>>)> {
        let runner = self.runner()?;
        if !runner.has_handlers("input") {
            return Some((text, images));
        }
        match runner
            .emit_input(&text, images.clone(), source, streaming_behavior)
            .await
        {
            Ok(InputEventResult::Handled) => None,
            Ok(InputEventResult::Transform {
                text,
                images: transformed,
            }) => Some((text, transformed.or(images))),
            Ok(InputEventResult::Continue) => Some((text, images)),
            Err(_) => Some((text, images)),
        }
    }

    /// `_normalizePromptImages`。
    pub(super) fn normalize_prompt_images(
        &self,
        images: Option<Vec<ImageContent>>,
    ) -> (Vec<ImageContent>, Vec<String>) {
        let Some(images) = images else {
            return (Vec::new(), Vec::new());
        };
        let resize_options = self
            .limits_model()
            .and_then(|model| model.input_limits)
            .and_then(|limits| limits.images)
            .and_then(|images| images.resize);
        let auto_resize_images = self.settings_manager.get_image_auto_resize();
        let mut normalized = Vec::new();
        let mut hints = Vec::new();
        for image in images {
            let bytes = kiana_core::base64_decode(&image.data);
            let processed = kiana_core::image_process::process_image(
                &bytes,
                &image.mime_type,
                Some(kiana_core::image_process::ProcessImageOptions {
                    auto_resize_images: Some(auto_resize_images),
                    resize_options: resize_options.as_ref().map(image_resize_options_from_model),
                }),
            );
            match processed {
                kiana_core::image_process::ProcessImageResult::Ok {
                    data,
                    mime_type,
                    hints: processed_hints,
                } => {
                    normalized.push(ImageContent {
                        kind_image: kiana_ai::types::ImageKind::Image,
                        data,
                        mime_type,
                    });
                    hints.extend(processed_hints);
                }
                kiana_core::image_process::ProcessImageResult::Err { message } => {
                    hints.push(message)
                }
            }
        }
        (normalized, hints)
    }

    /// Enqueues a user message and publishes the new pending queue.
    pub(super) fn queue_message(
        &self,
        kind: PendingMessageKind,
        text: String,
        images: Option<Vec<ImageContent>>,
        requirement: Option<(String, RequirementSource)>,
    ) -> PendingMessageId {
        let mut content = vec![text_content(text)];
        if let Some(images) = images {
            content.extend(images.into_iter().map(UserContentBlock::Image));
        }
        let message = AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Blocks(content),
            timestamp: now_ms(),
        }));
        let id = if let Some((original_text, source)) = requirement {
            let weak = lock(&self.self_ref).clone();
            let session_id = self.session_id();
            self.agent.enqueue_tracked_message_with_delivery(
                kind,
                message,
                move |message, edited| {
                    let Some(core) = weak.upgrade() else {
                        return;
                    };
                    // MessageEnd listeners report canonical write failure through this slot.
                    let persistence_failed = lock(&core.persistence_error).is_some();
                    // Dispose removes this subscription before returning.
                    let subscription = lock(&core.subscription);
                    if persistence_failed
                        || subscription.is_none()
                        || core.session_id() != session_id
                    {
                        return;
                    }
                    let text = if edited {
                        agent_message_text(message)
                    } else {
                        original_text
                    };
                    core.record_requirement_best_effort(&text, source);
                },
            )
        } else {
            self.agent.enqueue_tracked_message(kind, message)
        };
        if matches!(
            kind,
            PendingMessageKind::Steering | PendingMessageKind::FollowUp
        ) {
            self.pending_state().steering.notify_waiters();
        }
        self.emit_queue_update();
        id
    }

    pub(super) fn throw_if_extension_command(&self, text: &str) -> Result<(), AgentSessionError> {
        let command_name = match text.find(' ') {
            Some(index) => &text[1..index],
            None => &text[1..],
        };
        if let Some(runner) = self.runner()
            && runner.get_command(command_name).is_some()
        {
            return Err(AgentSessionError::ExtensionCommandCannotBeQueued {
                command_name: command_name.to_string(),
            });
        }
        Ok(())
    }

    /// `_queueUserInput`：steering/follow-up 的公共入口。流式时才构造
    /// `streaming_behavior`（传给 input 扩展事件），先跑 input 处理器（可能拦截或改写），
    /// 再展开 skill 命令与 prompt 模板，最后入对应队列。
    pub(super) async fn queue_user_input(
        &self,
        text: String,
        images: Option<Vec<ImageContent>>,
        behavior: DeliverMode,
        source: InputSource,
    ) -> Result<QueuedInputDisposition, AgentSessionError> {
        let original_text = text.clone();
        let requirement_source = RequirementSource::from_input_source(Some(source));
        if text.starts_with('/') {
            self.throw_if_extension_command(&text)?;
        }
        let streaming_behavior = if self.is_agent_run_active.load(Ordering::SeqCst) {
            Some(match behavior {
                DeliverMode::Steer => StreamingBehavior::Steer,
                DeliverMode::FollowUp => StreamingBehavior::FollowUp,
            })
        } else {
            None
        };
        let Some((text, images)) = self
            .run_input_handlers(text, images, source, streaming_behavior)
            .await
        else {
            return Ok(QueuedInputDisposition::Handled);
        };
        let mut expanded = self.expand_skill_command_async(&text).await;
        expanded = kiana_resources::prompts::expand_prompt_template(
            &expanded,
            &self.prompt_templates_snapshot(),
        );
        let kind = match behavior {
            DeliverMode::Steer => PendingMessageKind::Steering,
            DeliverMode::FollowUp => PendingMessageKind::FollowUp,
        };
        self.queue_message(
            kind,
            expanded,
            images,
            Some((original_text, requirement_source)),
        );
        Ok(QueuedInputDisposition::Queued)
    }
}
