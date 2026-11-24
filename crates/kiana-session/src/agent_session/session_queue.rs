//! 提供 steer、follow-up、排队消息和 prompt 入口。
//! 交互、RPC 和扩展通过这些方法向会话提交输入。

use super::*;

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
        self.core.prompt(text, options).await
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
            .prompt_with_replay_session(text, options, Some(session_id))
            .await
    }
}
