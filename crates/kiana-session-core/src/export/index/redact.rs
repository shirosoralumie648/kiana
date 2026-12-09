//! 在副本上裁剪导出元数据并脱敏，保留会话原始数据。

use std::mem;

use indexmap::IndexMap;
use kiana_ai::types::JsonValue;
use kiana_core::artifact_store::redact_secrets;
use kiana_core::paths::{PathInputOptions, normalize_path};

use super::{ExportOptions, RedactPolicy, RenderedToolHtml, SessionData};

const REDACTED: &str = "[REDACTED]";

pub(super) fn apply_export_options(data: &mut SessionData, options: &ExportOptions<'_>) {
    if !options.include_system_prompt {
        data.system_prompt = None;
    }
    if !options.include_tools {
        data.tools = None;
    }
    if !options.include_system_prompt || !options.include_tools {
        for entry in &mut data.entries {
            filter_entry_metadata(entry, options);
        }
    }
    if options.redact == RedactPolicy::FullSanitize
        && let Some(JsonValue::String(cwd)) = data.header.get_mut("cwd")
    {
        mask_home(cwd);
    }

    let redact = options.redact != RedactPolicy::Off;
    if !redact && !options.strip_images && options.include_tools {
        return;
    }
    let mut roots = vec![&mut data.header];
    roots.extend(&mut data.entries);
    roots.extend(data.leaf_id.iter_mut());
    if let Some(prompt) = &mut data.system_prompt {
        sanitize_text(prompt, options.strip_images, redact);
    }
    for tool in data.tools.iter_mut().flatten() {
        sanitize_text(&mut tool.name, options.strip_images, redact);
        sanitize_text(&mut tool.description, options.strip_images, redact);
        roots.push(&mut tool.parameters);
    }
    sanitize_json(roots, options, redact);
}

fn filter_entry_metadata(entry: &mut JsonValue, options: &ExportOptions<'_>) {
    let Some(fields) = entry.as_object_mut() else {
        return;
    };
    if !options.include_system_prompt {
        for key in ["systemMessage", "systemPrompt"] {
            if let Some(value) = fields.shift_remove(key) {
                discard_json(value);
            }
        }
    }
    if let Some(message) = fields.get_mut("message").and_then(JsonValue::as_object_mut) {
        match message.get("role").and_then(JsonValue::as_str) {
            Some("system") if !options.include_system_prompt => {
                retain_message_metadata(message);
            }
            Some("toolResult" | "bashExecution") if !options.include_tools => {
                retain_message_metadata(message);
                if message.get("role").and_then(JsonValue::as_str) == Some("bashExecution") {
                    message.insert("exitCode".to_owned(), JsonValue::Null);
                }
            }
            _ => {}
        }
    }
    if !options.include_tools {
        for key in ["message", "systemMessage"] {
            if let Some(message) = fields.get_mut(key).and_then(JsonValue::as_object_mut) {
                for key in ["toolsAdded", "toolsRemoved"] {
                    if let Some(value) = message.shift_remove(key) {
                        discard_json(value);
                    }
                }
            }
        }
    }
}

fn retain_message_metadata(fields: &mut serde_json::Map<String, JsonValue>) {
    fields.retain(|key, value| {
        if matches!(key.as_str(), "role" | "timestamp") {
            return true;
        }
        discard_json(mem::take(value));
        false
    });
}

fn sanitize_json(mut pending: Vec<&mut JsonValue>, options: &ExportOptions<'_>, redact: bool) {
    // 输入包括任意深度的工具参数与未知扩展字段，显式工作栈避免递归遍历。
    while let Some(value) = pending.pop() {
        if omit_content_block(value, options) {
            discard_json(mem::take(value));
            continue;
        }
        match value {
            JsonValue::Array(values) => {
                values.retain_mut(|value| {
                    if omit_content_block(value, options) {
                        discard_json(mem::take(value));
                        false
                    } else {
                        true
                    }
                });
                pending.extend(values);
            }
            JsonValue::Object(fields) => {
                if redact {
                    redact_fields(fields);
                }
                pending.extend(fields.values_mut());
            }
            JsonValue::String(text) => sanitize_text(text, options.strip_images, redact),
            _ => {}
        }
    }
}

fn omit_content_block(value: &JsonValue, options: &ExportOptions<'_>) -> bool {
    match value.get("type").and_then(JsonValue::as_str) {
        Some("image") => options.strip_images,
        Some("toolCall") => !options.include_tools,
        _ => false,
    }
}

fn discard_json(value: JsonValue) {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            JsonValue::Object(fields) => pending.extend(fields.into_values()),
            JsonValue::Array(values) => pending.extend(values),
            _ => {}
        }
    }
}

fn redact_fields(fields: &mut serde_json::Map<String, JsonValue>) {
    for (key, value) in fields.iter_mut() {
        if is_sensitive_key(key) && !value.is_null() {
            discard_json(mem::replace(value, JsonValue::String(REDACTED.to_owned())));
        }
    }
    // JSON 对象名也可能包含凭据。重建时保留非敏感原名与插入序。
    let renamed: Vec<_> = fields.keys().map(|key| redact_text(key)).collect();
    if renamed
        .iter()
        .zip(fields.keys())
        .all(|(new, old)| new == old)
    {
        return;
    }
    let original = mem::take(fields);
    let safe_keys: std::collections::HashSet<_> = renamed
        .iter()
        .zip(original.keys())
        .filter_map(|(new, old)| (new == old).then_some(old.clone()))
        .collect();
    for ((old, value), mut name) in original.into_iter().zip(renamed) {
        if old != name {
            while fields.contains_key(&name) || safe_keys.contains(&name) {
                name.push('_');
            }
        }
        fields.insert(name, value);
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "password"
            | "passwd"
            | "passphrase"
            | "secret"
            | "token"
            | "apikey"
            | "accesstoken"
            | "refreshtoken"
            | "clientsecret"
            | "privatekey"
            | "authorization"
            | "proxy-authorization"
            | "cookie"
    ) || [
        "_password",
        "_passwd",
        "_secret",
        "_token",
        "_key",
        "-password",
        "-secret",
        "-token",
        "-key",
    ]
    .iter()
    .any(|suffix| key.ends_with(suffix))
}

pub(super) fn redact_rendered_tools(rendered: &mut IndexMap<String, RenderedToolHtml>) {
    for (id, mut tool) in mem::take(rendered) {
        for html in [
            &mut tool.call_html,
            &mut tool.result_html_collapsed,
            &mut tool.result_html_expanded,
        ]
        .into_iter()
        .flatten()
        {
            *html = redact_text(html);
        }
        // 字符索引字段可能把一条凭据拆成多个独立字符。
        tool.spread_character_keys.clear();
        rendered.insert(redact_text(&id), tool);
    }
}

fn sanitize_text(text: &mut String, strip_images: bool, redact: bool) {
    if strip_images {
        *text = replace_matching(text, image_uri_len, "[image removed]");
    }
    if redact {
        *text = redact_text(text);
    }
}

fn redact_text(text: &str) -> String {
    let text = replace_matching(text, short_secret_len, REDACTED);
    redact_secrets(&text).0
}

fn replace_matching(text: &str, match_len: fn(&str) -> Option<usize>, marker: &str) -> String {
    let mut rest = text;
    let mut output = String::with_capacity(text.len());
    let mut previous_word = false;
    while let Some(character) = rest.chars().next() {
        if !previous_word && let Some(length) = match_len(rest) {
            output.push_str(marker);
            rest = &rest[length..];
            previous_word = false;
        } else {
            output.push(character);
            rest = &rest[character.len_utf8()..];
            previous_word = character.is_alphanumeric() || character == '_';
        }
    }
    output
}

fn strip_ascii_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let (start, rest) = text.split_at_checked(prefix.len())?;
    start.eq_ignore_ascii_case(prefix).then_some(rest)
}

fn image_uri_len(text: &str) -> Option<usize> {
    let tail = strip_ascii_prefix(text, "data:image/")?;
    let end = tail.find(|char: char| {
        char.is_whitespace() || matches!(char, '\'' | '"' | '<' | '>' | ')' | ']')
    });
    Some("data:image/".len() + end.unwrap_or(tail.len()))
}

fn short_secret_len(text: &str) -> Option<usize> {
    for prefix in ["sk-", "ghp_", "github_pat_"] {
        if let Some(tail) = strip_ascii_prefix(text, prefix) {
            let length = tail.bytes().take_while(|b| credential_byte(*b)).count();
            if length > 0 {
                return Some(prefix.len() + length);
            }
        }
    }
    if let Some(length) = auth_token_len(text, "bearer") {
        return Some(length);
    }
    assignment_len(text)
}

fn credential_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn auth_token_len(text: &str, scheme: &str) -> Option<usize> {
    let rest = strip_ascii_prefix(text, scheme)?;
    let value = rest.trim_start_matches([' ', '\t']);
    if value.len() == rest.len() {
        return None;
    }
    let count = value
        .bytes()
        .take_while(|b| credential_byte(*b) || matches!(b, b'.' | b'~' | b'+' | b'/' | b'='))
        .count();
    (count > 0).then_some(text.len() - value.len() + count)
}

fn assignment_len(text: &str) -> Option<usize> {
    let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'));
    let key = quote.and_then(|q| text.strip_prefix(q)).unwrap_or(text);
    let first = *key.as_bytes().first()?;
    if !first.is_ascii_alphabetic() && first != b'_' {
        return None;
    }
    let length = key.bytes().take_while(|b| credential_byte(*b)).count();
    let (key, rest) = key.split_at(length);
    let rest = match quote {
        Some(quote) => rest.strip_prefix(quote)?,
        None => rest,
    };
    let value = rest
        .trim_start_matches([' ', '\t'])
        .strip_prefix(['=', ':'])?
        .trim_start_matches([' ', '\t']);
    if !is_sensitive_key(key) || value.is_empty() || value.starts_with(REDACTED) {
        return None;
    }
    let length = if key.eq_ignore_ascii_case("authorization")
        || key.eq_ignore_ascii_case("proxy-authorization")
    {
        auth_token_len(value, "bearer").or_else(|| auth_token_len(value, "basic"))
    } else {
        None
    };
    let length = length.unwrap_or_else(|| assignment_value_len(value));
    (length > 0).then_some(text.len() - value.len() + length)
}

fn assignment_value_len(text: &str) -> usize {
    if let Some(quote) = text.chars().next().filter(|c| matches!(c, '\'' | '"')) {
        let mut escaped = false;
        for (index, character) in text.char_indices().skip(1) {
            if character == quote && !escaped {
                return index + quote.len_utf8();
            }
            escaped = character == '\\' && !escaped;
        }
        text.len()
    } else {
        text.find(|character: char| {
            character.is_whitespace()
                || matches!(character, '&' | ',' | ';' | '}' | ']' | ')' | '<' | '>')
        })
        .unwrap_or(text.len())
    }
}

fn mask_home(cwd: &mut String) {
    let home = normalize_path("~", &PathInputOptions::default());
    let home = home.trim_end_matches(['/', '\\']);
    let path = cwd.replace('\\', "/");
    let home_path = home.replace('\\', "/");
    let is_separator = |c: char| matches!(c, '/' | '\\');
    let local_prefix = (!home.is_empty())
        .then(|| path.split_at_checked(home_path.len()))
        .flatten()
        .filter(|(prefix, rest)| {
            let matches_home =
                prefix == &home_path || (cfg!(windows) && prefix.eq_ignore_ascii_case(&home_path));
            matches_home && (rest.is_empty() || rest.starts_with(is_separator))
        })
        .map(|(prefix, _)| prefix.len());
    let profile_prefix = profile_home_len(&path);
    if let Some(prefix) = local_prefix.or(profile_prefix) {
        cwd.replace_range(..prefix, "~");
    }
}

fn profile_home_len(path: &str) -> Option<usize> {
    if path == "/root" || path.starts_with("/root/") {
        return Some("/root".len());
    }
    let drive = path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && path.as_bytes().get(1) == Some(&b':');
    let (prefix_len, user_path) = if drive {
        let tail = &path[2..];
        let user_path = strip_ascii_prefix(tail, "/Users/")
            .or_else(|| strip_ascii_prefix(tail, "/Documents and Settings/"))?;
        (path.len() - user_path.len(), user_path)
    } else {
        let user_path = path
            .strip_prefix("/home/")
            .or_else(|| path.strip_prefix("/Users/"))?;
        (path.len() - user_path.len(), user_path)
    };
    let user = user_path.split('/').next()?;
    (!user.is_empty()).then_some(prefix_len + user.len())
}
