//! Session-bound tool output storage. Resolve the storage scope at execution
//! time, since a long-lived session may switch Work or switch back to Agent.
use super::*;
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_core::artifact_store::{ARTIFACT_SCHEME, ArtifactHandle, ArtifactStore};
use kiana_session_core::compaction::estimate_plain_text_tokens;
use serde_json::json;

mod preview;
mod spool;
pub(crate) use spool::remember_spool;

pub type ArchiveProvider = Arc<dyn Fn() -> Option<OutputArchive> + Send + Sync>;

/// A handle can only be resolved by its originating session and conversation.
#[derive(Clone)]
pub struct OutputArchive {
    store: Arc<ArtifactStore>,
    scope: String,
    limit: u64,
}

impl OutputArchive {
    pub fn new(store: Arc<ArtifactStore>, scope: String, limit: u64) -> Self {
        Self {
            store,
            scope,
            limit,
        }
    }

    pub fn accepts(&self, uri: &str) -> bool {
        uri.strip_prefix(ARTIFACT_SCHEME)
            .and_then(|s| s.strip_prefix(&self.scope))
            .and_then(|s| s.strip_prefix('-'))
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
    }

    /// Stable, scope-bound reference for a projected tool result or a
    /// compacted turn. Shadow compilation computes the same name without
    /// writing anything. A conflicting or incomplete old copy is never used.
    pub fn snapshot(&self, source: &str, body: &str, persist: bool) -> Result<String, String> {
        use kiana_core::artifact_store::redact_secrets;
        use sha2::{Digest, Sha256};
        let (safe, _) = redact_secrets(body);
        let mut hash = Sha256::new();
        hash.update(source.as_bytes());
        hash.update([0]);
        hash.update(safe.as_bytes());
        let id = format!("{}-{}", self.scope, hex::encode(&hash.finalize()[..16]));
        if persist
            && self.store.save_with_id(&id, "context", body).is_err()
            && self.store.read(&id).ok().as_deref() != Some(&safe)
        {
            return Err("无法写入会话归档，原文已保留。".to_owned());
        }
        Ok(format!("{ARTIFACT_SCHEME}{id}"))
    }

    /// Read a bounded page, without ever treating the URI as a path.
    pub fn page(
        &self,
        uri: &str,
        offset: u64,
        limit: u64,
        bytes: usize,
    ) -> Result<kiana_core::artifact_store::ArtifactLines, String> {
        if !self.accepts(uri) {
            return Err("当前对话无权读取这份存档。".into());
        }
        self.store
            .read_lines(uri, offset, limit, bytes)
            .map_err(|_| "存档不可用。请检查编号、起始行和行数。".into())
    }

    fn read(
        &self,
        uri: &str,
        params: &JsonValue,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let offset = params["offset"].as_u64().unwrap_or(1);
        let limit = params["limit"].as_u64().unwrap_or(200).min(2000);
        let page = self.page(uri, offset, limit, 50 * 1024).map_err(error)?;
        let mut body = page.text;
        if body.is_empty() && !page.truncated {
            body = format!("No output at line {offset}.");
        }
        if let Some(next) = page.next_offset {
            body.push_str(&format!("\n[More output: read path={uri} offset={next}]"));
        } else if page.truncated {
            body.push_str("\n[Line truncated at the byte limit.]");
        }
        Ok(AgentToolResult {
            content: vec![block(body)],
            details: json!({"source":uri, "offset":offset, "nextOffset":page.next_offset, "truncated":page.truncated}),
            structured_content: None,
            usage: None,
            is_error: None,
            terminate: None,
        })
    }

    /// Replace only text blocks and preserve non-text blocks and tool status.
    pub fn budget(&self, tool: &str, result: &mut AgentToolResult<JsonValue>) -> bool {
        let mut blocks = result.content.iter().filter_map(|block| match block {
            UserContentBlock::Text(t) => Some(t.text.as_str()),
            _ => None,
        });
        let Some(first) = blocks.next() else {
            return false;
        };
        let text = blocks.fold(std::borrow::Cow::Borrowed(first), |mut acc, s| {
            acc.to_mut().push_str(s);
            acc
        });
        let output = match tool {
            "bash" | "powershell" | "shell" => result
                .structured_content
                .as_ref()
                .filter(|v| v["truncated"] == false)
                .and_then(|v| v["output"].as_str())
                .unwrap_or(&text),
            _ => &text,
        };
        let tokens = estimate_plain_text_tokens(output);
        if tokens <= self.limit {
            return false;
        }
        let id = format!("{}-{}", self.scope, uuid::Uuid::new_v4().simple());
        let stored = self.store.save_with_id(&id, tool, output);
        let safe = if stored.as_ref().is_ok_and(|h| !h.redacted) {
            std::borrow::Cow::Borrowed(output)
        } else {
            std::borrow::Cow::Owned(kiana_core::artifact_store::redact_secrets(output).0)
        };
        let (preview, lines) = preview::render(&safe, stored.as_ref().ok(), self.limit);
        publish(result, preview, stored.ok(), lines, tokens);
        true
    }
}

fn publish(
    result: &mut AgentToolResult<JsonValue>,
    mut body: String,
    handle: Option<ArtifactHandle>,
    lines: usize,
    tokens: u64,
) {
    if let Some(code) = result
        .structured_content
        .as_ref()
        .and_then(|v| v["exit_code"].as_i64())
        .filter(|code| *code != 0)
    {
        body.push_str(&format!("\nCommand exited with code {code}"));
    }
    result
        .content
        .retain(|item| !matches!(item, UserContentBlock::Text(_)));
    result.content.insert(0, block(body));
    // Avoid a second copy in structuredContent or an internal spool path.
    result.structured_content = result.structured_content.take().and_then(|original| {
        let code = original["exit_code"].as_i64()?;
        let summary = handle
            .as_ref()
            .map_or_else(|| "存档失败".into(), |h| h.uri());
        Some(json!({
            "output":summary, "truncated":true, "exit_code":code,
            "wall_time_seconds": original["wall_time_seconds"].as_f64().unwrap_or(0.0)
        }))
    });
    if !result.details.is_object() {
        result.details = if result.details.is_null() {
            json!({})
        } else {
            json!({"originalDetails": result.details.take()})
        };
    }
    if let Some(details) = result.details.as_object_mut() {
        details.remove("fullOutputPath");
        details.remove("truncation");
        if let Some(h) = handle {
            details.insert("outputArchive".into(), json!({
                "uri":h.uri(), "lines":lines, "tokens":tokens, "bytes":h.bytes, "redacted":h.redacted
            }));
        }
    }
}

fn block(text: String) -> UserContentBlock {
    UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text,
        text_signature: None,
    })
}

fn error(message: String) -> AgentToolError {
    AgentToolError {
        message,
        name: None,
        stack: None,
    }
}

struct ArchiveExecute {
    inner: Arc<dyn AgentToolExecute>,
    name: String,
    builtin: bool,
    provider: ArchiveProvider,
    shell_max: Option<usize>,
}

/// Bind archive handling to the tool invocation itself, before its result
/// is observed by the caller, scheduler and session recorder.
pub fn wrap(
    mut tool: AgentTool,
    builtin: bool,
    provider: ArchiveProvider,
    shell_max: Option<usize>,
) -> AgentTool {
    if builtin && tool.name == "read" {
        tool.description.push_str(" To read stored output, pass its artifact:// reference as path with 1-based offset and limit in lines.");
    }
    tool.execute = Arc::new(ArchiveExecute {
        inner: tool.execute,
        name: tool.name.clone(),
        builtin,
        provider,
        shell_max,
    });
    tool
}

impl AgentToolExecute for ArchiveExecute {
    fn concurrency_safety(&self, params: &JsonValue) -> Option<ConcurrencySafety> {
        self.inner.concurrency_safety(params)
    }

    fn execute<'a>(
        &'a self,
        id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            let archive = (self.provider)();
            let mut spool = None;
            let source = output::path_from_params(&params);
            let max_chars = self
                .shell_max
                .filter(|_| matches!(self.name.as_str(), "bash" | "powershell" | "shell"));
            let mut result = if self.builtin
                && self.name == "read"
                && let Some(uri) = params["path"]
                    .as_str()
                    .filter(|p| p.starts_with(ARTIFACT_SCHEME))
            {
                let store = archive
                    .clone()
                    .ok_or_else(|| error("当前对话没有可用存档。".into()))?;
                let uri = uri.to_owned();
                tokio::task::spawn_blocking(move || store.read(&uri, &params))
                    .await
                    .map_err(|e| error(e.to_string()))??
            } else {
                let execute = self.inner.execute(id, params, signal, on_update);
                let captures = self.builtin
                    && archive.is_some()
                    && matches!(self.name.as_str(), "bash" | "powershell" | "shell");
                if captures {
                    let (result, capture) = spool::capture(async {
                        match self.shell_max {
                            Some(max) => SHELL_OUTPUT_MAX_CHARS.scope(max, execute).await,
                            None => execute.await,
                        }
                    })
                    .await;
                    spool = capture;
                    result?
                } else {
                    execute.await?
                }
            };
            let Some(store) = archive else {
                return Ok(result);
            };
            let name = self.name.clone();
            tokio::task::spawn_blocking(move || {
                if let Some(spool) = spool
                    && result
                        .structured_content
                        .as_ref()
                        .is_some_and(|v| v["truncated"] == true)
                    && store.archive_spool(&name, spool, &mut result)
                {
                    return result;
                }
                // Existing tool-specific limits still apply below the token
                // threshold, e.g. a smaller explicit shell.maxOutputChars.
                if !store.budget(&name, &mut result) {
                    output::apply_budget(
                        &mut result,
                        &name,
                        &store.store,
                        max_chars,
                        source.as_deref(),
                    );
                }
                result
            })
            .await
            .map_err(|e| error(e.to_string()))
        })
    }
}

#[cfg(test)]
mod tests;
