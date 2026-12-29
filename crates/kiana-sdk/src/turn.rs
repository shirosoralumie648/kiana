//! 单轮查询的强类型工具调用、审批与执行事件聚合摘要视图。

use std::collections::HashMap;

use serde_json::Value;

use crate::{ResultObject, StreamEvent, StreamEventExt, TypedProtocolEvent, WorkEvent};

/// 单轮中一次工具调用的聚合视图（合并 `tool_execution_start` / `update` / `end`）。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallRecord {
    /// 工具调用的唯一 ID。
    pub tool_call_id: String,
    /// 被调用的工具名称。
    pub tool_name: String,
    /// 工具调用的参数。
    pub args: Value,
    /// 父工具调用的 ID；顶层调用为 `None`。
    pub parent_tool_call_id: Option<String>,
    /// 流式返回的部分结果。
    pub partial_results: Vec<Value>,
    /// 工具调用的最终结果；尚未完成时为 `None`。
    pub result: Option<Value>,
    /// 工具调用是否以错误结束。
    pub is_error: bool,
    /// 工具执行耗时（毫秒）。
    pub duration_ms: Option<f64>,
    /// 工具调用是否已经结束。
    pub completed: bool,
}

/// 强类型审批事件载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionEventKind {
    /// 一条待审批的权限请求。
    Requested {
        /// 请求审批的动作或工具名，用来与策略匹配。
        action: String,
        /// 给审批人看的一句话摘要。
        summary: String,
        /// 为什么要发起这次审批的说明。
        reason: String,
        /// 这条审批请求的关联 ID；来源没提供时为 `None`。
        approval_id: Option<String>,
    },
    /// 对权限请求作出的决定。
    Decided {
        /// 做出的决定（如 allow/deny）。
        decision: String,
        /// 决定生效的范围；没指定时为 `None`。
        scope: Option<String>,
        /// 做决定的理由；没给出时为 `None`。
        reason: Option<String>,
        /// 对应审批请求的 ID；没关联时为 `None`。
        approval_id: Option<String>,
    },
    /// 权限请求被拒绝。
    Denied {
        /// 拒绝的原因说明。
        reason: String,
    },
}

/// 单轮中按时间顺序记录的一条工具审批/拒绝事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionEventRecord {
    /// 触发审批事件的工具名称。
    pub tool_name: String,
    /// 审批针对的资源或动作。
    pub target: String,
    /// 事件的具体类型和载荷。
    pub kind: PermissionEventKind,
}

/// 单轮查询聚合完成后的结构化摘要视图。
#[derive(Debug, Clone, PartialEq)]
pub struct TurnSummary {
    /// 最终答复文本（若 `result.result` 为空，则回退到流式拼接的文本增量）。
    pub text: String,
    /// 本轮流式收到的思考增量拼接。
    pub thinking: String,
    /// 本轮收到的 `bash_execution_update` 输出增量拼接。
    pub bash_output: String,
    /// 本轮完整的协议终态结果对象。
    pub result: ResultObject,
    /// 按开始顺序聚合的工具调用记录列表。
    pub tool_calls: Vec<ToolCallRecord>,
    /// 本轮按时间顺序收到的审批请求、决策和拒绝记录。
    pub permission_events: Vec<PermissionEventRecord>,
    /// 本轮收到的 Work 生命周期事件。
    pub work_events: Vec<WorkEvent>,
}

impl TurnSummary {
    /// 本轮执行失败的工具调用数量。
    pub fn failed_tool_calls(&self) -> usize {
        self.tool_calls.iter().filter(|call| call.is_error).count()
    }
}

#[derive(Default)]
pub(crate) struct TurnAccumulator {
    streamed_text: String,
    thinking: String,
    bash_output: String,
    tool_calls: Vec<ToolCallRecord>,
    tool_indices: HashMap<String, usize>,
    permission_events: Vec<PermissionEventRecord>,
    work_events: Vec<WorkEvent>,
}

impl TurnAccumulator {
    pub(crate) fn record(&mut self, event: &TypedProtocolEvent) {
        let TypedProtocolEvent::Stream(stream) = event else {
            return;
        };
        if let Some(delta) = stream.text_delta() {
            self.streamed_text.push_str(delta);
        }
        if let Some(delta) = stream.thinking_delta() {
            self.thinking.push_str(delta);
        }
        match stream {
            StreamEvent::ToolStart { .. }
            | StreamEvent::ToolProgress { .. }
            | StreamEvent::ToolEnd { .. } => self.record_tool_event(stream),
            StreamEvent::PermissionRequested { .. }
            | StreamEvent::PermissionDecided { .. }
            | StreamEvent::PermissionDenied { .. } => self.record_permission_event(stream),
            StreamEvent::BashExecutionUpdate { delta, .. } => {
                self.bash_output.push_str(delta);
            }
            StreamEvent::WorkEvent { event, .. } => {
                self.work_events.push(event.clone());
            }
            _ => {}
        }
    }

    fn record_tool_event(&mut self, stream: &StreamEvent) {
        match stream {
            StreamEvent::ToolStart {
                tool_call_id,
                tool_name,
                args,
                parent_tool_call_id,
                ..
            } => {
                let index = self.ensure_tool_call(
                    tool_call_id,
                    tool_name,
                    args.clone(),
                    parent_tool_call_id.clone(),
                );
                let record = &mut self.tool_calls[index];
                record.args = args.clone();
                if record.parent_tool_call_id.is_none() {
                    record.parent_tool_call_id = parent_tool_call_id.clone();
                }
            }
            StreamEvent::ToolProgress {
                tool_call_id,
                tool_name,
                args,
                partial_result,
                parent_tool_call_id,
                ..
            } => {
                let index = self.ensure_tool_call(
                    tool_call_id,
                    tool_name,
                    args.clone(),
                    parent_tool_call_id.clone(),
                );
                self.tool_calls[index]
                    .partial_results
                    .push(partial_result.clone());
            }
            StreamEvent::ToolEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
                duration_ms,
                parent_tool_call_id,
                ..
            } => {
                let index = self.ensure_tool_call(
                    tool_call_id,
                    tool_name,
                    Value::Null,
                    parent_tool_call_id.clone(),
                );
                let record = &mut self.tool_calls[index];
                record.result = Some(result.clone());
                record.is_error = *is_error;
                record.duration_ms = *duration_ms;
                record.completed = true;
            }
            _ => {}
        }
    }

    fn record_permission_event(&mut self, stream: &StreamEvent) {
        match stream {
            StreamEvent::PermissionRequested {
                tool_name,
                action,
                summary,
                target,
                reason,
                approval_id,
                ..
            } => {
                self.permission_events.push(PermissionEventRecord {
                    tool_name: tool_name.clone(),
                    target: target.clone(),
                    kind: PermissionEventKind::Requested {
                        action: action.clone(),
                        summary: summary.clone(),
                        reason: reason.clone(),
                        approval_id: approval_id.clone(),
                    },
                });
            }
            StreamEvent::PermissionDecided {
                tool_name,
                decision,
                scope,
                reason,
                target,
                approval_id,
                ..
            } => {
                self.permission_events.push(PermissionEventRecord {
                    tool_name: tool_name.clone(),
                    target: target.clone(),
                    kind: PermissionEventKind::Decided {
                        decision: decision.clone(),
                        scope: scope.clone(),
                        reason: reason.clone(),
                        approval_id: approval_id.clone(),
                    },
                });
            }
            StreamEvent::PermissionDenied {
                tool_name,
                reason,
                target,
                ..
            } => {
                self.permission_events.push(PermissionEventRecord {
                    tool_name: tool_name.clone(),
                    target: target.clone(),
                    kind: PermissionEventKind::Denied {
                        reason: reason.clone(),
                    },
                });
            }
            _ => {}
        }
    }

    pub(crate) fn finish(self, result: ResultObject) -> TurnSummary {
        let text = if result.result.is_empty() {
            self.streamed_text
        } else {
            result.result.clone()
        };
        TurnSummary {
            text,
            thinking: self.thinking,
            bash_output: self.bash_output,
            result,
            tool_calls: self.tool_calls,
            permission_events: self.permission_events,
            work_events: self.work_events,
        }
    }

    fn ensure_tool_call(
        &mut self,
        tool_call_id: &str,
        tool_name: &str,
        args: Value,
        parent_tool_call_id: Option<String>,
    ) -> usize {
        if let Some(&index) = self.tool_indices.get(tool_call_id) {
            return index;
        }
        let index = self.tool_calls.len();
        self.tool_indices.insert(tool_call_id.to_owned(), index);
        self.tool_calls.push(ToolCallRecord {
            tool_call_id: tool_call_id.to_owned(),
            tool_name: tool_name.to_owned(),
            args,
            parent_tool_call_id,
            partial_results: Vec::new(),
            result: None,
            is_error: false,
            duration_ms: None,
            completed: false,
        });
        index
    }
}
