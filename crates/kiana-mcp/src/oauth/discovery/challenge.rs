//! Parse OAuth Bearer and DPoP challenges from the `WWW-Authenticate` header.
//!
//! # `parseWwwAuthenticate` 的正则怪癖（§27.5）
//!
//! TS 用 `(?:^|[,\s])NAME=(?:"([^"]*)"|([^\s,]+))`（大小写不敏感）逐字段搜索**原始头字符串**，
//! 本模块逐项复刻，包括看起来像 bug 的行为（**不要**换成 RFC 7235 解析器）：
//! - 名字前必须有行首、逗号或空白 → `xerror="..."` 不匹配 `error`；
//! - `=` 两侧**不能**有空格 → `error = "x"` 解析不出；
//! - 无引号值读到空白/逗号为止 → `error=insufficient_scopeX` 得到 `"insufficient_scopeX"`；
//! - 引号值里的 `=`/`"` 属于值，但**后续字段的搜索仍会扫过引号内部** →
//!   `error_description="bad scope=x"` 之后 `scope` 命中 `x"`；
//! - `scope="a"error="b"` → `scope="a"`、`error` 缺失（`"` 后紧跟 `e` 不构成分隔符）；
//! - `""` → `undefined`（空值不携带信息）；第一个匹配胜出（`scope="a", scope="b"` → `a`）。
//!
//! scheme 判定同样是原文规则：`header.trimStart().split(/\s+/, 1)[0].toLowerCase()`，必须
//! 是 `bearer` 或 `dpop`；`Bearer,error="..."` 的第一个 token 是整个 `bearer,error="..."`，
//! 因此返回空 challenge。
//!
use crate::oauth::types::OAuthChallenge;

use super::js_url;

/// `header.trimStart()`（ECMAScript 的 `WhiteSpace` + `LineTerminator`）。
fn trim_start_js(text: &str) -> &str {
    let start = text
        .char_indices()
        .find(|(_, ch)| !is_js_whitespace(*ch))
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    &text[start..]
}

/// `\s`（JS 正则，不含 `u` 标志）：`[\t\n\v\f\r    -     　﻿]`。
fn is_js_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// 逐字符匹配 TS 的 `[,\s]`。
fn is_field_separator(ch: char) -> bool {
    ch == ',' || is_js_whitespace(ch)
}

/// `field(header, name)`：`(?:^|[,\s])NAME=(?:"([^"]*)"|([^\s,]+))`（大小写不敏感）。
///
/// 返回第 1 组（引号内）或第 2 组（无引号 token）；`""` → `None`（与 TS 的
/// `match?.[1] || match?.[2] || undefined` 一致：空串落到下一项，最终 `undefined`）。
///
/// **只认第一个匹配位置**：正则引擎在该位置匹配成功（哪怕第 1 组为空）后就不再向后搜索，
/// 因此 `error="" scope, error=x` 的 `error` 是 `undefined` 而不是后面那个 `x`。
pub fn field(header: &str, name: &str) -> Option<String> {
    // `name` 是内部常量（`resource_metadata`/`scope`/`error`/`error_description`），但 TS 把它
    // 插进 `new RegExp` 的源码里，正则元字符会被解释。这里保持同样语义。
    let name_chars: Vec<char> = name.chars().collect();
    let haystack: Vec<char> = header.chars().collect();
    for start in 0..haystack.len() {
        if let Some(value) = match_at(&haystack, start, &name_chars) {
            return value;
        }
    }
    None
}

/// 尝试在 `haystack[at..]` 匹配 `(?:^|[,\s])NAME=(?:"([^"]*)"|([^\s,]+))`。
///
/// 返回 `None` 表示该位置不匹配；`Some(value)` 表示匹配成功（`value` 即 `field` 的返回值，
/// 带引号的空值是 `Some(None)`）。
fn match_at(haystack: &[char], at: usize, name: &[char]) -> Option<Option<String>> {
    let mut cursor = at;
    // `(?:^|[,\s])`
    if at != 0 {
        let previous = haystack[at - 1];
        if !is_field_separator(previous) {
            return None;
        }
    }
    // NAME（大小写不敏感）
    for letter in name {
        let candidate = haystack.get(cursor)?;
        if !chars_equal_ignore_case(*candidate, *letter) {
            return None;
        }
        cursor += 1;
    }
    // `=`
    if *haystack.get(cursor)? != '=' {
        return None;
    }
    cursor += 1;
    // `"([^"]*)"`：先试带引号的分支（`""` 匹配成功但值是空串 → `undefined`）。
    if haystack.get(cursor) == Some(&'"')
        && let Some(close) = haystack[cursor + 1..].iter().position(|ch| *ch == '"')
    {
        let value: String = haystack[cursor + 1..cursor + 1 + close].iter().collect();
        // `match?.[1] || match?.[2] || undefined`：空串 → 第 2 组不存在 → None。
        return Some((!value.is_empty()).then_some(value));
    }
    // `([^\s,]+)`：没有闭合引号时正则回溯到这个分支，从开引号处开始吃 token
    // （实测 TS：`error="abc` → `"abc`、`error="a b` → `"a`、`error="` → `"`）。
    let value_start = cursor;
    let mut end = value_start;
    while let Some(ch) = haystack.get(end) {
        // `\s` 的集合见 `is_js_whitespace`（`\u{85}` NEL 在 JS 正则里**不是** `\s`）。
        if is_js_whitespace(*ch) || *ch == ',' {
            break;
        }
        end += 1;
    }
    if end == value_start {
        return None;
    }
    Some(Some(haystack[value_start..end].iter().collect()))
}

/// JS 正则 `/i` **不带 `u` 标志**时的 canonicalize（ECMA-262 `Canonicalize`）。
///
/// 规则（逐字）：`ch.toUpperCase()` 必须是**单个 code unit**，否则原样返回；再若
/// `ch` 的 code unit ≥ 128 而大写结果的 code unit < 128，也原样返回（因此 `ſ`~`s`、
/// `K`(U+212A)~`k` **不**成立 —— V8 实测如此）。
fn canonicalize(ch: char) -> char {
    let upper: Vec<char> = ch.to_uppercase().collect();
    if upper.len() != 1 {
        return ch;
    }
    let upper = upper[0];
    if (ch as u32) >= 128 && (upper as u32) < 128 {
        return ch;
    }
    upper
}

/// `/i` 下的字符相等：两侧各自 canonicalize 后比较。
fn chars_equal_ignore_case(a: char, b: char) -> bool {
    a == b || canonicalize(a) == canonicalize(b)
}

/// `parseWwwAuthenticate(header)`。
///
/// 返回的结构**总有**四个键（`None` 即 TS 的 `undefined`，`JSON.stringify` 会省略）。
/// `null`/空串 → 空 challenge。
pub fn parse_www_authenticate(header: Option<&str>) -> OAuthChallenge {
    let Some(header) = header.filter(|text| !text.is_empty()) else {
        return OAuthChallenge::default();
    };
    // 空串与缺失都归一成空 challenge；接着先判定 scheme，只有 bearer/dpop 才继续解析参数，
    // 因此 `Basic realm="x"` 这类挑战连 `scope` 都不会被扫描。
    // `header.trimStart().split(/\s+/, 1)[0]?.toLowerCase()`
    let trimmed = trim_start_js(header);
    let scheme: String = trimmed
        .split(is_js_whitespace)
        .next()
        .unwrap_or("")
        .to_lowercase();
    if scheme != "bearer" && scheme != "dpop" {
        return OAuthChallenge::default();
    }
    // 四个字段各自在**原始** header 上独立搜索（见 [`field`]），不做 token 切分；
    // `resource_metadata` 的 URL 解析失败只丢弃该字段，不影响其余三个。
    let resource_metadata = field(header, "resource_metadata");
    let mut resource_metadata_url = None;
    if let Some(resource_metadata) = resource_metadata {
        // `new URL(...)` 失败被吞掉（`try {} catch {}`）。
        resource_metadata_url = js_url::parse(&resource_metadata).ok();
    }
    OAuthChallenge {
        resource_metadata_url,
        scope: field(header, "scope"),
        error: field(header, "error"),
        error_description: field(header, "error_description"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    /// §27.5 的向量（本机 Node 26 实测，见 `tests/fixtures/oauth_www_authenticate_golden.json`）。
    #[test]
    fn www_authenticate_vectors_match_the_ts_implementation() {
        let challenge = parse_www_authenticate(Some(
            "Bearer resource_metadata=\"https://auth.example/.well-known/oauth-protected-resource\", \
             scope=\"repo read\"",
        ));
        assert_eq!(
            challenge.resource_metadata_url.as_ref().map(Url::as_str),
            Some("https://auth.example/.well-known/oauth-protected-resource")
        );
        assert_eq!(challenge.scope.as_deref(), Some("repo read"));
        assert!(challenge.error.is_none());
        assert!(challenge.error_description.is_none());

        let challenge = parse_www_authenticate(Some(
            "Bearer error=\"insufficient_scope\", scope=\"repo admin\", error_description=\"need admin\"",
        ));
        assert_eq!(challenge.scope.as_deref(), Some("repo admin"));
        assert_eq!(challenge.error.as_deref(), Some("insufficient_scope"));
        assert_eq!(challenge.error_description.as_deref(), Some("need admin"));

        // scheme 不是 bearer/dpop → 空对象。
        assert_eq!(
            parse_www_authenticate(Some("Basic realm=\"x\"")),
            OAuthChallenge::default()
        );
        assert_eq!(
            parse_www_authenticate(Some("Bearer,error=\"insufficient_scope\"")),
            OAuthChallenge::default()
        );
        assert_eq!(
            parse_www_authenticate(Some("xerror=\"insufficient_scope\"")),
            OAuthChallenge::default()
        );

        // 空值视为缺省；解析失败的 URL 被吞掉。
        let challenge = parse_www_authenticate(Some("Bearer scope=\"\""));
        assert!(challenge.scope.is_none());
        let challenge = parse_www_authenticate(Some("dpop resource_metadata=\"not a url\""));
        assert!(challenge.resource_metadata_url.is_none());
        assert!(challenge.scope.is_none());

        // 无引号值可解析；`=` 两侧不能有空格；无尾边界检查。
        let challenge = parse_www_authenticate(Some("bearer error=insufficient_scope"));
        assert_eq!(challenge.error.as_deref(), Some("insufficient_scope"));
        let challenge = parse_www_authenticate(Some("Bearer error = \"insufficient_scope\""));
        assert!(challenge.error.is_none());
        let challenge = parse_www_authenticate(Some("Bearer error=insufficient_scopeX"));
        assert_eq!(challenge.error.as_deref(), Some("insufficient_scopeX"));

        // 后续字段搜索会扫过引号内部。
        let challenge = parse_www_authenticate(Some("Bearer error_description=\"bad scope=x\""));
        assert_eq!(challenge.error_description.as_deref(), Some("bad scope=x"));
        assert_eq!(challenge.scope.as_deref(), Some("x\""));
        // `"` 后紧跟字母不构成分隔符。
        let challenge = parse_www_authenticate(Some("Bearer scope=\"a\"error=\"b\""));
        assert_eq!(challenge.scope.as_deref(), Some("a"));
        assert!(challenge.error.is_none());

        // 大小写不敏感；首尾空白；制表符分隔。
        let challenge = parse_www_authenticate(Some("BEARER SCOPE=\"a b\""));
        assert_eq!(challenge.scope.as_deref(), Some("a b"));
        let challenge = parse_www_authenticate(Some("   Bearer error=\"x\""));
        assert_eq!(challenge.error.as_deref(), Some("x"));
        let challenge = parse_www_authenticate(Some("Bearer\t error=\"x\""));
        assert_eq!(challenge.error.as_deref(), Some("x"));

        // 第一个匹配胜出。
        let challenge = parse_www_authenticate(Some("Bearer scope=\"repo read\", scope=\"other\""));
        assert_eq!(challenge.scope.as_deref(), Some("repo read"));
        // 名字前必须是行首/逗号/空白。
        let challenge = parse_www_authenticate(Some(
            "Bearer Xresource_metadata=\"https://evil\" resource_metadata=\"https://ok.example/meta\"",
        ));
        assert_eq!(
            challenge.resource_metadata_url.as_ref().map(Url::as_str),
            Some("https://ok.example/meta")
        );
    }

    #[test]
    fn www_authenticate_handles_null_and_empty_headers() {
        assert_eq!(parse_www_authenticate(None), OAuthChallenge::default());
        assert_eq!(parse_www_authenticate(Some("")), OAuthChallenge::default());
        // 只有 scheme、没有参数。
        let challenge = parse_www_authenticate(Some("Bearer"));
        assert_eq!(challenge, OAuthChallenge::default());
    }

    #[test]
    fn field_returns_none_for_empty_quoted_values() {
        assert_eq!(field("error=\"\"", "error"), None);
        assert_eq!(field("error=\"\"", "error"), None::<String>);
        assert_eq!(field("error", "error"), None);
        assert_eq!(field("error =x", "error"), None);
        assert_eq!(field(",error=x", "error"), Some("x".to_owned()));
        assert_eq!(field("x=1 error=x", "error"), Some("x".to_owned()));
    }
}
