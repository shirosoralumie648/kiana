use std::path::{Path, PathBuf};

use kiana_session_core::work_protocol::{
    MAX_SAFE_SEQ, SCHEMA_VERSION, TRANSPORT_VERSION,
    commands::{
        ApprovalDecide, ApprovalDecideBatch, ApprovalDecision, AttentionClaim, AttentionResponse,
        FocusUse, InboxAck, InboxRead, NotifyAck, WorkCommand, WorkCommandRequest,
    },
    errors::{ErrorCode, ProtocolError},
    framing::encode_frame,
    hello::{ConfigGet, ConfigSet},
    manifest,
    partitions::{DetailKind, DetailReadParams},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::security::{WindowRole, jailed_evidence_path};

macro_rules! registry {
    ($( $variant:ident($args:ty) => $invoke:ident, $wire:expr; )+) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum CommandName { $( $variant, )+ }

        impl CommandName {
            pub const ALL: &[Self] = &[$(Self::$variant,)+];

            pub const fn invoke(self) -> &'static str {
                match self { $(Self::$variant => stringify!($invoke),)+ }
            }

            pub const fn wire(self) -> Option<&'static str> {
                match self { $(Self::$variant => $wire,)+ }
            }

            pub fn decode(self, role: WindowRole, args: Value) -> Result<ShellCommand, ErrorCode> {
                if !role.allows(self) {
                    return Err(ErrorCode::CapabilityDenied);
                }
                if self == Self::WorkCommand {
                    validate_work_command_name(&args)?;
                }
                match self { $(Self::$variant => decode_args(args).map(ShellCommand::$variant),)+ }
            }
        }

        #[derive(Debug)]
        pub enum ShellCommand { $( $variant($args), )+ }

        impl ShellCommand {
            pub fn name(&self) -> CommandName {
                match self { $(Self::$variant(_) => CommandName::$variant,)+ }
            }
        }

        #[cfg(feature = "tauri-runtime")]
        pub mod runtime {
            use std::sync::atomic::{AtomicU64, Ordering};

            use super::*;

            struct State {
                backend: Box<dyn Backend + Send + Sync>,
                request_id: AtomicU64,
            }

            $(
                #[tauri::command]
                fn $invoke(
                    window: tauri::WebviewWindow,
                    state: tauri::State<'_, State>,
                    request: tauri::ipc::Request<'_>,
                ) -> Result<Value, ProtocolError> {
                    let role = WindowRole::from_label(window.label()).map_err(ProtocolError::new)?;
                    let tauri::ipc::InvokeBody::Json(params) = request.body() else {
                        return Err(ProtocolError::new(ErrorCode::InvalidParams));
                    };
                    let call = CommandName::$variant
                        .decode(role, params.clone())
                        .map_err(ProtocolError::new)?;
                    let id = state.request_id.fetch_add(1, Ordering::Relaxed);
                    call.dispatch(role, &format!("c-{id}"), state.backend.as_ref())
                }
            )+

            pub fn run(backend: Box<dyn Backend + Send + Sync>) -> tauri::Result<()> {
                use std::sync::Arc;
                use tauri::{Emitter, Manager, RunEvent};

                tauri::Builder::default()
                    .manage(State {
                        backend,
                        request_id: AtomicU64::new(1),
                    })
                    .setup(|app| {
                        let handle = app.handle().clone();
                        let state = app.state::<State>();
                        state.backend.set_event_sink(Arc::new(move |frame| {
                            let _ = handle.emit("host://event", frame);
                        }));
                        Ok(())
                    })
                    .invoke_handler(tauri::generate_handler![$($invoke),+])
                    .build(tauri::generate_context!())?
                    .run(|app_handle, event| {
                        if matches!(event, RunEvent::Exit) {
                            app_handle.state::<State>().backend.shutdown();
                        }
                    });
                Ok(())
            }
        }
    };
}

registry! {
    FocusUse(FocusUse) => focus_use, Some("focus.use");
    InboxRead(InboxRead) => inbox_read, Some("inbox.read");
    InboxAck(InboxAck) => inbox_ack, Some("inbox.ack");
    AttentionClaim(AttentionClaim) => attention_claim, Some("attention.claim");
    AttentionResponse(AttentionResponse) => attention_response, Some("attention.response");
    DetailRead(DetailReadParams) => detail_read, Some("detail.read");
    ApprovalDecide(ApprovalDecide) => approval_decide, Some("approval.decide");
    NotifyAck(NotifyAck) => notify_ack, Some("notify.ack");
    WorkCommand(Box<WorkCommandRequest>) => work_command, Some("work.command");
    SettingsDescribe(ConfigGet) => settings_describe, Some("config.get");
    SettingsApply(ConfigSet) => settings_apply, Some("config.set");
    EvidenceOpen(EvidenceOpen) => evidence_open, None;
    ApprovalDecideBatch(BatchDecision) => approval_decide_batch, Some("approval.decide_batch");
    HostStatus(NoParams) => host_status, None;
    HostRestart(NoParams) => host_restart, None;
    LogsTail(LogsTail) => logs_tail, None;
    SchemaGet(NoParams) => schema_get, None;
}

pub const WORK_COMMANDS: &[WorkCommand] = &[
    WorkCommand::PlanApprove,
    WorkCommand::PlanReject,
    WorkCommand::PlanChangeGoal,
    WorkCommand::PlanForceAccept,
    WorkCommand::RunPause,
    WorkCommand::RunResume,
    WorkCommand::AcceptanceSubmit,
    WorkCommand::AcceptanceProve,
    WorkCommand::AcceptanceReplan,
    WorkCommand::AcceptanceCloseOrReconcile,
    WorkCommand::AcceptanceAcceptUnverified,
    WorkCommand::BudgetTopupTemporary,
    WorkCommand::BudgetTopupPermanent,
    WorkCommand::BudgetAcceptPartial,
    WorkCommand::BudgetWait,
    WorkCommand::MemoryCandidatePromote,
    WorkCommand::MemoryCandidateDiscard,
];

#[derive(Debug, Deserialize, Serialize)]
pub struct BatchDecision {
    #[serde(default = "deny")]
    pub decision: ApprovalDecision,
    #[serde(flatten)]
    pub request: ApprovalDecideBatch,
}

fn deny() -> ApprovalDecision {
    ApprovalDecision::Deny
}

#[derive(Debug, Deserialize, Serialize)]
pub struct EvidenceOpen {
    pub evidence_id: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct LogsTail {
    pub limit: u32,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct NoParams {}

fn validate_work_command_name(args: &Value) -> Result<(), ErrorCode> {
    let command = args["command"].as_str().ok_or(ErrorCode::InvalidParams)?;
    if WORK_COMMANDS
        .iter()
        .any(|candidate| candidate.as_str() == command)
    {
        Ok(())
    } else if WorkCommand::ALL
        .iter()
        .any(|candidate| candidate.as_str() == command)
    {
        Err(ErrorCode::CapabilityDenied)
    } else if manifest()["methods"][command]["deprecated"] == true {
        Err(ErrorCode::DeprecatedMethod)
    } else {
        Err(ErrorCode::MethodNotFound)
    }
}

fn decode_args<T: DeserializeOwned + Serialize>(args: Value) -> Result<T, ErrorCode> {
    if !args.is_object() {
        return Err(ErrorCode::InvalidParams);
    }
    let parsed = T::deserialize(&args).map_err(|_| ErrorCode::InvalidParams)?;
    if !has_only_known_fields(&args, &as_value(&parsed)?) {
        return Err(ErrorCode::InvalidParams);
    }
    Ok(parsed)
}

// The shared protocol structs tolerate additive fields. The IPC boundary is closed.
fn has_only_known_fields(input: &Value, normalized: &Value) -> bool {
    match input {
        Value::Object(fields) => fields.iter().all(|(key, value)| {
            normalized
                .get(key)
                .is_some_and(|known| has_only_known_fields(value, known))
        }),
        Value::Array(items) => items.iter().enumerate().all(|(index, value)| {
            normalized
                .get(index)
                .is_some_and(|known| has_only_known_fields(value, known))
        }),
        _ => true,
    }
}

fn has_operation_tag(value: &Value) -> bool {
    match value {
        Value::Object(fields) => {
            fields.contains_key(concat!("operation", "_id"))
                || fields.values().any(has_operation_tag)
        }
        Value::Array(items) => items.iter().any(has_operation_tag),
        _ => false,
    }
}

fn as_value(params: &impl Serialize) -> Result<Value, ErrorCode> {
    serde_json::to_value(params).map_err(|_| ErrorCode::InvalidParams)
}

fn require_id(id: &str) -> Result<(), ErrorCode> {
    if id.trim().is_empty() {
        Err(ErrorCode::InvalidParams)
    } else {
        Ok(())
    }
}

fn validate_decision_seq(id: &str, seq: u64) -> Result<(), ErrorCode> {
    require_id(id)?;
    if seq > MAX_SAFE_SEQ {
        return Err(ErrorCode::InvalidParams);
    }
    Ok(())
}

impl ShellCommand {
    pub fn authorize(&self, role: WindowRole) -> Result<(), ErrorCode> {
        if !role.allows(self.name())
            || matches!((role, self), (WindowRole::Mini, Self::DetailRead(params))
                if params.kind != DetailKind::ReturnView)
        {
            return Err(ErrorCode::CapabilityDenied);
        }
        Ok(())
    }

    /// Returns a JSONL frame for protocol commands and no frame for local commands.
    pub fn wire_json(&self, role: WindowRole, id: &str) -> Result<Option<String>, ErrorCode> {
        self.authorize(role)?;
        let Some(method) = self.name().wire() else {
            return Ok(None);
        };
        require_id(id)?;
        let params = match self {
            Self::FocusUse(p) => {
                require_id(&p.work_uid)?;
                as_value(p)
            }
            Self::InboxRead(p) => as_value(p),
            Self::InboxAck(p) => as_value(p),
            Self::AttentionClaim(p) => as_value(p),
            Self::AttentionResponse(p) => as_value(p),
            Self::DetailRead(p) => as_value(p),
            Self::ApprovalDecide(p) => {
                validate_decision_seq(&p.approval_id, p.decision_seq)?;
                as_value(p)
            }
            Self::NotifyAck(p) => as_value(p),
            Self::WorkCommand(p) => {
                if !WORK_COMMANDS.contains(&p.command) {
                    return Err(ErrorCode::CapabilityDenied);
                }
                require_id(&p.work_uid)?;
                p.validate()?;
                as_value(p)
            }
            Self::SettingsDescribe(p) => as_value(p),
            Self::SettingsApply(p) => as_value(p),
            Self::ApprovalDecideBatch(p) => {
                if p.decision != ApprovalDecision::Deny
                    || p.request.items.is_empty()
                    || p.request.reason.trim().is_empty()
                {
                    return Err(ErrorCode::InvalidParams);
                }
                for item in &p.request.items {
                    validate_decision_seq(&item.approval_id, item.decision_seq)?;
                }
                as_value(&p.request)
            }
            _ => unreachable!("local commands have no wire method"),
        }?;
        if has_operation_tag(&params) {
            return Err(ErrorCode::InvalidParams);
        }
        let frame = json!({
            "v": TRANSPORT_VERSION,
            "schema_version": SCHEMA_VERSION,
            "kind": "command",
            "id": id,
            "method": method,
            "params": params,
        });
        encode_frame(&frame).map(Some)
    }

    pub fn dispatch(
        &self,
        role: WindowRole,
        id: &str,
        backend: &dyn Backend,
    ) -> Result<Value, ProtocolError> {
        if let Some(frame) = self.wire_json(role, id).map_err(ProtocolError::new)? {
            return backend.request(&frame);
        }
        match self {
            Self::HostStatus(_) => backend.host_status(),
            Self::HostRestart(_) => backend.host_restart(),
            Self::LogsTail(args) => backend.logs_tail(args.limit),
            Self::SchemaGet(_) => crate::smoke::schema_snapshot()
                .map_err(|_| ProtocolError::new(ErrorCode::UnsupportedSchema)),
            Self::EvidenceOpen(args) => {
                require_id(&args.evidence_id).map_err(ProtocolError::new)?;
                let (workspace, relative) = backend.resolve_evidence(&args.evidence_id)?;
                let path =
                    jailed_evidence_path(&workspace, &relative).map_err(ProtocolError::new)?;
                backend.open_evidence(&path)?;
                Ok(json!({"opened": true}))
            }
            _ => unreachable!("protocol commands have a wire method"),
        }
    }
}

/// Main-process services. Evidence IDs are resolved against trusted workspace metadata.
pub trait Backend {
    fn set_event_sink(&self, _sink: std::sync::Arc<dyn Fn(Value) + Send + Sync>) {}

    fn shutdown(&self) {}

    fn request(&self, _frame: &str) -> Result<Value, ProtocolError> {
        Err(ProtocolError::new(ErrorCode::NotInitialized))
    }

    fn host_status(&self) -> Result<Value, ProtocolError> {
        Ok(json!({"state": "disconnected"}))
    }

    fn host_restart(&self) -> Result<Value, ProtocolError> {
        Err(ProtocolError::new(ErrorCode::NotInitialized))
    }

    fn logs_tail(&self, _limit: u32) -> Result<Value, ProtocolError> {
        Err(ProtocolError::new(ErrorCode::NotInitialized))
    }

    fn resolve_evidence(&self, _id: &str) -> Result<(PathBuf, PathBuf), ProtocolError> {
        Err(ProtocolError::new(ErrorCode::NotFound))
    }

    fn open_evidence(&self, _path: &Path) -> Result<(), ProtocolError> {
        Err(ProtocolError::new(ErrorCode::NotImplemented))
    }
}

pub struct DisconnectedBackend;
impl Backend for DisconnectedBackend {}
