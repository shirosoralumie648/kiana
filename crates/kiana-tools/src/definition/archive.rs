//! Session-bound tool output storage. Resolve the storage scope at execution
//! time, since a long-lived session may switch Work or switch back to Agent.
use super::*;
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_core::artifact_store::{ARTIFACT_SCHEME, ArtifactHandle, ArtifactStore};
use kiana_session_core::compaction::estimate_plain_text_tokens;
use serde_json::json;

mod inventory;
mod ordered;
mod preview;
mod spool;
pub(crate) use spool::remember_spool;

/// Stable namespace shared by runtime, backup export and recovery. No
/// absolute host path needs to leave the device to rebind a restored file.
pub fn scope_id(session: &str, cwd: &str, work: Option<i64>, uid: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    let owner = json!([session, cwd, work, uid]);
    let digest = Sha256::digest(kiana_json::stringify_native(&owner).as_bytes());
    format!("o{}", hex::encode(&digest[..12]))
}

/// Only the recovery path creates these physical IDs. Retain the public
/// reference, even after --copy or recovery under a different working dir.
pub fn restored_id(scope: &str, original: &str) -> Option<String> {
    let (owner, suffix) = original.split_once('-')?;
    let hex = |value: &str, len| value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit());
    if !hex(owner.strip_prefix('o')?, 24) || !hex(suffix, 32) {
        return None;
    }
    Some(if owner == scope {
        original.to_owned()
    } else {
        format!("{scope}-r-{original}")
    })
}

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

    /// A worker has a separate namespace even when two jobs share a
    /// checkout. Resuming the same sidechain re-creates the same key.
    pub fn child(&self, child: &str, sidechain: &str) -> Self {
        let key = scope_id(
            self.store.session_id(),
            &self.scope,
            None,
            Some(&kiana_json::stringify_native(&json!([child, sidechain]))),
        );
        Self::new(self.store.clone(), key, self.limit)
    }

    pub fn accepts(&self, uri: &str) -> bool {
        self.local_uri(uri).is_some()
    }

    fn local_uri(&self, uri: &str) -> Option<String> {
        let id = uri.strip_prefix(ARTIFACT_SCHEME)?;
        if id
            .strip_prefix(&self.scope)
            .and_then(|s| s.strip_prefix('-'))
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Some(uri.to_owned());
        }
        // A foreign reference can only address an explicitly restored copy
        // under *this* owner. Never fall back to the other owner's disk ID.
        let recovered = restored_id(&self.scope, id)?;
        self.store.resolve(&recovered).ok()?;
        Some(format!("{ARTIFACT_SCHEME}{recovered}"))
    }

    /// Stable, scope-bound reference for a projected tool result or a
    /// compacted turn. Shadow compilation computes the same name without
    /// writing anything. A conflicting or incomplete old copy is never used.
    pub fn snapshot(&self, source: &str, body: &str, persist: bool) -> Result<String, String> {
        self.projection().snapshot(source, body, persist)
    }

    pub fn projection(&self) -> kiana_core::artifact_store::ProjectionArchive {
        kiana_core::artifact_store::ProjectionArchive::new(self.store.clone(), self.scope.clone())
    }

    /// Offset and limit here are UTF-8 bytes, matching peek_artifact.
    pub fn excerpt(&self, uri: &str, offset: u64, limit: usize) -> Result<(String, bool), String> {
        let local = self.local_uri(uri).ok_or("当前对话无权读取这份存档。")?;
        let handle = self.store.resolve(&local).map_err(|_| "找不到存档。")?;
        if offset > handle.bytes || limit == 0 || limit > 4096 {
            return Err("归档范围无效。".into());
        }
        let mut bytes = self
            .store
            .read_range_bytes(&handle.id, offset, limit as u64)
            .map_err(|_| "无法读取存档。")?;
        if let Err(e) = std::str::from_utf8(&bytes) {
            if e.error_len().is_some() || e.valid_up_to() == 0 {
                return Err("请使用有效的 UTF-8 字节边界。".into());
            }
            bytes.truncate(e.valid_up_to());
        }
        let more = offset.saturating_add(bytes.len() as u64) < handle.bytes;
        Ok((
            String::from_utf8(bytes).map_err(|_| "无效的存档编码。")?,
            more,
        ))
    }

    /// Read a bounded page, without ever treating the URI as a path.
    pub fn page(
        &self,
        uri: &str,
        offset: u64,
        limit: u64,
        bytes: usize,
    ) -> Result<kiana_core::artifact_store::ArtifactLines, String> {
        let local = self
            .local_uri(uri)
            .ok_or_else(|| "当前对话无权读取这份存档。".to_owned())?;
        self.store
            .read_lines(&local, offset, limit, bytes)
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
        // `web_fetch` applies its own inline budgets and saves full page text itself;
        // archiving here would replace it with redacted artifact:// previews.
        if tool == "web_fetch" {
            return false;
        }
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
        // 正文只留了末尾一段时，命令的全部输出仍在结构化结果里，存的是那一份。
        let whole = match tool {
            "bash" | "powershell" | "shell" if result.content.len() == 1 => result
                .structured_content
                .as_ref()
                .filter(|v| v["truncated"] == false)
                .and_then(|v| v["output"].as_str()),
            _ => None,
        };
        let output = whole.unwrap_or(&text);
        let tokens = if whole.is_some() {
            estimate_plain_text_tokens(output)
        } else {
            result.content.iter().fold(0u64, |sum, item| match item {
                UserContentBlock::Text(text) => {
                    sum.saturating_add(estimate_plain_text_tokens(&text.text))
                }
                _ => sum,
            })
        };
        if tokens <= self.limit {
            return false;
        }
        let multi_shell =
            matches!(tool, "bash" | "powershell" | "shell") && result.content.len() > 1;
        let complete = whole.is_some()
            || (!multi_shell
                && !matches!(
                    result
                        .structured_content
                        .as_ref()
                        .and_then(|value| value.get("truncated"))
                        .and_then(JsonValue::as_bool),
                    Some(true)
                )
                && !result
                    .details
                    .get("truncation")
                    .is_some_and(|value| !value.is_null())
                && result.details.get("truncated").and_then(JsonValue::as_bool) != Some(true)
                && result.details["outputArchive"]["complete"].as_bool() != Some(false));
        if whole.is_none() && result.content.len() > 1 {
            return ordered::budget(self, tool, result, tokens, complete);
        }
        let id = format!("{}-{}", self.scope, uuid::Uuid::new_v4().simple());
        let stored = self.store.save_with_id(&id, tool, output);
        let safe = if stored.as_ref().is_ok_and(|h| !h.redacted) {
            std::borrow::Cow::Borrowed(output)
        } else {
            std::borrow::Cow::Owned(kiana_core::artifact_store::redact_secrets(output).0)
        };
        let (preview, lines) = preview::render(&safe, stored.as_ref().ok(), self.limit, complete);
        publish(result, preview, stored.ok(), lines, tokens, complete);
        true
    }
}

fn publish(
    result: &mut AgentToolResult<JsonValue>,
    mut body: String,
    handle: Option<ArtifactHandle>,
    lines: usize,
    tokens: u64,
    complete: bool,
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
    publish_metadata(result, handle, lines, tokens, complete);
}

fn publish_metadata(
    result: &mut AgentToolResult<JsonValue>,
    handle: Option<ArtifactHandle>,
    lines: usize,
    tokens: u64,
    complete: bool,
) {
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
        // A failed save must never leave an unrelated or stale reference.
        details.remove("outputArchive");
        details.remove("allTextOmitted");
        if let Some(h) = handle {
            details.insert(
                "outputArchive".into(),
                json!({
                    "uri":h.uri(), "lines":lines, "tokens":tokens, "bytes":h.bytes,
                    "redacted":h.redacted, "complete":complete
                }),
            );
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
            // `read` already bounds each page by its own line, byte and token
            // limits. Re-budgeting it here would turn a continuous page into a
            // head/tail preview and archive only an incomplete page as if it
            // were the complete tool output.
            if self.builtin && self.name == "read" {
                return Ok(result);
            }
            let Some(store) = archive else {
                return Ok(result);
            };
            let name = self.name.clone();
            tokio::task::spawn_blocking(move || {
                if let Some(spool) = spool
                    && result.content.len() == 1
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
