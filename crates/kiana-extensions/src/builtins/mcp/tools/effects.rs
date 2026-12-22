//! Process-local uncertainty guard and opt-in structured effect observation.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kiana_agent_core::{AgentToolCallOutcome, AgentToolResult};
use kiana_ext_api::ExtensionToolContextApi;
use kiana_mcp::auth_provider::McpTransportError;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{details_json, text_block};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::builtins::mcp) struct EffectContract {
    pub idempotency_argument: Option<String>,
    pub readback: Option<Readback>,
    #[serde(default)]
    pub recovery: super::recovery::RecoveryContract,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::builtins::mcp) struct Readback {
    pub tool: String,
    object_id: String,
    write_object_argument: Option<String>,
    read_object_argument: String,
    scope: BTreeMap<String, String>,
    read_version: String,
    write_version: String,
    write_success_field: String,
    expected_argument: String,
    observed_field: String,
    timeout_ms: u64,
}

impl Readback {
    pub fn valid(&self) -> bool {
        (1..=30_000).contains(&self.timeout_ms)
            && !self.scope.is_empty()
            && [
                &self.tool,
                &self.object_id,
                &self.read_object_argument,
                &self.read_version,
                &self.write_version,
                &self.write_success_field,
                &self.expected_argument,
                &self.observed_field,
            ]
            .into_iter()
            .all(|field| !field.trim().is_empty())
            && self.scope.iter().all(|(read, write)| {
                !read.trim().is_empty()
                    && !write.trim().is_empty()
                    && read != &self.read_object_argument
            })
    }
}

pub(in crate::builtins::mcp) type ResolveRead = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

#[derive(Clone, Default)]
pub(in crate::builtins::mcp) struct Effects {
    ops: Arc<Mutex<HashMap<OperationId, Operation>>>,
}

#[derive(PartialEq, Eq, Hash)]
struct OperationId {
    session: String,
    digest: String,
}

struct Operation {
    pending: bool,
    key: Option<String>,
}

pub(super) struct Attempt {
    ops: Arc<Mutex<HashMap<OperationId, Operation>>>,
    id: OperationId,
    previous_unknown: bool,
    dispatched: AtomicBool,
    settled: bool,
}

impl Effects {
    pub(super) fn begin(
        &self,
        session: &str,
        mut args: Value,
        idempotency_argument: Option<&str>,
    ) -> Result<(Attempt, Value), &'static str> {
        if let Some(field) = idempotency_argument {
            args.as_object_mut()
                .ok_or("MCP effect arguments must be an object.")?
                .remove(field);
        }
        let id = OperationId {
            session: session.to_owned(),
            digest: kiana_ai::model_catalog::sha256_hex(&kiana_json::stringify_canonical_lexical(
                &args,
            )),
        };
        let mut ops = self
            .ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous_unknown = ops.contains_key(&id);
        if !previous_unknown && ops.len() >= 512 {
            return Err(
                "MCP effect tracking is full. Resolve previous unknown outcomes before starting more writes.",
            );
        }
        let op = ops
            .entry(OperationId {
                session: id.session.clone(),
                digest: id.digest.clone(),
            })
            .or_insert_with(|| Operation {
                pending: false,
                key: idempotency_argument.map(|_| uuid::Uuid::new_v4().to_string()),
            });
        if op.pending || (previous_unknown && (op.key.is_none() || idempotency_argument.is_none()))
        {
            return Err(
                "The previous matching MCP write may already have executed or still be in flight. Outcome unknown. Do not repeat it. Check with the service or ask the user.",
            );
        }
        if let Some((field, key)) = idempotency_argument.zip(op.key.as_ref()) {
            args[field] = Value::String(key.clone());
        }
        op.pending = true;
        Ok((
            Attempt {
                ops: Arc::clone(&self.ops),
                id,
                previous_unknown,
                dispatched: AtomicBool::new(false),
                settled: false,
            },
            args,
        ))
    }
}

impl Attempt {
    pub fn dispatched(&self) {
        self.dispatched.store(true, Ordering::Relaxed);
    }

    fn did_dispatch(&self) -> bool {
        self.dispatched.load(Ordering::Relaxed)
    }

    pub fn settle(mut self, ambiguous: bool, allow_clear: bool) {
        self.settled = true;
        self.finish(ambiguous || (self.previous_unknown && !allow_clear));
    }

    fn finish(&self, retain: bool) {
        let mut ops = self
            .ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if retain {
            if let Some(op) = ops.get_mut(&self.id) {
                op.pending = false;
            }
        } else {
            ops.remove(&self.id);
        }
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.settled {
            self.finish(self.previous_unknown || self.did_dispatch());
        }
    }
}

pub(super) fn ambiguous(error: &McpTransportError) -> bool {
    error.is_timeout_error()
        || error.is_abort()
        || error.is_type_error()
        || matches!(
            error.name(),
            "McpTimeoutError" | "McpConnectionClosedError" | "SyntaxError"
        )
        || matches!(error.status(), Some(408 | 500..=599))
}

pub(super) fn unknown(server: &str, tool: &str, reason: &str) -> AgentToolResult<Value> {
    let mut details = details_json(server, tool, None);
    details["remoteEffect"] = json!({"status":"unknown","reason":reason});
    AgentToolResult {
        content: vec![text_block(reason.to_owned())],
        details,
        structured_content: None,
        usage: None,
        is_error: Some(true),
        terminate: None,
    }
}

struct ObservationRequest<'a> {
    object: &'a Value,
    scope: BTreeMap<&'a str, &'a Value>,
    expected: &'a Value,
    version: u64,
}

impl Readback {
    fn request<'a>(&'a self, args: &'a Value, result: &'a Value) -> Option<ObservationRequest<'a>> {
        let object = result.get(&self.object_id).filter(|id| stable_id(id))?;
        if let Some(write_object) = &self.write_object_argument
            && args.get(write_object) != Some(object)
        {
            return None;
        }
        let version = result.get(&self.write_version)?.as_u64()?;
        let expected = args.get(&self.expected_argument)?;
        let scope = self
            .scope
            .iter()
            .map(|(query, write)| {
                Some((
                    query.as_str(),
                    args.get(write).filter(|value| stable_id(value))?,
                ))
            })
            .collect::<Option<_>>()?;
        Some(ObservationRequest {
            object,
            scope,
            expected,
            version,
        })
    }

    fn compare(
        &self,
        request: &ObservationRequest<'_>,
        returned: &Value,
    ) -> (&'static str, &'static str) {
        if returned.get(&self.read_object_argument) != Some(request.object)
            || request
                .scope
                .iter()
                .any(|(field, value)| returned.get(*field) != Some(*value))
        {
            return ("unverified", "object_or_scope_mismatch");
        }
        if returned
            .get(&self.read_version)
            .and_then(Value::as_u64)
            .is_none_or(|version| version < request.version)
        {
            return ("unverified", "stale_or_incomparable_version");
        }
        match returned.get(&self.observed_field) {
            Some(value) if value == request.expected => ("observed", "matching_state"),
            Some(_) => ("conflict", "different_state"),
            None => ("unverified", "missing_field"),
        }
    }
}

fn stable_id(value: &Value) -> bool {
    value.as_u64().is_some() || value.as_str().is_some_and(|value| !value.trim().is_empty())
}

pub(super) fn reported_only(write_id: &str, output: &mut AgentToolResult<Value>) {
    output.details["remoteEffect"] = json!({
        "writeCallId": write_id, "writeResponse": "reported_success",
        "status": "unverified", "reason": "no_readback_contract",
    });
    output.content.insert(
        0,
        text_block(
            "The MCP write reported success. The remote state was not independently checked.",
        ),
    );
}

pub(super) async fn observe(
    contract: &Readback,
    resolve: &ResolveRead,
    ctx: &dyn ExtensionToolContextApi,
    write_id: &str,
    args: &Value,
    output: &mut AgentToolResult<Value>,
) {
    observe_with(
        contract,
        resolve,
        write_id,
        args,
        output,
        |tool, args, cancel| {
            Box::pin(async move {
                ctx.execute_tool(
                    &tool,
                    args,
                    Some(kiana_ext_api::types::ExecuteToolOptions {
                        signal: Some(cancel),
                        on_update: None,
                    }),
                )
                .await
            })
        },
        ctx.signal(),
    )
    .await;
}

pub(super) async fn observe_with<'a>(
    contract: &Readback,
    resolve: &ResolveRead,
    write_id: &str,
    args: &Value,
    output: &mut AgentToolResult<Value>,
    query: impl FnOnce(
        String,
        Value,
        tokio_util::sync::CancellationToken,
    ) -> kiana_ext_api::BoxFuture<'a, AgentToolCallOutcome>,
    signal: Option<tokio_util::sync::CancellationToken>,
) {
    let write_result = output
        .structured_content
        .as_ref()
        .and_then(|result| result.get("structuredContent"));
    if write_result
        .and_then(|result| result.get(&contract.write_success_field))
        .and_then(Value::as_bool)
        != Some(true)
    {
        output.details["remoteEffect"] = json!({
            "writeCallId": write_id, "status": "unverified", "reason": "write_response_unconfirmed"
        });
        output.content.insert(0, text_block("The MCP result did not confirm the configured write result. The remote state was not checked. Verify before retrying."));
        return;
    }
    let mut receipt = json!({"writeCallId":write_id,"writeResponse":"reported_success"});
    let (state, reason) = if let Some(request) =
        write_result.and_then(|result| contract.request(args, result))
    {
        if let Some(tool) = resolve(&contract.tool) {
            let read_args = request
                .scope
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).clone()))
                .chain([(
                    contract.read_object_argument.clone(),
                    request.object.clone(),
                )])
                .collect::<Map<_, _>>();
            let start = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            receipt["queryStartedAtMs"] = json!(start);
            let cancel = signal.map_or_else(tokio_util::sync::CancellationToken::new, |signal| {
                signal.child_token()
            });
            let outcome = tokio::time::timeout(
                Duration::from_millis(contract.timeout_ms),
                query(tool, Value::Object(read_args), cancel.clone()),
            )
            .await;
            match outcome {
                Ok(outcome) => {
                    receipt["readCallId"] = json!(outcome.tool_call.id);
                    receipt["observedAtMs"] = json!(
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as u64
                    );
                    if outcome.is_error {
                        ("unverified", "read_failed_or_denied")
                    } else if let Some(returned) = outcome
                        .result
                        .structured_content
                        .as_ref()
                        .and_then(|value| value.get("structuredContent"))
                    {
                        contract.compare(&request, returned)
                    } else {
                        ("unverified", "missing_structured_readback")
                    }
                }
                Err(_) => {
                    cancel.cancel();
                    ("unverified", "read_timeout")
                }
            }
        } else {
            ("unverified", "read_tool_unavailable")
        }
    } else {
        ("unverified", "missing_object_scope_or_version")
    };
    receipt["status"] = json!(state);
    receipt["reason"] = json!(reason);
    output.details["remoteEffect"] = receipt;
    let message = match state {
        "observed" => {
            "The MCP write reported success. The readback observed the requested state at the query time. This observation establishes state only."
        }
        "conflict" => {
            "The MCP write reported success. The readback found a conflicting state at a comparable version. Check with the user or the service before any further write."
        }
        _ => {
            "The MCP write reported success. The readback could not verify the remote state. Check with the user or the service before any further write."
        }
    };
    output.content.insert(
        0,
        text_block(format!("{message} Readback reason: {reason}.")),
    );
}

#[cfg(test)]
mod tests;
