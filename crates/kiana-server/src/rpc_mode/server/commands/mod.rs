//! Legacy RPC command handlers grouped by the operation they dispatch.

mod approvals;
pub(super) mod checkpoints;

pub(crate) use checkpoints::checkpoint_action;
mod prompt;
mod session_files;
mod settings;
mod shell;
mod side;

pub(crate) use side::SideState;

use std::sync::Arc;

use serde_json::Value;

use crate::rpc_mode::approval::response_id;
use crate::rpc_mode::js_values::js_string;
use crate::rpc_mode::wire::{success_response, to_value};
use crate::rpc_types::RpcResponse;

use super::{AgentSessionFacade, RpcServer, lock};

impl RpcServer {
    /// 33 个命令的分发（TS 的 `handleCommand`）。
    ///
    /// `Ok(None)` 表示不立即响应（只有 `prompt`）；`Err` 由 [`Self::handle_input_line`] 的
    /// catch 转成 `{id?, type:"response", command:<原始 type>, success:false, error}`。
    pub(super) async fn handle_command(
        self: &Arc<Self>,
        command: &Value,
    ) -> Result<Option<RpcResponse>, String> {
        let id = response_id(command);
        let type_text = command
            .as_object()
            .and_then(|map| map.get("type"))
            .and_then(Value::as_str);
        let Some(type_text) = type_text else {
            return Err(format!(
                "Unknown command: {}",
                js_string(command.as_object().and_then(|map| map.get("type")))
            ));
        };
        let session = self.session();
        match type_text {
            "prompt" => {
                self.spawn_prompt(session, command, id);
                Ok(None)
            }
            "steer" => prompt::steer(session.as_ref(), command, id).await,
            "follow_up" => prompt::follow_up(session.as_ref(), command, id).await,
            "abort" => {
                session.abort().await;
                Ok(Some(success_response(id, "abort", None)))
            }
            "clear_queue" => prompt::clear_queue(session.as_ref(), id),

            "side_open" | "side_prompt" | "side_abort" | "side_close" | "side_bring_back"
            | "side_set_tools" | "side_set_model" | "side_state" => {
                self.side_dispatch(command, id).await
            }

            "question.capability" => self.question_capability(type_text, command, id),

            "work.approval_capability" => {
                self.approval_capability(&session, type_text, command, id)
                    .await
            }
            "work.approvals" => self.approvals(session.as_ref(), command, id).await,
            "work.approve" | "work.deny" => {
                self.decide_approval(session.as_ref(), type_text, command, id)
                    .await
            }

            "get_state" => {
                let mut state = self.session_state_value(&session)?;
                if command.get("includeResources").and_then(Value::as_bool) == Some(true) {
                    state["resources"] = serde_json::to_value(
                        kiana_session::resource_panels::inventory(&session.agent_session()),
                    )
                    .map_err(|e| e.to_string())?;
                }
                Ok(Some(success_response(id, "get_state", Some(state))))
            }
            "set_model" => settings::set_model(session.as_ref(), command, id).await,
            "cycle_model" => settings::cycle_model(session.as_ref(), id).await,
            "get_available_models" => settings::get_available_models(session.as_ref(), id),
            "set_thinking_level" => settings::set_thinking_level(session.as_ref(), command, id),
            "cycle_thinking_level" => settings::cycle_thinking_level(session.as_ref(), id),
            "get_available_thinking_levels" => {
                settings::get_available_thinking_levels(session.as_ref(), id)
            }
            "set_steering_mode" => self.set_steering_mode(session.as_ref(), command, id),
            "set_follow_up_mode" => self.set_follow_up_mode(session.as_ref(), command, id),
            "compact" => settings::compact(session.as_ref(), command, id).await,
            "set_auto_compaction" => self.set_auto_compaction(session.as_ref(), command, id),
            "set_auto_retry" => settings::set_auto_retry(session.as_ref(), command, id),
            "abort_retry" => {
                session.abort_retry();
                Ok(Some(success_response(id, "abort_retry", None)))
            }

            "bash" => self.handle_bash_command(&session, command, id).await,
            "abort_bash" => {
                session.abort_bash();
                Ok(Some(success_response(id, "abort_bash", None)))
            }

            "new_session" => self.handle_new_session(command, id).await,
            "get_session_stats" => Ok(Some(success_response(
                id,
                "get_session_stats",
                Some(to_value(&session.get_session_stats())?),
            ))),
            "export_html" => session_files::export_html(session.as_ref(), command, id).await,
            "switch_session" => self.handle_switch_session(command, id).await,
            "fork" => self.handle_fork(command, id).await,
            "clone" => self.handle_clone(session.as_ref(), id).await,
            "list_checkpoints" | "preview_checkpoint" | "restore_checkpoint"
            | "undo_checkpoint" => {
                checkpoints::execute(
                    session.as_ref(),
                    &self.checkpoint_undo,
                    type_text,
                    command,
                    id,
                )
                .await
            }
            "get_fork_messages" => session_files::get_fork_messages(session.as_ref(), id),
            "get_entries" => session_files::get_entries(session.as_ref(), command, id).await,
            "get_tree" => session_files::get_tree(session.as_ref(), id).await,
            "get_last_assistant_text" => {
                session_files::get_last_assistant_text(session.as_ref(), id)
            }
            "set_session_name" => session_files::set_session_name(session.as_ref(), command, id),
            "get_messages" => session_files::get_messages(session.as_ref(), id).await,
            "get_commands" => session_files::get_commands(session.as_ref(), id),

            other => Err(format!("Unknown command: {other}")),
        }
    }
}
