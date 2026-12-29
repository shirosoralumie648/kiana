//! Fleet-backed read-only batch worker.

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::agent_session::AgentSession;
use crate::fleet::{AgentStatus, CancelPolicy, Fleet, SpawnRequest};
use crate::work_engine::WorkEngine;

use super::store::{BatchCitation, BatchNoDispatchSource, BatchReceipt};
use super::worker::{BatchItem, BatchWorkOutput, BatchWorker, BatchWorkerError};

/// Runs batch items through Fleet with a read-only scope and empty write scope.
pub struct FleetBatchWorker {
    fleet: Fleet,
    engine: WorkEngine,
    role: String,
}

impl FleetBatchWorker {
    /// Binds a batch worker to the session's Fleet and read-only role.
    pub fn for_session(session: &AgentSession, role: &str) -> Result<Self, String> {
        let engine = session.work_engine();
        let fleet = engine.fleet().map_err(|error| error.to_string())?;
        Ok(Self {
            fleet,
            engine,
            role: role.to_string(),
        })
    }

    fn request(
        &self,
        item: &BatchItem,
        evidence: std::sync::Arc<crate::fleet::batch_read::ReadEvidence>,
    ) -> Result<SpawnRequest, String> {
        let task = format!(
            "只读资料批量任务。\n编号：{}\n来源：{}\n来源路径：{}\n输入版本：{}\n\n任务要求：{}\n\n只读约束：不要写入或修改任何文件，不要执行外部写入。请返回 JSON：{{\"result\": ..., \"citations\": [{{\"source\": \"...\", \"location\": \"...\", \"quote\": \"...\"}}]}}。",
            item.id,
            item.source,
            item.source_path.display(),
            item.input_version,
            item.task
        );
        let mut request = SpawnRequest::new(self.role.as_str(), task);
        request.batch_read_required = true;
        request.batch_evidence = Some(evidence);
        request.overrides.write_scope = Some(Vec::new());
        request.overrides.additional_constraints.push(
            "Read-only batch item: do not write files or perform external side effects.".into(),
        );
        self.engine
            .prepare_agent_workflow_node(&mut request)
            .map_err(|error| error.to_string())?;
        Ok(request)
    }

    fn unsettled(
        id: uuid::Uuid,
        snapshot: Option<&crate::fleet::AgentSnapshot>,
        reason: &str,
    ) -> BatchWorkerError {
        let partial = snapshot
            .map(|snapshot| {
                format!(
                    "unsettled partial cost_usd={}, tokens={}",
                    snapshot.cost_usd, snapshot.tokens
                )
            })
            .unwrap_or_else(|| "partial accounting unavailable".into());
        let partial_accounting = snapshot
            .filter(|snapshot| snapshot.cost_usd.is_finite() && snapshot.cost_usd >= 0.0)
            .map(|snapshot| super::store::BatchPartialAccounting {
                attempt: 0,
                agent_id: id.to_string(),
                cost_usd: snapshot.cost_usd,
                tokens: snapshot.tokens,
                observation: partial.clone(),
            });
        BatchWorkerError {
            message: format!("{reason}; agent {id}; {partial}; manual reconciliation required"),
            receipt: None,
            external_write: false,
            delivery_uncertain: true,
            citations: Vec::new(),
            partial_accounting,
            no_dispatch: None,
        }
    }

    fn receipt(id: uuid::Uuid, snapshot: &crate::fleet::AgentSnapshot) -> BatchReceipt {
        BatchReceipt {
            id: id.to_string(),
            cost_usd: snapshot.cost_usd.max(0.0),
            tokens: snapshot.tokens,
            external_write: false,
        }
    }
}

#[async_trait::async_trait(?Send)]
impl BatchWorker for FleetBatchWorker {
    async fn run(
        &self,
        item: &BatchItem,
        cancel: &CancellationToken,
    ) -> Result<BatchWorkOutput, BatchWorkerError> {
        if let Some(error) = preflight(cancel, cfg!(any(unix, windows))) {
            return Err(error);
        }
        let evidence = std::sync::Arc::new(crate::fleet::batch_read::ReadEvidence::new(
            item.source_path.clone(),
        ));
        let request = self.request(item, evidence.clone()).map_err(|error| {
            BatchWorkerError::before_dispatch(error, BatchNoDispatchSource::RequestPreparation)
        })?;
        let id = self.fleet.spawn(request).await.map_err(|error| {
            BatchWorkerError::before_dispatch(
                error.to_string(),
                BatchNoDispatchSource::FleetAdmission,
            )
        })?;
        let snapshot = tokio::select! {
            biased;
            snapshot = self.fleet.wait(id) => {
                match snapshot {
                    Ok(snapshot) if snapshot.status.is_terminal() => snapshot,
                    Ok(snapshot) => return Err(Self::unsettled(id, Some(&snapshot), "worker is not terminal")),
                    Err(error) => return Err(Self::unsettled(id, self.fleet.inspect(id).ok().as_ref(), &error.to_string())),
                }
            }
            () = cancel.cancelled() => {
                // Cancellation may return before the worker stops, or never settle.
                // Only a terminal snapshot can provide a reliable accounting receipt.
                let settled = tokio::time::timeout(std::time::Duration::from_secs(30), async {
                    let cancellation = self.fleet.cancel(id, CancelPolicy::Retain).await;
                    let snapshot = self.fleet.wait(id).await;
                    (cancellation, snapshot)
                }).await;
                match settled {
                    Ok((cancellation, Ok(snapshot))) if snapshot.status.is_terminal() => {
                        return Err(BatchWorkerError {
                            message: cancellation.map_or_else(|error| format!("execution cancellation failed: {error}"), |()| "execution cancelled".into()),
                            receipt: Some(Self::receipt(id, &snapshot)),
                            external_write: false,
                            delivery_uncertain: true,
                            citations: Vec::new(),
                            partial_accounting: None,
            no_dispatch: None,
                        });
                    }
                    _ => return Err(Self::unsettled(id, self.fleet.inspect(id).ok().as_ref(), "cancellation or accounting did not settle")),
                }
            }
        };
        let receipt = Self::receipt(id, &snapshot);
        let read = self.fleet.read(id).map_err(|error| BatchWorkerError {
            message: error.to_string(),
            receipt: Some(receipt.clone()),
            external_write: false,
            delivery_uncertain: true,
            citations: Vec::new(),
            partial_accounting: None,
            no_dispatch: None,
        })?;
        if snapshot.status != AgentStatus::Completed {
            let message = read.receipt.map_or_else(
                || format!("fleet agent {id} ended with {:?}", snapshot.status),
                |receipt| receipt.conclusion,
            );
            return Err(BatchWorkerError {
                message,
                receipt: Some(receipt),
                external_write: false,
                delivery_uncertain: evidence.version().is_none(),
                citations: Vec::new(),
                partial_accounting: None,
                no_dispatch: None,
            });
        }
        let output = read.output.ok_or_else(|| BatchWorkerError {
            message: "fleet agent completed without output".into(),
            receipt: Some(receipt.clone()),
            external_write: false,
            delivery_uncertain: true,
            citations: Vec::new(),
            partial_accounting: None,
            no_dispatch: None,
        })?;
        let (result, citations) = split_output(output).map_err(|citations| BatchWorkerError {
            message: "fleet agent returned citations without a result".into(),
            receipt: Some(receipt.clone()),
            external_write: false,
            delivery_uncertain: true,
            citations,
            partial_accounting: None,
            no_dispatch: None,
        })?;
        Ok(BatchWorkOutput {
            result,
            citations,
            receipt,
            observed_source_version: evidence.version(),
        })
    }
}

pub(super) fn preflight(cancel: &CancellationToken, supported: bool) -> Option<BatchWorkerError> {
    if cancel.is_cancelled() {
        Some(BatchWorkerError::before_dispatch(
            "execution cancelled before dispatch",
            BatchNoDispatchSource::InitialCancellation,
        ))
    } else if !supported {
        Some(BatchWorkerError::before_dispatch(
            "restricted batch source reading is unavailable on this platform",
            BatchNoDispatchSource::UnsupportedPlatform,
        ))
    } else {
        None
    }
}

fn split_output(output: Value) -> Result<(Value, Vec<BatchCitation>), Vec<BatchCitation>> {
    if !output.is_object() {
        return Ok((output, Vec::new()));
    }
    let object = output.as_object().expect("checked object");
    let citations = object
        .get("citations")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let source = item.get("source")?.as_str()?.to_string();
                    let location = item.get("location")?.as_str()?.to_string();
                    let quote = item
                        .get("quote")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    Some(BatchCitation {
                        source,
                        location,
                        quote,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if (object.contains_key("citations") || object.contains_key("error"))
        && !object.contains_key("result")
    {
        return Err(citations);
    }
    let result = object.get("result").cloned().unwrap_or(output);
    Ok((result, citations))
}

#[cfg(test)]
mod tests {
    use super::{preflight, split_output};
    use crate::workflow::batch::store::BatchNoDispatchSource;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    #[test]
    fn preflight_proves_only_prelaunch_cancellation_or_unsupported_platform() {
        let cancel = CancellationToken::new();
        assert!(preflight(&cancel, true).is_none());
        assert_eq!(
            preflight(&cancel, false).unwrap().no_dispatch,
            Some(BatchNoDispatchSource::UnsupportedPlatform)
        );
        cancel.cancel();
        assert_eq!(
            preflight(&cancel, true).unwrap().no_dispatch,
            Some(BatchNoDispatchSource::InitialCancellation)
        );
    }

    #[test]
    fn structured_output_requires_result_and_preserves_null() {
        let citations = json!([{"source": "a.txt", "location": "line 1"}]);
        let missing = split_output(json!({"citations": citations})).unwrap_err();
        assert_eq!(missing[0].source, "a.txt");
        assert!(split_output(json!({"error": "failed"})).is_err());
        let (result, citations) =
            split_output(json!({"result": null, "citations": citations})).unwrap();
        assert_eq!(result, json!(null));
        assert_eq!(citations.len(), 1);
        assert_eq!(
            split_output(json!({"answer": false})).unwrap().0,
            json!({"answer": false})
        );
    }
}
