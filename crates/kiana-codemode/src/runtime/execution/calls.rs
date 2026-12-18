//! 宿主登记 VM 发出的调用，执行注册的工具和全局函数，或把调用交给确定性运行的调用方。
//! 负责交付调用结果并更新在途状态与工具调用记录。

use std::sync::Arc;
use std::time::Instant;

use kiana_json::js_num::is_js_integer;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::runtime::protocol::{CallTarget, HostResult, HostToWorkerMessage};
use crate::types::{CodemodeCall, CodemodeCallStatus, CodemodeOutcome};

use super::bridge::{HostFailure, parse_bridge_value};
use super::{Control, Execution, call_host};

impl Execution {
    /// 工具或事件回调可以在当前任务里取消脚本，早于 abort 监听任务获得调度。
    /// 立即停止派工和回复，避免 VM 收到普通结果后继续执行。监听任务仍按原有
    /// 的宿主事件顺序结算，统一取消在途调用并关闭 VM。
    pub(super) fn calls_stopped(&self) -> bool {
        self.is_finished()
            || self
                .abort_signal
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
    }

    /// `CodemodeRun.deliver()`。
    ///
    /// 取消请求发出后，忽略迟到的回复。仍在执行时先校验时钟、结果序号和
    /// 等待中的调用，再序列化结果。只有这些步骤都成功后才占用序号。
    pub(super) fn deliver(
        &self,
        seq: f64,
        now: f64,
        id: u64,
        outcome: CodemodeOutcome,
    ) -> Result<(), String> {
        if self.calls_stopped() {
            return Ok(());
        }
        // TS 在模板字面量里插值 `${seq}`：那是 `Number::toString`（`String(NaN)` = `"NaN"`、
        // `String(Infinity)` = `"Infinity"`），**不是** JSON 的 `JSON.stringify` 规则（后者把
        // 非有限值写成 `null`）。`to_radix_string(v, 10)` 就是 `Number::toString`。
        let seq_text = kiana_json::js_num::to_radix_string(seq, 10);
        if !now.is_finite() {
            return Err(format!(
                "The clock value of result {seq_text} is not a finite number"
            ));
        }
        if !is_js_integer(seq) || seq < 1.0 {
            return Err(format!(
                "Result number {seq_text} is not a positive integer used once"
            ));
        }
        // `HostResult.seq` 是 u64；JS 里超出 u64 的整数在本协议内无法表达（见模块文档）。
        let seq_number = if seq >= u64::MAX as f64 {
            u64::MAX
        } else {
            seq as u64
        };
        // 通过全部校验后才动共享状态：失败的 `deliver` 不消耗 seq（tests/execution.rs 的
        // `deliver_validates_the_result_number_and_the_waiting_call` 锁定）。
        let mut shared = self.shared.lock().expect("shared mutex");
        if shared.delivered.contains(&seq_number) {
            return Err(format!(
                "Result number {seq_text} is not a positive integer used once"
            ));
        }
        if !shared.pending.contains_key(&id) {
            return Err(format!("Call {id} is not waiting for a result"));
        }
        // `properties` 必须是对象：Rust 的 `CodemodeOutcomeErr.properties` 只能是对象（类型即保证），
        // 因此这里直接序列化。
        let properties = match &outcome {
            CodemodeOutcome::Ok(ok) => {
                // 成功结果没有 `properties`：TS 只把 properties 用在失败支。`Ok(ok)` 的绑定
                // 在这里未使用，`let _ = ok;` 只为消费它以避免 `unused_variables` 警告
                // （等价写法是 `CodemodeOutcome::Ok(_)`）。
                let _ = ok;
                None
            }
            CodemodeOutcome::Err(error) => error.properties.as_ref().map(|properties| {
                let object: serde_json::Map<String, Value> = properties
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                kiana_json::js_object::stringify(&Value::Object(object))
            }),
        };
        let payload = match &outcome {
            CodemodeOutcome::Ok(ok) => ok.value.as_ref().map(kiana_json::js_object::stringify),
            CodemodeOutcome::Err(error) => Some(error.message.clone()),
        };
        let ok = matches!(outcome, CodemodeOutcome::Ok(_));
        shared.delivered.insert(seq_number);
        let pending = shared
            .pending
            .remove(&id)
            .expect("pending call checked above");
        drop(shared);

        if let Some(index) = pending.record {
            let duration = Instant::now().saturating_duration_since(pending.started_at);
            let mut calls = self.calls.lock().expect("calls mutex");
            if let Some(record) = calls.get_mut(index) {
                record.status = if ok {
                    CodemodeCallStatus::Ok
                } else {
                    CodemodeCallStatus::Error
                };
                // TS: `performance.now() - pending.startedAt`（不取整）。
                record.duration_ms = duration.as_secs_f64() * 1000.0;
            }
        }
        self.post(HostToWorkerMessage::Result(HostResult {
            id,
            ok,
            payload,
            seq: Some(seq_number),
            now: Some(now),
            properties,
        }));
        Ok(())
    }

    /// 宿主控制的 run：记录调用并交给调用方，调用方用 `deliver()` 回答。
    pub(super) fn forward_call(
        self: &Arc<Self>,
        id: u64,
        target: CallTarget,
        name: String,
        args: Option<Value>,
        control: &Control,
    ) -> Result<(), HostFailure> {
        // TS: `message.args === undefined ? undefined : parseBridgeJson(message.args, "call arguments")`。
        // 非字符串的 `args` 走 `JSON.parse` 的 `ToString`（`JSON.parse(5)` → `5`）。
        let args = match args {
            Some(args) => Some(parse_bridge_value(Some(&args), "call arguments")?),
            None => None,
        };
        let started_at = Instant::now();
        {
            let mut shared = self.shared.lock().expect("shared mutex");
            if self.calls_stopped() {
                return Ok(());
            }
            shared.admit_call(id)?;
            let record = match target {
                CallTarget::Tool => {
                    let mut calls = self.calls.lock().expect("calls mutex");
                    calls.push(CodemodeCall {
                        name: name.clone(),
                        status: CodemodeCallStatus::Cancelled,
                        duration_ms: 0.0,
                    });
                    Some(calls.len() - 1)
                }
                CallTarget::Global => None,
            };
            shared.track_call(
                id,
                target,
                &name,
                record,
                started_at,
                CancellationToken::new(),
            );
        }
        // 先登记 pending 再回调：调用方可以同步 `deliver()`。
        let Some(on_call) = control.on_call.clone() else {
            return Err(HostFailure::Host(
                "Set CodemodeRunOptions::on_call to handle calls in a deterministic run."
                    .to_owned(),
            ));
        };
        call_host(|| {
            on_call(crate::types::CodemodeHostCall {
                id,
                target,
                name,
                args,
            })
        })
        .map_err(HostFailure::Host)
    }
}
