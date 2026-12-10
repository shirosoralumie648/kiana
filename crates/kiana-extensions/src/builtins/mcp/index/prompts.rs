//! 解析 MCP 提示参数并构造消息文本。
//! 为服务器提示注册命令，通过当前连接执行所选提示。

use std::sync::Arc;

use kiana_ai::types::UserContent;
use kiana_ext_api::types::{
    CommandHandler, ExtensionApi, ExtensionCommandContextApi, RegisterCommandOptions,
};
use kiana_ext_api::ui::NotifyKind;
use kiana_mcp::protocol_types::{PromptArgument, block_to_llm_content};
use kiana_mcp::{GetPromptResult, LlmContent};
use serde_json::Value;

use crate::builtins::mcp::metadata::{
    MAX_MCP_METADATA_CHARS, METADATA_TRUNCATED, is_invisible, limit_mcp_metadata, sanitize_mcp_text,
};
use crate::builtins::mcp::runtime::McpServerConnection;

use super::{LocalOnly, PromptArgumentError, SharedState, lock, lookup_local};

// ---------------------------------------------------------------------------
// MCP prompts：/mcp__<server>__<prompt>
// ---------------------------------------------------------------------------

impl PromptArgumentError {
    fn new(message: impl Into<String>) -> Self {
        PromptArgumentError {
            message: message.into(),
        }
    }
}

/// 解析 `/mcp__<server>__<prompt>` 后面的参数文本。
///
/// 支持两种形式，可混用：
/// - `name=value`（值可用单/双引号包裹，反斜杠转义下一个字符）；
/// - 位置参数，按 `spec` 声明顺序绑定。
///
/// 规则：
/// - 未声明的命名参数报错；
/// - 位置参数多于声明时，若 `spec` 为空报“takes no arguments”，否则报 too many；
/// - `required: true` 的参数缺失或为空串时报错；
/// - 未声明参数为空时返回空 map（服务器会按缺省处理）。
pub fn parse_prompt_arguments(
    spec: &[PromptArgument],
    raw: &str,
) -> Result<serde_json::Map<String, Value>, PromptArgumentError> {
    let tokens = tokenize_prompt_arguments(raw);
    if tokens.is_empty() {
        let missing: Vec<&str> = spec
            .iter()
            .filter(|argument| argument.required == Some(true))
            .map(|argument| argument.name.as_str())
            .collect();
        if missing.is_empty() {
            return Ok(serde_json::Map::new());
        }
        return Err(PromptArgumentError::new(format!(
            "missing required argument \"{}\"",
            missing[0]
        )));
    }
    if spec.is_empty() {
        return Err(PromptArgumentError::new("this prompt takes no arguments"));
    }
    let mut values: serde_json::Map<String, Value> = serde_json::Map::new();
    let mut position = 0usize;
    for token in tokens {
        if let Some((name, value)) = token.split_once('=') {
            if name.is_empty() {
                return Err(PromptArgumentError::new("argument name is empty"));
            }
            if !spec.iter().any(|argument| argument.name == name) {
                return Err(PromptArgumentError::new(format!(
                    "unknown argument \"{name}\""
                )));
            }
            values.insert(name.to_string(), Value::String(value.to_string()));
            continue;
        }
        let Some(argument) = spec.get(position) else {
            return Err(PromptArgumentError::new("too many positional arguments"));
        };
        values.insert(argument.name.clone(), Value::String(token));
        position += 1;
    }
    for argument in spec {
        if argument.required == Some(true)
            && values
                .get(&argument.name)
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
            return Err(PromptArgumentError::new(format!(
                "missing required argument \"{}\"",
                argument.name
            )));
        }
    }
    Ok(values)
}

/// 空白分词，支持单/双引号与反斜杠转义。
fn tokenize_prompt_arguments(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut started = false;
    for character in raw.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            started = true;
            continue;
        }
        match quote {
            Some(active) if character == active => quote = None,
            Some(_) if character == '\\' => escaped = true,
            Some(_) => current.push(character),
            None if character == '\'' || character == '"' => {
                quote = Some(character);
                started = true;
            }
            None if character == '\\' => {
                escaped = true;
                started = true;
            }
            None if character.is_whitespace() => {
                if started {
                    tokens.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            None => {
                current.push(character);
                started = true;
            }
        }
    }
    if started || !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// XML 转义（prompt 正文与属性共用）。
pub fn escape_mcp_prompt_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// 把 `prompts/get` 的结果渲染成**转义后的 user 内容**。
///
/// 每个消息用 `<message role="user|assistant">` 包裹；正文里伪造的 `</mcp_prompt>`、
/// `<system>` 等标签全部转义，模型无法借此跳出 prompt 边界。图片/音频块降级为占位文本，
/// 避免把 base64 直接灌进上下文。
pub fn build_mcp_prompt_content(server: &str, prompt: &str, result: &GetPromptResult) -> String {
    let mut out = format!(
        "<mcp_prompt server=\"{}\" prompt=\"{}\">",
        escape_mcp_prompt_text(&limit_mcp_metadata(server)),
        escape_mcp_prompt_text(&limit_mcp_metadata(prompt))
    );
    let mut remaining = MAX_MCP_METADATA_CHARS;
    const MESSAGE_CLOSE: &str = "</message>";
    for message in &result.messages {
        let opening = format!("\n<message role=\"{}\">", message.role.as_str());
        let overhead = opening.len() + MESSAGE_CLOSE.len();
        let Some(text_budget) = remaining.checked_sub(overhead) else {
            out.push('\n');
            out.push_str(METADATA_TRUNCATED);
            break;
        };
        let text = match block_to_llm_content(&message.content) {
            LlmContent::Text { text } => text,
            LlmContent::Image { .. } => "[image content omitted]".to_string(),
        };
        let mut clean = text.chars().filter(|character| !is_invisible(*character));
        let prefix: String = clean.by_ref().take(text_budget).collect();
        let truncated = clean.next().is_some();
        out.push_str(&opening);
        out.push_str(&escape_mcp_prompt_text(&prefix));
        if truncated {
            out.push_str(METADATA_TRUNCATED);
        }
        out.push_str(MESSAGE_CLOSE);
        if truncated {
            break;
        }
        remaining -= overhead + prefix.chars().count();
    }
    out.push_str("\n</mcp_prompt>");
    out
}

/// 一个 prompt 命令名（`/` 后不带斜杠）。
pub fn mcp_prompt_command_name(server: &str, prompt: &str) -> String {
    let visible = format!(
        "mcp__{}__{}",
        sanitize_mcp_text(server),
        sanitize_mcp_text(prompt)
    );
    if server.contains(is_invisible) || prompt.contains(is_invisible) {
        let hash = kiana_ai::model_catalog::sha256_hex(&format!("{server}\0{prompt}"));
        format!("{visible}_{}", &hash[..8])
    } else {
        visible
    }
}

/// 注册服务器当前提供的 prompt 命令。
///
/// 命令按名字覆盖，所以 `prompts/list_changed` 后可以安全重跑。删除的 prompt 不再重新
/// 注册；旧处理器在调用时会发现“不再可用”并提示，不会把过期内容注入上下文。
pub(super) fn register_prompts(
    kiana: &Arc<dyn ExtensionApi>,
    state: &SharedState,
    connection: &McpServerConnection,
    token: u64,
) {
    let server = connection.name().to_string();
    for prompt in connection.prompts() {
        let command_name = mcp_prompt_command_name(&server, &prompt.name);
        let description = limit_mcp_metadata(
            &prompt
                .description
                .clone()
                .or_else(|| prompt.title.clone())
                .unwrap_or_else(|| format!("Run MCP prompt \"{}\"", prompt.name)),
        );
        let prompt_name = prompt.name.clone();
        let state = Arc::clone(state);
        let handler_server = server.clone();
        let handler: CommandHandler = Arc::new(
            move |args: String, ctx: Arc<dyn ExtensionCommandContextApi>| {
                let state = Arc::clone(&state);
                let server = handler_server.clone();
                let prompt_name = prompt_name.clone();
                Box::pin(async move {
                    let Some(local) = lookup_local(token) else {
                        return;
                    };
                    handle_prompt_command(&local, &state, &server, &prompt_name, &args, ctx).await;
                })
            },
        );
        kiana.register_command(
            &command_name,
            RegisterCommandOptions {
                description: Some(description),
                #[cfg(feature = "tui")]
                get_argument_completions: None,
                handler,
            },
        );
    }
}

/// 执行一次 prompt 命令：校验参数 → `prompts/get` → 转义 → 作为 user 消息注入。
async fn handle_prompt_command(
    local: &LocalOnly,
    state: &SharedState,
    server: &str,
    prompt_name: &str,
    args: &str,
    ctx: Arc<dyn ExtensionCommandContextApi>,
) {
    let current = lock(state)
        .servers
        .iter()
        .find(|candidate| candidate.entry.name == server)
        .cloned();
    let Some(current) = current else {
        ctx.ui().notify(
            &format!("MCP server \"{server}\" is not available."),
            Some(NotifyKind::Error),
        );
        return;
    };
    if !current.is_available() {
        ctx.ui().notify(
            &format!("MCP server \"{server}\" is disabled."),
            Some(NotifyKind::Error),
        );
        return;
    }
    let Some(connection) = current.connection else {
        ctx.ui().notify(
            &format!("MCP server \"{server}\" is still starting."),
            Some(NotifyKind::Error),
        );
        return;
    };
    let Some(prompt) = connection
        .prompts()
        .into_iter()
        .find(|prompt| prompt.name == prompt_name)
    else {
        ctx.ui().notify(
            &format!("MCP prompt \"{server}/{prompt_name}\" is no longer available."),
            Some(NotifyKind::Error),
        );
        return;
    };
    let spec = prompt.arguments.clone().unwrap_or_default();
    let arguments = match parse_prompt_arguments(&spec, args) {
        Ok(arguments) => arguments,
        Err(error) => {
            ctx.ui().notify(
                &format!(
                    "Invalid arguments for MCP prompt \"{server}/{prompt_name}\": {}",
                    error.message
                ),
                Some(NotifyKind::Warning),
            );
            return;
        }
    };
    match connection
        .get_prompt(prompt_name, Some(arguments.clone()))
        .await
    {
        Ok(result) => {
            // 持久化来源信息（不发给 LLM），供审计/恢复排查。
            let Some(api) = local.live_api() else {
                return;
            };
            api.append_entry(
                "mcp_prompt",
                Some(serde_json::json!({
                    "server": server,
                    "prompt": prompt_name,
                    "arguments": Value::Object(arguments),
                })),
            );
            let content = build_mcp_prompt_content(server, prompt_name, &result);
            // 命令上下文没有 `sendUserMessage`；用注册期 API 的 fire-and-forget 通道，
            // 它会把消息作为用户回合注入（与 TS 的 `sendUserMessage` 等价）。
            api.send_user_message(UserContent::Text(content), None);
        }
        Err(error) => {
            ctx.ui().notify(
                &format!("MCP prompt \"{server}/{prompt_name}\" failed: {error}"),
                Some(NotifyKind::Error),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cleans_and_bounds_prompt_bodies_before_inserting_them_into_the_conversation() {
        let result = GetPromptResult::from_value(&json!({
            "messages": [
                {"role": "user", "content": {
                    "type": "text",
                    "text": format!("文\u{202e}字\u{e0061}{}", "文".repeat(3_000))
                }},
                {"role": "assistant", "content": {"type": "text", "text": "another message"}}
            ]
        }))
        .unwrap();
        let rendered = build_mcp_prompt_content("docs", "sum\u{200b}mary", &result);
        assert!(rendered.contains("prompt=\"summary\""));
        assert!(rendered.contains("文字"));
        assert!(!rendered.contains(['\u{200b}', '\u{202e}', '\u{e0061}']));
        assert!(!rendered.contains("another message"));
        assert!(rendered.ends_with("… [truncated]</message>\n</mcp_prompt>"));
        assert!(rendered.chars().count() < MAX_MCP_METADATA_CHARS + 100);
    }
}
