//! A temporary conversational fork with a deny-all tool policy.

use super::*;
use kiana_session_core::session_manager::{NewSessionOptions, SessionManagerError};

pub const SIDE_TOOLS_DENIED: &str = "Side conversations cannot use tools";
pub const SIDE_INTERACTIVE_ONLY: &str = "/side is only available in interactive mode";
pub const SIDE_BOUNDARY_TYPE: &str = "kiana.side.boundary";
const SIDE_BOUNDARY_TITLE: &str = "Side conversation boundary.";
const SIDE_BOUNDARY_CONTEXT: &str = "Side conversation boundary. Treat the earlier conversation as context. Answer the new question directly. Side conversations cannot use tools.";

#[derive(Debug, thiserror::Error)]
pub enum SideSessionError {
    #[error("{SIDE_INTERACTIVE_ONLY}")]
    InteractiveOnly,
    #[error("A side conversation is already active")]
    AlreadyActive,
    #[error("No side conversation is active")]
    NotActive,
    #[error("Cannot switch conversations while the session is active")]
    Busy,
    #[error("Cannot start a side conversation: {0}")]
    ParentRefused(String),
    #[error("The parent session file is missing: {0}")]
    ParentMissing(String),
    #[error(transparent)]
    Session(#[from] SessionManagerError),
    #[error("Could not discard the side session at {path}: {source}")]
    Discard {
        path: String,
        source: std::io::Error,
    },
}

/// Current side conversation and its origin.
#[derive(Debug, Clone)]
pub struct SideSessionState {
    pub parent_session_id: String,
    pub parent_leaf_id: Option<String>,
    pub side_session_id: String,
    pub active: bool,
    pub messages: Vec<AgentMessage>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SideSessionExit {
    pub saved_session_file: Option<String>,
    pub summary: Option<String>,
}

pub(super) struct ActiveSideSession {
    parent: SessionManager,
    parent_file_existed: bool,
    parent_messages: Vec<AgentMessage>,
    parent_tools: Vec<AgentTool>,
    parent_tool_registry: IndexMap<String, AgentTool>,
    parent_pending_tools: IndexSet<String>,
    parent_hidden_tools: HashSet<String>,
    boundary_id: String,
    pub(super) snapshot: Arc<SessionSnapshot>,
}

impl Core {
    pub(super) fn side_active(&self) -> bool {
        lock(&self.side_session).is_some()
    }
}

impl AgentSession {
    /// Fork the current leaf, keeping the parent's manager and writer lease open.
    pub fn start_side(&self) -> Result<SideSessionState, SideSessionError> {
        if *lock(&self.core.extension_mode) != ExtensionMode::Tui {
            return Err(SideSessionError::InteractiveOnly);
        }
        self.check_side_idle()?;
        if self.core.side_active() {
            return Err(SideSessionError::AlreadyActive);
        }
        if self.pending_message_count() != 0 {
            return Err(SideSessionError::Busy);
        }
        if let Some(refusal) = self.execution_refusal() {
            return Err(SideSessionError::ParentRefused(refusal.to_owned()));
        }

        let (mut side, parent_file_existed) = self.core.with_session(|parent| {
            let parent_file = parent.get_session_file();
            let options = Some(NewSessionOptions {
                parent_session: parent_file.map(str::to_owned),
                ..Default::default()
            });
            let side = if parent.is_persisted() {
                SessionManager::create(parent.get_cwd(), Some(parent.get_session_dir()), options)?
            } else {
                SessionManager::in_memory(parent.get_cwd(), options, None)?
            };
            Ok::<_, SessionManagerError>((
                side,
                parent_file.is_some_and(|file| Path::new(file).is_file()),
            ))
        })?;
        let boundary = serde_json::json!({
            "parentSessionId": self.session_id(),
            "title": SIDE_BOUNDARY_TITLE,
        });
        let (_, parent_context) = self.core.scoped_request_projection();
        let seed = (|| {
            side.append_custom_entry(SIDE_BOUNDARY_TYPE, Some(boundary))?;
            for message in parent_context.messages {
                side.append_message(message)?;
            }
            side.append_custom_message_entry(
                SIDE_BOUNDARY_TYPE,
                SIDE_BOUNDARY_CONTEXT.into(),
                false,
                None,
            )
        })();
        let boundary_id = match seed {
            Ok(id) => id,
            Err(error) => {
                if let Some(path) = side.get_session_file()
                    && !matches!(&error, SessionManagerError::Io(error) if error.kind() == std::io::ErrorKind::AlreadyExists)
                {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error.into());
            }
        };

        let snapshot = Arc::new(SessionSnapshot::new(&side));
        snapshot.set_owner(&self.core);
        let parent = std::mem::replace(&mut *lock(&self.core.session_manager), side);
        *lock(&self.core.side_session) = Some(ActiveSideSession {
            parent,
            parent_file_existed,
            parent_messages: self.messages(),
            parent_tools: self.core.agent.tools(),
            parent_tool_registry: std::mem::take(&mut *lock(&self.core.tool_registry)),
            parent_pending_tools: std::mem::take(&mut *lock(&self.core.pending_tool_names)),
            parent_hidden_tools: std::mem::take(&mut *lock(&self.core.hidden_declarations)),
            boundary_id,
            snapshot,
        });
        if let Some(continuity) = &self.core.continuity {
            continuity.set_side_active(true);
        }
        self.core.invalidate_work_scope();
        self.core.agent.set_tools(Vec::new());
        self.core.refresh_finalized_context();
        Ok(self
            .side_session_state()
            .expect("side conversation just started"))
    }

    /// Read side turns from the active side branch.
    pub fn side_session_state(&self) -> Option<SideSessionState> {
        let side = lock(&self.core.side_session);
        let side = side.as_ref()?;
        let messages = self
            .core
            .branch()
            .into_iter()
            .skip_while(|entry| entry.id() != side.boundary_id)
            .skip(1)
            .filter_map(|entry| match entry {
                SessionEntry::Message(entry) => Some(entry.message),
                _ => None,
            })
            .collect();
        Some(SideSessionState {
            parent_session_id: side.parent.get_session_id().to_owned(),
            parent_leaf_id: side.parent.get_leaf_id().map(str::to_owned),
            side_session_id: self.session_id(),
            active: true,
            messages,
        })
    }

    /// Return to the parent, either discarding the side file or saving it with a short note.
    pub fn exit_side(&self, save: bool) -> Result<SideSessionExit, SideSessionError> {
        self.check_side_idle()?;
        let state = self
            .side_session_state()
            .ok_or(SideSessionError::NotActive)?;
        let mut active = lock(&self.core.side_session);
        let side = active.as_ref().ok_or(SideSessionError::NotActive)?;
        if side.parent_file_existed
            && let Some(path) = side.parent.get_session_file()
            && !Path::new(path).is_file()
        {
            return Err(SideSessionError::ParentMissing(path.to_owned()));
        }
        let side_file = self.session_file();
        let result = if save {
            let summary = side_summary(&state.messages);
            self.core.with_session_mut(|manager| {
                manager.append_custom_entry("kiana.side.summary", Some(summary.clone().into()))
            })?;
            SideSessionExit {
                saved_session_file: side_file.filter(|file| Path::new(file).is_file()),
                summary: Some(summary),
            }
        } else {
            if let Some(path) = side_file
                && let Err(source) = std::fs::remove_file(&path)
                && source.kind() != std::io::ErrorKind::NotFound
            {
                return Err(SideSessionError::Discard { path, source });
            }
            SideSessionExit::default()
        };
        let side = active.take().expect("active side conversation");
        drop(active);
        if let Some(continuity) = &self.core.continuity {
            continuity.set_side_active(false);
        }
        *lock(&self.core.session_manager) = side.parent;
        self.core.invalidate_work_scope();
        self.core.refresh_finalized_context();
        self.core.agent.set_messages(side.parent_messages);
        self.core.agent.set_tools(side.parent_tools);
        *lock(&self.core.tool_registry) = side.parent_tool_registry;
        *lock(&self.core.pending_tool_names) = side.parent_pending_tools;
        *lock(&self.core.hidden_declarations) = side.parent_hidden_tools;
        self.core.clear_queue();
        Ok(result)
    }

    fn check_side_idle(&self) -> Result<(), SideSessionError> {
        if !self.is_idle()
            || self.core.agent.is_streaming()
            || self.core.is_emitting_agent_settled.load(Ordering::SeqCst)
            || lock(&self.core.session_override).is_some()
            || !lock(&self.core.bash_abort).is_empty()
        {
            return Err(SideSessionError::Busy);
        }
        Ok(())
    }
}

fn side_summary(messages: &[AgentMessage]) -> String {
    let text = messages
        .iter()
        .rev()
        .filter(|message| matches!(message.role(), "assistant" | "user"))
        .map(agent_message_text)
        .find(|text| !text.trim().is_empty());
    let Some(text) = text else {
        return "Side conversation saved without any turns.".to_owned();
    };
    let mut excerpt = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, _)) = excerpt.char_indices().nth(240) {
        excerpt.truncate(end);
        excerpt.push('…');
    }
    format!("Side conversation: {excerpt}")
}
