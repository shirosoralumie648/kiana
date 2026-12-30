//! 子代理运行时的遥测上下文：子会话句柄与 Work 工单编号。
//!
//! 单独放在子模块，避免把运行时主文件撑过架构行数上限；字段由
//! `SubagentRuntime::build` 初始化，生产入口 `run_prepared_subagent` 注入。

use std::sync::{Arc, Mutex};

use kiana_agent_core::SessionTelemetry;

use super::SubagentRuntime;

/// 子代理遥测上下文；默认都为空，直接调用 `run_subagent` 的测试路径不注入。
#[derive(Default)]
pub(super) struct RuntimeTelemetry {
    /// 子代理自己的遥测句柄。
    pub(super) handle: Mutex<Option<Arc<SessionTelemetry>>>,
    /// 当前 Work 请求的工单编号与运行编号，用于给子代理 span 打
    /// `kiana.work.id` / `kiana.work.run_id`；普通会话子代理为 `None`。
    pub(super) work_context: Mutex<Option<(String, String)>>,
}

impl SubagentRuntime {
    /// 注入本次运行使用的遥测句柄。
    pub(crate) fn set_telemetry(&self, telemetry: Arc<SessionTelemetry>) {
        *self
            .telemetry_state
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(telemetry);
    }

    /// 当前遥测句柄；未注入时为 `None`。
    pub(crate) fn telemetry(&self) -> Option<Arc<SessionTelemetry>> {
        self.telemetry_state
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 记录当前 Work 请求的工单编号与运行编号。
    pub(crate) fn set_work_context(&self, work_id: String, run_id: String) {
        *self
            .telemetry_state
            .work_context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((work_id, run_id));
    }

    /// 当前 Work 请求的工单编号与运行编号；普通会话为 `None`。
    pub(crate) fn work_context(&self) -> Option<(String, String)> {
        self.telemetry_state
            .work_context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}
