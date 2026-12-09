use std::time::Duration;

use crate::auth_provider::McpTransportError;
use crate::protocol_types::Implementation;
use crate::transports::TransportDiagnostics;

use super::state::SessionRecoveryState;
use super::{ConnectionState, JsonRpcId, McpClient};

/// 本地诊断快照，包含协商信息、在途方法及传输状态。
#[derive(Debug, Clone)]
pub struct McpClientDiagnostics {
    pub connection_state: ConnectionState,
    pub protocol_version: Option<String>,
    pub server_info: Option<Implementation>,
    pub transport: Option<TransportDiagnostics>,
    pub reconnect_count: u64,
    pub reconnecting: bool,
    pub in_flight: Vec<McpInFlightRequest>,
    pub last_error: Option<McpTransportError>,
}

/// 单个在途请求的标识、方法与已用时间。
#[derive(Debug, Clone)]
pub struct McpInFlightRequest {
    pub id: JsonRpcId,
    pub method: String,
    pub elapsed: Duration,
}

impl McpClient {
    /// 读取诊断快照，不发出网络请求。会话标识和 stderr 可能包含敏感信息。
    pub fn diagnostics(&self) -> McpClientDiagnostics {
        let (mut snapshot, transport) = {
            let state = self.inner.lock();
            let now = tokio::time::Instant::now();
            let mut in_flight = state
                .pending
                .iter()
                .map(|(id, entry)| McpInFlightRequest {
                    id: id.clone(),
                    method: entry.method.clone(),
                    elapsed: now.saturating_duration_since(entry.started_at),
                })
                .collect::<Vec<_>>();
            in_flight.sort_by_key(|request| std::cmp::Reverse(request.elapsed));
            (
                McpClientDiagnostics {
                    connection_state: state.status,
                    protocol_version: state.protocol_version.clone(),
                    server_info: state.server_info.clone(),
                    transport: state.last_transport.clone(),
                    reconnect_count: state.session_generation,
                    reconnecting: state.session_recovery == SessionRecoveryState::Expired
                        && state.status == ConnectionState::Connected,
                    in_flight,
                    last_error: state.last_error.clone(),
                },
                state.transport.clone(),
            )
        };
        if let Some(transport) = transport {
            snapshot.transport = Some(transport.diagnostics());
        }
        snapshot
    }
}
