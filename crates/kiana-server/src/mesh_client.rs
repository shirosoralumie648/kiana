//! Outbound Worker Mesh transport and device-local admission for WP21 or legacy RPC.

pub mod channel;
mod live_loop;
mod policy;
mod transport;
mod wire;
mod work;

use std::{collections::HashMap, fmt, io, path::PathBuf, time::Duration};

use async_trait::async_trait;
use serde_json::{Map, Value};
use thiserror::Error;
use uuid::Uuid;

use crate::rpc_types::RpcCommand;
use policy::AdmittedTask;

pub use live_loop::run_mesh_live_session;
#[doc(hidden)]
pub use live_loop::run_mesh_live_stream;
pub use transport::{MeshReconnectPolicy, MeshRelayEndpoint, MeshRelaySocket};
pub use wire::{
    MeshCapability, MeshE2eeAlgorithm, MeshE2eeEnvelope, MeshOperation, MeshSessionSummary,
    MeshTaskDispatch, MeshTaskStatus, MeshWireFrame, decode_mesh_frame, encode_mesh_frame,
};

const STEP_UP_TTL_MS: u64 = 120_000;
/// Upper bound on retained pending relay requests, including unacknowledged receipts.
pub const MAX_PENDING_TASKS: usize = 100;

/// Invalid relay traffic, configuration, or connection state during a mesh session.
#[derive(Debug, Error)]
pub enum MeshClientError {
    #[error("invalid WebSocket relay URL")]
    InvalidEndpoint,
    #[error("cleartext WebSocket requires an explicitly enabled loopback endpoint")]
    InsecureEndpoint,
    #[error("invalid device credential")]
    InvalidCredential,
    #[error("relay WebSocket connection failed")]
    Transport,
    #[error("mesh frame exceeds the relay size limit")]
    FrameTooLarge,
    #[error("integer {0} exceeds the exact JavaScript wire range")]
    UnsafeWireInteger(u64),
    #[error("invalid mesh JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid mesh connection state or unexpected inbound frame")]
    InvalidState,
    #[error("the target device or its authenticated session is unavailable")]
    SessionUnavailable,
    #[error("invalid mesh task or payload")]
    InvalidTask,
    #[error("the requested permissions exceed the local ceiling")]
    PermissionDenied,
    #[error("invalid workspace path")]
    InvalidPath,
    #[error("workspace path is outside the local ceiling")]
    PathOutsideCeiling,
    #[error("local policy requires authenticated E2EE")]
    E2eeRequired,
    #[error("the encrypted task requires authentication by the local host")]
    E2eeAuthenticationRequired,
    #[error("the local step-up approval is unknown, unavailable, expired or already consumed")]
    StepUpUnavailable,
    #[error("ephemeral guests cannot persist device credentials")]
    EphemeralCredentialPersistence,
    #[error("device credential storage failed: {0}")]
    CredentialStorage(#[from] io::Error),
}

/// The outcome and response payload produced by local task execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshTaskExecutionOutput {
    pub status: MeshTaskStatus,
    pub output: Value,
    pub error_message: Option<String>,
}

/// Executes a locally admitted task. The host enforces the request's scope on actual I/O.
/// Dropping the future must cancel the host operation, including any delegated work.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait MeshTaskExecutor: Send + Sync {
    /// Runs an admitted control request and returns the terminal result to relay.
    async fn execute(&self, request: MeshControlRequest) -> MeshTaskExecutionOutput;
}

/// Requests a decision from a trusted local approval channel. Dropping the future
/// abandons the request. The default denies approval.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait MeshStepUpApprover: Send + Sync {
    /// Returns the trusted local approval decision for a guest write.
    async fn approve(&self, _challenge: MeshStepUpChallenge) -> bool {
        false
    }
}

/// Credentials, local policy, and reconnect limits for a live mesh relay connection.
pub struct MeshLiveSessionConfig {
    pub endpoint: MeshRelayEndpoint,
    pub device_id: String,
    pub bearer_token: String,
    pub ceiling: MeshLocalCeiling,
    pub ephemeral_guest: bool,
    pub reconnect: MeshReconnectPolicy,
    /// Maximum total retries after the initial connection attempt.
    pub max_reconnect_attempts: Option<u32>,
}

impl fmt::Debug for MeshLiveSessionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MeshLiveSessionConfig")
            .field("endpoint", &self.endpoint)
            .field("device_id", &self.device_id)
            .field("bearer_token", &"<redacted>")
            .field("ceiling", &self.ceiling)
            .field("ephemeral_guest", &self.ephemeral_guest)
            .field("reconnect", &self.reconnect)
            .field("max_reconnect_attempts", &self.max_reconnect_attempts)
            .finish()
    }
}

/// Local paths and capabilities that may be authorized for mesh tasks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshLocalCeiling {
    pub allow_read: bool,
    pub allow_write: bool,
    pub allow_execute: bool,
    pub allow_network: bool,
    pub allowed_workspace_roots: Vec<PathBuf>,
    pub require_step_up_for_writes: bool,
    pub require_e2ee: bool,
}

impl Default for MeshLocalCeiling {
    fn default() -> Self {
        Self {
            allow_read: true,
            allow_write: false,
            allow_execute: false,
            allow_network: false,
            allowed_workspace_roots: Vec::new(),
            require_step_up_for_writes: true,
            require_e2ee: false,
        }
    }
}

/// Local policy outcome for an incoming relay task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshAdmission {
    Allowed,
    StepUpRequired,
}

/// The capability and resource access requested by a relayed task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshTaskAccess {
    pub write: bool,
    pub execute: bool,
    pub network: bool,
}

/// Admitted task data delivered to the local executor.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshControlRequest {
    pub command: RpcCommand,
    pub workspace_path: PathBuf,
    pub access: MeshTaskAccess,
    pub expires_at_ms: u64,
    pub ephemeral: bool,
}

/// Original guest write request presented to the local approval channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshStepUpChallenge {
    pub task_id: String,
    pub nonce: String,
    pub expires_at_ms: u64,
    pub workspace_path: PathBuf,
    pub access: MeshTaskAccess,
    pub prompt: String,
}

/// Action the relay loop should take after handling a wire frame.
#[derive(Debug, Clone, PartialEq)]
pub enum MeshBridgeAction {
    None,
    StepUp(MeshStepUpChallenge),
    Dispatch(MeshControlRequest),
    EncryptedTask(MeshTaskDispatch),
    Cancel(String),
}

/// Handshake and connection phases of the relay client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshRelayState {
    Disconnected,
    Connecting,
    Authenticated,
    Draining,
}

struct PendingStepUp {
    challenge: MeshStepUpChallenge,
    task: MeshTaskDispatch,
    payload: Map<String, Value>,
}

/// Device-side state. Feed frames from the authenticated outbound socket and
/// deliver admitted commands only through the local, permission-bound host.
pub struct MeshRelayBridge {
    state: MeshRelayState,
    device_id: String,
    ceiling: MeshLocalCeiling,
    ephemeral_guest: bool,
    expires_at_ms: u64,
    heartbeat_interval_ms: u64,
    last_heartbeat_ms: u64,
    pending: HashMap<String, PendingStepUp>,
    encrypted: HashMap<String, MeshTaskDispatch>,
}

impl MeshRelayBridge {
    /// Creates a disconnected bridge for a device with the supplied task and policy settings.
    pub fn new(
        device_id: impl Into<String>,
        ceiling: MeshLocalCeiling,
        ephemeral_guest: bool,
    ) -> Self {
        Self {
            state: MeshRelayState::Disconnected,
            device_id: device_id.into(),
            ceiling,
            ephemeral_guest,
            expires_at_ms: 0,
            heartbeat_interval_ms: 0,
            last_heartbeat_ms: 0,
            pending: HashMap::new(),
            encrypted: HashMap::new(),
        }
    }

    /// Returns the current relay connection phase.
    pub fn state(&self) -> MeshRelayState {
        self.state
    }

    /// Transitions a disconnected bridge to the connecting phase.
    pub fn begin_connecting(&mut self) -> Result<(), MeshClientError> {
        if self.state != MeshRelayState::Disconnected {
            return Err(MeshClientError::InvalidState);
        }
        self.state = MeshRelayState::Connecting;
        Ok(())
    }

    /// Stops admission of new tasks while pending work drains.
    pub fn begin_draining(&mut self) -> Result<(), MeshClientError> {
        if self.state != MeshRelayState::Authenticated {
            return Err(MeshClientError::InvalidState);
        }
        self.state = MeshRelayState::Draining;
        self.pending.clear();
        self.encrypted.clear();
        Ok(())
    }

    /// Clears negotiated connection state and marks the relay disconnected.
    pub fn disconnect(&mut self) {
        self.state = MeshRelayState::Disconnected;
        self.pending.clear();
        self.encrypted.clear();
    }

    /// Returns the heartbeat interval negotiated with the relay, if available.
    pub fn heartbeat_interval(&self) -> Option<Duration> {
        self.is_connected()
            .then(|| Duration::from_millis(self.heartbeat_interval_ms))
    }

    /// Checks elapsed time since the last relay signal against the reconnect policy.
    pub fn heartbeat_timed_out(&self, policy: &MeshReconnectPolicy, now_ms: u64) -> bool {
        self.is_connected()
            && (now_ms >= self.expires_at_ms
                || policy.heartbeat_timed_out(Duration::from_millis(
                    now_ms.saturating_sub(self.last_heartbeat_ms),
                )))
    }

    /// Processes one relay frame and returns the resulting task, reply, or connection action.
    pub fn handle_inbound(
        &mut self,
        frame: MeshWireFrame,
        now_ms: u64,
    ) -> Result<MeshBridgeAction, MeshClientError> {
        use MeshWireFrame::*;
        if let DeviceHello {
            device_id,
            heartbeat_interval_ms,
            expires_at,
        } = frame
        {
            if self.state != MeshRelayState::Connecting {
                return Err(MeshClientError::InvalidState);
            }
            if device_id != self.device_id
                || device_id.is_empty()
                || heartbeat_interval_ms == 0
                || expires_at <= now_ms
            {
                return Err(MeshClientError::SessionUnavailable);
            }
            self.state = MeshRelayState::Authenticated;
            self.expires_at_ms = expires_at;
            self.heartbeat_interval_ms = heartbeat_interval_ms;
            self.last_heartbeat_ms = now_ms;
            return Ok(MeshBridgeAction::None);
        }
        if !self.is_connected() || now_ms >= self.expires_at_ms {
            return Err(MeshClientError::SessionUnavailable);
        }
        match frame {
            HeartbeatAck { .. } => {
                self.last_heartbeat_ms = now_ms;
                Ok(MeshBridgeAction::None)
            }
            TaskDispatch(task) => {
                self.check_task(&task, now_ms)?;
                if task.payload.is_none() && task.envelope.is_some() {
                    return self.defer_encrypted(task, now_ms);
                }
                let payload = self.ceiling.plaintext(&task)?.clone();
                self.admit_task(task, payload, now_ms)
            }
            TaskCancel { task_id } => {
                self.pending.remove(&task_id);
                self.encrypted.remove(&task_id);
                Ok(MeshBridgeAction::Cancel(task_id))
            }
            _ => Err(MeshClientError::InvalidState),
        }
    }

    /// The trusted host opener authenticates the sender, immutable routing metadata and AEAD
    /// tag, and enforces replay protection for the peer and key before releasing the payload.
    pub fn accept_encrypted_task(
        &mut self,
        task: MeshTaskDispatch,
        now_ms: u64,
        open: impl FnOnce(
            &MeshTaskDispatch,
            &MeshE2eeEnvelope,
        ) -> Result<Map<String, Value>, MeshClientError>,
    ) -> Result<MeshBridgeAction, MeshClientError> {
        self.check_task(&task, now_ms)?;
        let (None, Some(envelope)) = (&task.payload, &task.envelope) else {
            return Err(MeshClientError::InvalidTask);
        };
        if self.encrypted.get(&task.task_id) != Some(&task) {
            return Err(MeshClientError::E2eeAuthenticationRequired);
        }
        self.encrypted.remove(&task.task_id);
        let payload = open(&task, envelope)?;
        self.admit_task(task, payload, now_ms)
    }

    /// Consume a decision from the trusted local approval UI. A relay-provided frame on
    /// its own cannot call this path. The original operation must still pass local policy.
    pub fn decide_step_up(
        &mut self,
        task_id: &str,
        nonce: &str,
        approved: bool,
        now_ms: u64,
    ) -> Result<MeshBridgeAction, MeshClientError> {
        self.pending
            .retain(|_, item| now_ms < item.challenge.expires_at_ms);
        let pending = self
            .pending
            .get(task_id)
            .ok_or(MeshClientError::StepUpUnavailable)?;
        if pending.challenge.nonce != nonce {
            return Err(MeshClientError::StepUpUnavailable);
        }
        let pending = self
            .pending
            .remove(task_id)
            .ok_or(MeshClientError::StepUpUnavailable)?;
        self.check_task(&pending.task, now_ms)?;
        if !approved {
            return Ok(MeshBridgeAction::None);
        }
        let admitted = self.ceiling.admit(&pending.task, &pending.payload)?;
        if admitted.path != pending.challenge.workspace_path {
            return Err(MeshClientError::PathOutsideCeiling);
        }
        Ok(self.dispatch(pending.task, admitted))
    }

    /// Passes a credential to the persistence callback when the mesh session permits it.
    pub fn persist_device_credential<T>(
        &self,
        store: impl FnOnce() -> io::Result<T>,
    ) -> Result<T, MeshClientError> {
        if self.ephemeral_guest {
            return Err(MeshClientError::EphemeralCredentialPersistence);
        }
        Ok(store()?)
    }

    fn is_connected(&self) -> bool {
        matches!(
            self.state,
            MeshRelayState::Authenticated | MeshRelayState::Draining
        )
    }

    fn check_task(&self, task: &MeshTaskDispatch, now_ms: u64) -> Result<(), MeshClientError> {
        if self.state != MeshRelayState::Authenticated
            || now_ms >= self.expires_at_ms
            || task.device_id != self.device_id
            || now_ms >= task.expires_at
        {
            return Err(MeshClientError::SessionUnavailable);
        }
        if task.task_id.trim().is_empty() {
            return Err(MeshClientError::InvalidTask);
        }
        task.validate_wire_integers()?;
        Ok(())
    }

    fn defer_encrypted(
        &mut self,
        task: MeshTaskDispatch,
        now_ms: u64,
    ) -> Result<MeshBridgeAction, MeshClientError> {
        self.encrypted.retain(|_, item| now_ms < item.expires_at);
        if self.encrypted.len() >= MAX_PENDING_TASKS
            || self.encrypted.contains_key(&task.task_id)
            || self.pending.contains_key(&task.task_id)
        {
            return Err(MeshClientError::InvalidTask);
        }
        self.encrypted.insert(task.task_id.clone(), task.clone());
        Ok(MeshBridgeAction::EncryptedTask(task))
    }

    fn admit_task(
        &mut self,
        mut task: MeshTaskDispatch,
        payload: Map<String, Value>,
        now_ms: u64,
    ) -> Result<MeshBridgeAction, MeshClientError> {
        task.ephemeral |= self.ephemeral_guest;
        let admitted = self.ceiling.admit(&task, &payload)?;
        self.pending
            .retain(|_, item| now_ms < item.challenge.expires_at_ms);
        if self.pending.contains_key(&task.task_id) || self.encrypted.contains_key(&task.task_id) {
            return Err(MeshClientError::StepUpUnavailable);
        }
        if admitted.admission == MeshAdmission::Allowed {
            return Ok(self.dispatch(task, admitted));
        }
        if self.pending.len() >= MAX_PENDING_TASKS {
            return Err(MeshClientError::StepUpUnavailable);
        }
        let challenge = MeshStepUpChallenge {
            task_id: task.task_id.clone(),
            nonce: Uuid::new_v4().to_string(),
            expires_at_ms: now_ms
                .saturating_add(STEP_UP_TTL_MS)
                .min(task.expires_at)
                .min(self.expires_at_ms),
            workspace_path: admitted.path,
            access: admitted.access,
            prompt: admitted.text,
        };
        self.pending.insert(
            task.task_id.clone(),
            PendingStepUp {
                challenge: challenge.clone(),
                task,
                payload,
            },
        );
        Ok(MeshBridgeAction::StepUp(challenge))
    }

    fn dispatch(&self, task: MeshTaskDispatch, admitted: AdmittedTask) -> MeshBridgeAction {
        MeshBridgeAction::Dispatch(MeshControlRequest {
            command: RpcCommand::Prompt {
                message: admitted.text,
                images: None,
                streaming_behavior: None,
                id: Some(task.task_id),
            },
            workspace_path: admitted.path,
            access: admitted.access,
            expires_at_ms: task.expires_at.min(self.expires_at_ms),
            ephemeral: task.ephemeral,
        })
    }
}
