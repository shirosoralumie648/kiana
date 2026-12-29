//! Rewind an active conversation branch and its associated workspace snapshot.

use super::*;
use crate::checkpoint::{CheckpointError, RestoreReport};
use kiana_ext_api::events::{
    SessionBeforeTreeEvent, SessionBeforeTreeEventType, SessionTreeEvent, SessionTreeEventType,
    TreePreparation,
};
use kiana_session_core::compaction::branch_summarization::collect_entries_for_branch_summary;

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

    /// Resolve the active branch's turn mapping and preview file restoration.
    pub fn preview_rewind(
        &self,
        turn_entry_id: &str,
    ) -> Result<crate::checkpoint::RestorePreview, RewindError> {
        self.check_rewind_ready()?;
        if !self.core.with_session(|manager| manager.get_branch(None).iter().any(|entry| {
            matches!(entry, SessionEntry::Message(msg) if msg.id == turn_entry_id && msg.message.role() == "user")
        })) {
            return Err(RewindError::InvalidTurn(turn_entry_id.to_owned()));
        }
        let mapping = self
            .branch_checkpoint_mappings()
            .into_iter()
            .find(|mapping| mapping.turn_entry_id == turn_entry_id)
            .ok_or_else(|| RewindError::MissingMapping(turn_entry_id.to_owned()))?;
        let manager = self
            .checkpoint_manager()
            .ok_or(RewindError::CheckpointsDisabled)?;
        let workdir = Path::new(&self.core.cwd);
        let checkpoint = manager.resolve_checkpoint(workdir, &mapping.commit_sha)?;
        let ledger = manager.ledger(workdir)?;
        Ok(manager.preview_restore(workdir, &checkpoint.commit_sha, &ledger)?)
    }

    /// Rewind to immediately before a user message on the active branch.
    pub async fn rewind(
        &self,
        turn_entry_id: &str,
        mode: RewindMode,
    ) -> Result<RewindReport, RewindError> {
        let _activity = self.core.follower_activity();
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
            .branch_checkpoint_mappings()
            .into_iter()
            .find(|mapping| mapping.turn_entry_id == turn_entry_id);
        let runner = (mode == RewindMode::CodeAndConversation && mapping.is_some())
            .then(|| self.core.runner())
            .flatten();
        let old_leaf_id = self
            .core
            .with_session(|manager| manager.get_leaf_id().map(str::to_owned));
        if let Some(runner) = &runner
            && runner.has_handlers("session_before_tree")
        {
            if self
                .rewind_is_cancelled(runner, &turn.id, old_leaf_id.as_deref())
                .await
            {
                return Ok(RewindReport {
                    conversation: Some(TreeNavigationResult {
                        cancelled: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                });
            }
            self.check_rewind_ready()?;
            let current_leaf = self
                .core
                .with_session(|manager| manager.get_leaf_id().map(str::to_owned));
            if current_leaf != old_leaf_id {
                return Err(RewindError::SessionRefused(
                    "conversation changed while the rewind hook was running".into(),
                ));
            }
        }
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
        if let Some(runner) = runner {
            let _ = runner
                .emit(ExtensionEvent::Session(SessionEvent::Tree(
                    SessionTreeEvent {
                        event_type: SessionTreeEventType::SessionTree,
                        new_leaf_id: turn.parent_id,
                        old_leaf_id,
                        summary_entry: None,
                        from_extension: None,
                    },
                )))
                .await;
        }
        Ok(RewindReport {
            code: Some(code),
            conversation,
            warning,
        })
    }

    /// Restore an exact conversation branch previously retained by a local rewind.
    /// A later append or branch movement invalidates the undo.
    pub fn undo_rewind_conversation(
        &self,
        expected_leaf: Option<&str>,
        previous_leaf: Option<&str>,
    ) -> Result<(), RewindError> {
        let _activity = self.core.follower_activity();
        self.check_rewind_ready()?;
        self.core.with_session_mut(|manager| {
            if manager.get_leaf_id() != expected_leaf {
                return Err(RewindError::SessionRefused(
                    "conversation changed after rewind".into(),
                ));
            }
            match previous_leaf {
                Some(leaf) => manager.branch(leaf),
                None => {
                    manager.reset_leaf();
                    Ok(())
                }
            }
            .map_err(|error| RewindError::SessionRefused(error.to_string()))
        })?;
        self.core.refresh_finalized_context();
        // 回退截断后旧的思考签名不再保证有效，显式剥离而不是等接口 400。
        self.core.strip_replay_signatures_from_finalized();
        self.restore_tools_from_transcript(&[]);
        Ok(())
    }

    async fn rewind_is_cancelled(
        &self,
        runner: &ExtensionRunner,
        target_id: &str,
        old_leaf_id: Option<&str>,
    ) -> bool {
        let collected = self.core.with_session(|manager| {
            collect_entries_for_branch_summary(manager, old_leaf_id, target_id)
        });
        let result = runner
            .emit(ExtensionEvent::Session(SessionEvent::BeforeTree(
                SessionBeforeTreeEvent {
                    event_type: SessionBeforeTreeEventType::SessionBeforeTree,
                    preparation: TreePreparation {
                        target_id: target_id.to_owned(),
                        old_leaf_id: old_leaf_id.map(str::to_owned),
                        common_ancestor_id: collected.common_ancestor_id,
                        entries_to_summarize: collected.entries,
                        user_wants_summary: false,
                        custom_instructions: None,
                        replace_instructions: None,
                        label: None,
                    },
                    signal: CancellationToken::new(),
                },
            )))
            .await;
        matches!(result, Ok(Some(ExtensionEventResult::SessionBeforeTree(result))) if result.cancel == Some(true))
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
        // 回退截断后旧的思考签名不再保证有效，显式剥离而不是等接口 400。
        self.core.strip_replay_signatures_from_finalized();
        self.restore_tools_from_transcript(&[]);
        Ok(TreeNavigationResult {
            editor_text: Some(agent_message_text(message)),
            ..Default::default()
        })
    }
}
