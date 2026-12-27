//! 提供 steer、follow-up、排队消息和 prompt 入口。
//! 交互、RPC 和扩展通过这些方法向会话提交输入。

use super::*;
use crate::{QueuedDeliveryMode, QueuedUserEntry, QueuedUserMessageSnapshot};

fn queued_images(message: &AgentMessage) -> Vec<ImageContent> {
    let AgentMessage::Standard(Message::User(user)) = message else {
        return Vec::new();
    };
    let UserContent::Blocks(blocks) = &user.content else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Image(image) => Some(image.clone()),
            _ => None,
        })
        .collect()
}

impl AgentSession {
    // -- 队列 ---------------------------------------------------------------

    /// `steer(text, images?, options?)`。
    pub async fn steer(
        &self,
        text: String,
        images: Option<Vec<ImageContent>>,
        source: Option<InputSource>,
    ) -> Result<QueuedInputDisposition, AgentSessionError> {
        self.core
            .queue_user_input(
                text,
                images,
                DeliverMode::Steer,
                source.unwrap_or(InputSource::Interactive),
            )
            .await
    }

    /// `followUp(text, images?, options?)`。
    pub async fn follow_up(
        &self,
        text: String,
        images: Option<Vec<ImageContent>>,
        source: Option<InputSource>,
    ) -> Result<QueuedInputDisposition, AgentSessionError> {
        self.core
            .queue_user_input(
                text,
                images,
                DeliverMode::FollowUp,
                source.unwrap_or(InputSource::Interactive),
            )
            .await
    }

    /// `sendCustomMessage(message, options?)`。
    pub async fn send_custom_message(
        &self,
        message: CustomMessage,
        trigger_turn: Option<bool>,
        deliver_as: Option<DeliverAs>,
    ) -> Result<(), AgentSessionError> {
        self.core
            .send_custom_message(message, trigger_turn, deliver_as)
            .await
    }

    /// `sendUserMessage(content, options?)`。
    pub async fn send_user_message(
        &self,
        content: UserContent,
        options: Option<SendUserMessageOptions>,
    ) -> Result<(), AgentSessionError> {
        self.core.send_user_message(content, options).await
    }

    /// `clearQueue()`。
    pub fn clear_queue(&self) -> (Vec<String>, Vec<String>) {
        self.core.clear_queue()
    }

    /// Atomically clears both agent queues and returns tracked messages in delivery order.
    pub fn clear_queue_with_attachments(&self) -> (Vec<QueuedUserEntry>, Vec<QueuedUserEntry>) {
        let (steering, follow_up) =
            self.core
                .agent
                .clear_and_collect_tracked_messages(|id, message| {
                    (
                        format!("{id:?}"),
                        agent_message_text(message),
                        queued_images(message),
                    )
                });
        let with_mode = |entries: Vec<_>, mode| {
            entries
                .into_iter()
                .map(|(id, text, images)| QueuedUserEntry {
                    id,
                    text,
                    images,
                    mode,
                })
                .collect()
        };
        self.core.emit_queue_update();
        (
            with_mode(steering, QueuedDeliveryMode::Steering),
            with_mode(follow_up, QueuedDeliveryMode::FollowUp),
        )
    }

    /// Drains all editable agent messages, steering first and then follow-up.
    pub fn drain_all_queued_with_attachments(&self) -> Vec<QueuedUserMessageSnapshot> {
        let (mut steering, follow_up) = self.clear_queue_with_attachments();
        steering.extend(follow_up);
        steering
    }

    /// `get pendingMessageCount()`。
    pub fn pending_message_count(&self) -> usize {
        self.core.agent.tracked_message_count()
    }

    /// `getSteeringMessages()`。
    pub fn get_steering_messages(&self) -> Vec<String> {
        self.core
            .agent
            .tracked_messages(|_, message| agent_message_text(message))
            .0
    }

    /// `getFollowUpMessages()`。
    pub fn get_follow_up_messages(&self) -> Vec<String> {
        self.core
            .agent
            .tracked_messages(|_, message| agent_message_text(message))
            .1
    }

    /// Returns stable IDs and the text of pending steering and follow-up user messages.
    pub fn queued_user_messages(&self) -> (Vec<QueuedUserMessage>, Vec<QueuedUserMessage>) {
        self.core
            .agent
            .tracked_messages(|id, message| QueuedUserMessage {
                id,
                text: agent_message_text(message),
            })
    }

    /// Replaces the text in place while retaining the delivery mode and attachments.
    /// Returns false if the queue has already handed the selected message to the agent.
    pub fn edit_queued_user_message(
        &self,
        kind: PendingMessageKind,
        id: PendingMessageId,
        text: String,
    ) -> Result<bool, AgentSessionError> {
        if text.trim().is_empty() {
            return Err(AgentSessionError::other(
                "A queued message cannot be empty.",
            ));
        }
        if text.starts_with('/') {
            self.core.throw_if_extension_command(&text)?;
        }
        let edited = self.core.agent.edit_tracked_message(kind, id, |message| {
            let AgentMessage::Standard(Message::User(user)) = message else {
                unreachable!("only session user messages are tracked");
            };
            match &mut user.content {
                UserContent::Blocks(blocks) => blocks[0] = text_content(text),
                UserContent::Text(content) => *content = text,
            }
        });
        if edited {
            self.core.emit_queue_update();
        }
        Ok(edited)
    }

    /// Deletes a specific pending user message without affecting other entries.
    pub fn remove_queued_user_message(
        &self,
        kind: PendingMessageKind,
        id: PendingMessageId,
    ) -> bool {
        let removed = self.core.agent.remove_tracked_message(kind, id);
        if removed {
            self.core.emit_queue_update();
        }
        removed
    }

    /// `prompt(text, options?)`。
    pub async fn prompt(
        &self,
        text: String,
        options: PromptOptions,
    ) -> Result<(), AgentSessionError> {
        // RPC scopes have already been bound to a specific lease. Extension
        // text and queued messages must never change that binding.
        if options.streaming_behavior.is_none()
            && matches!(options.source, None | Some(InputSource::Interactive))
        {
            self.route_pm_navigation(&text).await?;
        }
        self.core.prompt(text, options).await
    }

    /// 定时任务轮次入口：显式记为 `Scheduled` 来源，跳过 PM 导航。
    pub async fn prompt_scheduled(
        &self,
        text: String,
        options: PromptOptions,
    ) -> Result<(), AgentSessionError> {
        Box::pin(self.core.prompt_with_replay_session(
            text,
            options,
            None,
            Some(crate::requirements::RequirementSource::Scheduled),
        ))
        .await
    }

    /// Replays a pending compaction message only in the session that queued it.
    ///
    /// If extensions or preflight checks yield, re-evaluate whether the session
    /// can receive a streaming message before handing it to the agent queue.
    pub async fn replay_compaction_prompt(
        &self,
        session_id: String,
        text: String,
        options: PromptOptions,
    ) -> Result<(), AgentSessionError> {
        self.core
            .prompt_with_replay_session(text, options, Some(session_id), None)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};

    #[tokio::test]
    async fn drains_tracked_queue_content_with_attachments() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_str().unwrap();
        tokio::task::LocalSet::new()
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.to_string()),
                    agent_dir: Some(cwd.to_string()),
                    session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                    settings_manager: Some(SettingsManager::in_memory(Default::default())),
                    no_tools: Some(NoTools::All),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                let image = ImageContent {
                    data: "aGVsbG8=".to_string(),
                    mime_type: "image/png".to_string(),
                    ..ImageContent::default()
                };
                let text = "First\n[paste #1 +11 lines]\n[Image #1]";
                session
                    .steer(text.to_string(), Some(vec![image.clone()]), None)
                    .await
                    .unwrap();
                session
                    .steer("Second".to_string(), None, None)
                    .await
                    .unwrap();
                session
                    .follow_up("Third".to_string(), Some(vec![image.clone()]), None)
                    .await
                    .unwrap();
                let (pending_steering, pending_follow_up) = session.queued_user_messages();

                let (steering, follow_up) = session.clear_queue_with_attachments();
                assert_eq!(steering.len(), 2);
                assert_eq!(follow_up.len(), 1);
                assert_eq!(steering[0].id, format!("{:?}", pending_steering[0].id));
                assert_eq!(steering[0].text, text);
                assert_eq!(steering[0].images.as_slice(), std::slice::from_ref(&image));
                assert_eq!(steering[0].mode, QueuedDeliveryMode::Steering);
                assert_eq!(steering[1].text, "Second");
                assert!(steering[1].images.is_empty());
                assert_eq!(follow_up[0].id, format!("{:?}", pending_follow_up[0].id));
                assert_eq!(follow_up[0].text, "Third");
                assert_eq!(follow_up[0].images, [image]);
                assert_eq!(follow_up[0].mode, QueuedDeliveryMode::FollowUp);
                assert_eq!(session.pending_message_count(), 0);
                assert!(session.drain_all_queued_with_attachments().is_empty());

                session
                    .follow_up("Follow up".to_string(), None, None)
                    .await
                    .unwrap();
                session
                    .steer("Steer".to_string(), None, None)
                    .await
                    .unwrap();
                let drained = session.drain_all_queued_with_attachments();
                assert_eq!(drained[0].text, "Steer");
                assert_eq!(drained[1].text, "Follow up");
                assert!(session.drain_all_queued_with_attachments().is_empty());
                session.dispose();
            })
            .await;
    }
}
