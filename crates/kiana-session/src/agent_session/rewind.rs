//! Rewind an active conversation branch and its associated workspace snapshot.

use super::*;
use crate::checkpoint::{CheckpointError, RestoreReport};

pub const REWIND_NO_MAPPING_WARNING: &str =
    "No checkpoint mapping for this message; restoring the latest checkpoint instead.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindMode {
    CodeOnly,
    ConversationOnly,
    CodeAndConversation,
}

#[derive(Debug, thiserror::Error)]
pub enum RewindError {
    #[error(transparent)]
    Session(#[from] AgentSessionError),
    #[error(transparent)]
    Checkpoint(#[from] CheckpointError),
    #[error("Cannot rewind: {0}")]
    SessionRefused(String),
    #[error("Rewind is unavailable in a side conversation")]
    SideActive,
    #[error("The target is not a user message on the active branch: {0}")]
    InvalidTurn(String),
    #[error("Checkpoints are not enabled for this session")]
    CheckpointsDisabled,
    #[error("No checkpoint mapping for this message: {0}")]
    MissingMapping(String),
    #[error("Conversation rewind failed: {navigation}; workspace rollback failed: {rollback}")]
    Rollback {
        navigation: AgentSessionError,
        rollback: CheckpointError,
    },
}

#[derive(Debug, Default)]
pub struct RewindReport {
    pub code: Option<RestoreReport>,
    pub conversation: Option<TreeNavigationResult>,
    pub warning: Option<&'static str>,
}

impl AgentSession {
    pub(crate) fn check_rewind_ready(&self) -> Result<(), RewindError> {
        if self.is_streaming()
            || self.core.agent.is_streaming()
            || self.core.is_emitting_agent_settled.load(Ordering::SeqCst)
        {
            return Err(AgentSessionError::TreeWhileStreaming.into());
        }
        if self.is_compacting() {
            return Err(AgentSessionError::TreeWhileCompacting.into());
        }
        if self.core.side_active() {
            return Err(RewindError::SideActive);
        }
        if let Some(refusal) = self.execution_refusal() {
            return Err(RewindError::SessionRefused(refusal.to_owned()));
        }
        Ok(())
    }

    /// Rewind to immediately before a user message on the active branch.
    pub async fn rewind(
        &self,
        turn_entry_id: &str,
        mode: RewindMode,
    ) -> Result<RewindReport, RewindError> {
        self.check_rewind_ready()?;
        let (turn, is_leaf) = self.core.with_session(|manager| {
            let turn = manager.get_branch(None).into_iter().find_map(|entry| {
                if let SessionEntry::Message(message) = entry
                    && message.id == turn_entry_id
                    && message.message.role() == "user"
                    && message
                        .parent_id
                        .as_deref()
                        .is_none_or(|id| manager.get_entry(id).is_some())
                {
                    return Some(message);
                }
                None
            });
            (turn, manager.get_leaf_id() == Some(turn_entry_id))
        });
        let turn = turn.ok_or_else(|| RewindError::InvalidTurn(turn_entry_id.to_owned()))?;
        if mode == RewindMode::ConversationOnly {
            let conversation = if is_leaf {
                // Tree navigation treats its current leaf as a no-op, even for a user entry.
                self.rewind_conversation_to(turn.parent_id.as_deref(), &turn.message)?
            } else {
                self.navigate_tree(turn.id, NavigateTreeOptions::default())
                    .await?
            };
            return Ok(RewindReport {
                conversation: Some(conversation),
                ..Default::default()
            });
        }

        let mapping = self
            .checkpoint_mappings()
            .into_iter()
            .find(|mapping| mapping.turn_entry_id == turn_entry_id);
        let (code, warning) = match mapping {
            Some(mapping) => (self.restore_checkpoint_at(&mapping.commit_sha)?, None),
            None if mode == RewindMode::CodeOnly => {
                (self.restore_checkpoint()?, Some(REWIND_NO_MAPPING_WARNING))
            }
            None => return Err(RewindError::MissingMapping(turn_entry_id.to_owned())),
        };
        let code = code.ok_or(RewindError::CheckpointsDisabled)?;
        let conversation = if mode == RewindMode::CodeAndConversation {
            // Keep restore and the leaf update in a single synchronous section. Tree
            // navigation's extension hooks can suspend before or after the leaf update.
            match self.rewind_conversation_to(turn.parent_id.as_deref(), &turn.message) {
                Ok(result) => Some(result),
                Err(navigation) => match code.rollback() {
                    Ok(_) => return Err(navigation.into()),
                    Err(rollback) => {
                        return Err(RewindError::Rollback {
                            navigation,
                            rollback,
                        });
                    }
                },
            }
        } else {
            None
        };
        Ok(RewindReport {
            code: Some(code),
            conversation,
            warning,
        })
    }

    fn rewind_conversation_to(
        &self,
        parent_id: Option<&str>,
        message: &AgentMessage,
    ) -> Result<TreeNavigationResult, AgentSessionError> {
        self.core
            .with_session_mut(|manager| match parent_id {
                Some(id) => manager.branch(id),
                None => {
                    manager.reset_leaf();
                    Ok(())
                }
            })
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
        self.core.refresh_finalized_context();
        self.restore_tools_from_transcript(&[]);
        Ok(TreeNavigationResult {
            editor_text: Some(agent_message_text(message)),
            ..Default::default()
        })
    }
}
