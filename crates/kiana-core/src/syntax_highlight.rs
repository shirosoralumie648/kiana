//! 将 syntect 的语法作用域映射到现有终端主题，并保留高亮 HTML 的渲染接口。

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, OnceLock};

use regex::Regex;
use syntect::parsing::{
    ParseState, Scope, ScopeStack, ScopeStackOp, SyntaxDefinition, SyntaxReference, SyntaxSet,
};

use crate::html::{DecodedHtmlEntity, decode_html_entity_at};

/// 将一行中的非空文本片段转换为主题输出（通常为带 ANSI 样式的文本）。
pub type HighlightFormatter = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// 以兼容的语义作用域为键，例如 `keyword`、`string`、`meta` 与 `default`。
pub type HighlightTheme = HashMap<String, HighlightFormatter>;

#[derive(Clone, Default)]
pub struct HighlightOptions {
    /// 显式语言名或别名，不区分大小写。省略或传入空字符串时尝试自动检测。
    pub language: Option<String>,
    /// 允许语法定义标记为 `invalid.illegal` 的片段，其余正常高亮。
    pub ignore_illegals: bool,
    /// 自动检测的候选语言子集。未知语言将被忽略。
    pub language_subset: Option<Vec<String>>,
    /// 语义作用域对应的格式化器。空表直接返回原文。
    pub theme: HighlightTheme,
}

const SPAN_CLOSE: &str = "</span>";
const HIGHLIGHT_CLASS_PREFIX: &str = "hljs-";

/// 自动检测优先尝试的常用语言。
pub const EAGER_LANGUAGES: &[&str] = &[
    "python",
    "java",
    "go",
    "javascript",
    "json",
    "cpp",
    "typescript",
    "php",
    "ruby",
    "c",
    "csharp",
    "nix",
    "bash",
    "rust",
    "scala",
    "kotlin",
    "swift",
    "dart",
    "groovy",
    "perl",
    "lua",
];

/// TS: `eagerLanguages` 的 Rust 访问入口（21 种，顺序固定）。
pub fn eager_languages() -> &'static [&'static str] {
    EAGER_LANGUAGES
}

const JS_WS: &str = "[\t\n\u{0B}\u{0C}\r \u{00A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";

fn class_attr_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(&format!(
            r#"{JS_WS}class{JS_WS}*={JS_WS}*(?:"([^"]*)"|'([^']*)')"#
        ))
        .expect("class attribute regex")
    })
}

fn class_split_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(&format!("{JS_WS}+")).expect("class split regex"))
}

fn get_scope_from_span_tag(tag: &str) -> Option<String> {
    let caps = class_attr_regex().captures(tag)?;
    let class_value = match (caps.get(1), caps.get(2)) {
        (Some(first), _) => first.as_str(),
        (None, Some(second)) => second.as_str(),
        (None, None) => return None,
    };
    if class_value.is_empty() {
        return None;
    }
    for class_name in class_split_regex().split(class_value) {
        if let Some(scope) = class_name.strip_prefix(HIGHLIGHT_CLASS_PREFIX) {
            return Some(scope.to_string());
        }
    }
    None
}

fn get_scope_formatter(scope: &str, theme: &HighlightTheme) -> Option<HighlightFormatter> {
    if let Some(formatter) = theme.get(scope) {
        return Some(formatter.clone());
    }
    if let Some(dot_index) = scope.find('.')
        && let Some(formatter) = theme.get(&scope[..dot_index])
    {
        return Some(formatter.clone());
    }
    if let Some(dash_index) = scope.find('-')
        && let Some(formatter) = theme.get(&scope[..dash_index])
    {
        return Some(formatter.clone());
    }
    None
}

fn get_active_formatter(
    scopes: &[Option<String>],
    theme: &HighlightTheme,
) -> Option<HighlightFormatter> {
    for scope in scopes.iter().rev() {
        let Some(scope) = scope.as_deref() else {
            continue;
        };
        if scope.is_empty() {
            continue;
        }
        if let Some(formatter) = get_scope_formatter(scope, theme) {
            return Some(formatter);
        }
    }
    theme.get("default").cloned()
}

fn is_span_open_tag_start(html: &str, index: usize) -> bool {
    let rest = &html[index..];
    if !rest.starts_with("<span") {
        return false;
    }
    matches!(
        rest.as_bytes().get("<span".len()),
        Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')
    )
}

fn flush_text(
    output: &mut String,
    text_buffer: &mut String,
    scopes: &[Option<String>],
    theme: &HighlightTheme,
) {
    if text_buffer.is_empty() {
        return;
    }
    match get_active_formatter(scopes, theme) {
        Some(formatter) => {
            let mut first = true;
            for line in text_buffer.split('\n') {
                if !first {
                    output.push('\n');
                }
                first = false;
                if !line.is_empty() {
                    output.push_str(&formatter(line));
                }
            }
        }
        None => output.push_str(text_buffer),
    }
    text_buffer.clear();
}

// 实体最长 17 个 UTF-16 码元，只截取该窗口以保持线性扫描。
fn decode_entity_window(html: &str, byte_index: usize) -> Option<DecodedHtmlEntity> {
    let mut units = 0usize;
    let mut end = byte_index;
    for ch in html[byte_index..].chars() {
        if units >= 17 {
            break;
        }
        units += ch.len_utf16();
        end += ch.len_utf8();
    }
    decode_html_entity_at(&html[byte_index..end], 0)
}

/// 将兼容的 hljs span 标记与 HTML 实体渲染为主题文本。
pub fn render_highlighted_html(html: &str, theme: &HighlightTheme) -> String {
    let mut output = String::new();
    let mut text_buffer = String::new();
    let mut scopes: Vec<Option<String>> = Vec::new();
    let mut index = 0usize;

    while index < html.len() {
        if is_span_open_tag_start(html, index)
            && let Some(offset) = html[index + "<span".len()..].find('>')
        {
            let tag_end_index = index + "<span".len() + offset;
            flush_text(&mut output, &mut text_buffer, &scopes, theme);
            let tag = &html[index..=tag_end_index];
            let scope = get_scope_from_span_tag(tag);
            scopes.push(scope);
            index = tag_end_index + 1;
            continue;
        }

        if html[index..].starts_with(SPAN_CLOSE) {
            flush_text(&mut output, &mut text_buffer, &scopes, theme);
            scopes.pop();
            index += SPAN_CLOSE.len();
            continue;
        }

        if html.as_bytes()[index] == b'&'
            && let Some(decoded) = decode_entity_window(html, index)
        {
            text_buffer.push_str(&decoded.text);
            let mut consumed_bytes = 0usize;
            let mut consumed_units = 0usize;
            for ch in html[index..].chars() {
                if consumed_units >= decoded.length {
                    break;
                }
                consumed_units += ch.len_utf16();
                consumed_bytes += ch.len_utf8();
            }
            index += consumed_bytes;
            continue;
        }

        let ch = html[index..]
            .chars()
            .next()
            .expect("index is on a char boundary");
        text_buffer.push(ch);
        index += ch.len_utf8();
    }

    flush_text(&mut output, &mut text_buffer, &scopes, theme);
    output
}

const MAX_BYTES: usize = 512 * 1024;
const MAX_LINES: usize = 10_000;
const MAX_LINE_BYTES: usize = 4 * 1024;
const MAX_SCOPE_DEPTH: usize = 128;
const AUTO_SAMPLE_BYTES: usize = 8 * 1024;

const SUPPLEMENTAL_SYNTAXES: &[&str] = &[
    include_str!("syntaxes/C-like.sublime-syntax"),
    include_str!("syntaxes/TypeScript.sublime-syntax"),
    include_str!("syntaxes/TOML.sublime-syntax"),
    include_str!("syntaxes/Nix.sublime-syntax"),
    include_str!("syntaxes/Kotlin.sublime-syntax"),
    include_str!("syntaxes/Swift.sublime-syntax"),
    include_str!("syntaxes/Dart.sublime-syntax"),
];

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(|| {
    let mut builder = SyntaxSet::load_defaults_newlines().into_builder();
    for source in SUPPLEMENTAL_SYNTAXES {
        builder.add(SyntaxDefinition::load_from_str(source, true, None).expect("bundled syntax"));
    }
    builder.build()
});

/// 预加载语法库供稍后的高亮请求使用。
pub async fn load_all_highlight_languages() {
    LazyLock::force(&SYNTAXES);
}

/// 查询是否有可用的语法定义。语法库也能在首次调用时按需初始化。
pub fn supports_language(name: &str) -> bool {
    syntax_for(name).is_some()
}

fn syntax_for(name: &str) -> Option<&'static SyntaxReference> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let alias = match name.to_ascii_lowercase().as_str() {
        "csharp" => "C#",
        "javascript" | "node" | "ecmascript" | "mjs" | "cjs" | "jsx" => "JavaScript",
        "plain" | "plaintext" | "text" => "Plain Text",
        "shell" | "shellscript" => "bash",
        _ => name,
    };
    SYNTAXES
        .find_syntax_by_token(alias)
        .filter(|syntax| !syntax.hidden)
}

type ThemeKeys = &'static [&'static str];
const REGEXP: ThemeKeys = &["regexp", "string"];
const DOCSTRING: ThemeKeys = &["string", "comment"];
const ATTRIBUTE: ThemeKeys = &["attr", "attribute", "variable"];
const ADDITION: ThemeKeys = &["addition"];
const DELETION: ThemeKeys = &["deletion"];
const ILLEGAL: ThemeKeys = &["invalid"];
const RUST_STORAGE: ThemeKeys = &["storage.type.rust"];

fn scope_keys(scope: Scope) -> ThemeKeys {
    let name = scope.build_string();
    let mut parts = name.split('.');
    match (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    ) {
        ("invalid", "illegal") => ILLEGAL,
        ("comment", "block") if name == "comment.block.documentation.python" => DOCSTRING,
        ("comment", _) => &["comment"],
        ("string", "regexp") => REGEXP,
        ("string", _) => &["string"],
        ("keyword", "operator") => &["operator"],
        ("keyword", _) | ("storage", "modifier") => &["keyword"],
        ("storage", "type") if name == "storage.type.rust" => RUST_STORAGE,
        ("storage", "type") if name.starts_with("storage.type.primitive") => &["type", "built_in"],
        ("storage", "type") => &["keyword"],
        ("constant", "numeric") => &["number"],
        ("constant", "language" | "other") | ("support", "constant") => &["literal"],
        ("entity", "name") if name.starts_with("entity.name.tag.yaml") => ATTRIBUTE,
        ("entity", "name") if name.starts_with("entity.name.tag.") => &["name", "tag"],
        ("entity", "name") if name.starts_with("entity.name.section") => &["section", "title"],
        ("entity", "name") if name.starts_with("entity.name.type") => &["type", "class", "title"],
        ("entity", "name") => &["title", "function"],
        ("entity", "other") if name.starts_with("entity.other.attribute-name") => ATTRIBUTE,
        ("support", "type") => &["type", "built_in"],
        ("support", "function" | "class") => &["built_in"],
        ("variable", "parameter") | ("meta", "function")
            if name.contains(".parameters") || name.starts_with("variable.parameter") =>
        {
            &["params", "variable"]
        }
        ("variable", "annotation") | ("meta", "annotation" | "preprocessor") => &["meta"],
        ("variable", _) => &["variable"],
        ("meta", "structure") if name.starts_with("meta.structure.dictionary.key.") => ATTRIBUTE,
        ("meta", "interpolation" | "embedded") if name.contains("interpolation") => &["subst"],
        ("meta", "diff") if name.starts_with("meta.diff.range.") => &["meta"],
        ("markup", "inserted") => ADDITION,
        ("markup", "deleted") => DELETION,
        ("markup", "bold") => &["strong"],
        ("markup", "italic") => &["emphasis"],
        ("markup", "heading") => &["section", "title"],
        ("markup", "underline") if name.contains(".link") => &["link"],
        ("markup", "raw") => &["code", "string"],
        ("punctuation", "definition") if name.starts_with("punctuation.definition.tag.") => {
            &["tag", "punctuation"]
        }
        ("punctuation", _) => &["punctuation"],
        _ => &[],
    }
}

fn key_priority(keys: ThemeKeys) -> u8 {
    match keys.first() {
        Some(&"invalid") => 4,
        Some(&("regexp" | "addition" | "deletion")) => 3,
        Some(&"attr") => 2,
        // Let delimiters inherit a containing string, comment or markup style.
        Some(&"punctuation") => 0,
        _ => 1,
    }
}

fn token_keys(text: &str, stack: &ScopeStack, cache: &mut HashMap<Scope, ThemeKeys>) -> ThemeKeys {
    let mut best = &[][..];
    for &scope in stack.scopes.iter().rev() {
        let keys = *cache.entry(scope).or_insert_with(|| scope_keys(scope));
        if !keys.is_empty() && (best.is_empty() || key_priority(keys) > key_priority(best)) {
            best = keys;
        }
    }
    if best == RUST_STORAGE {
        return match text {
            "const" | "static" | "let" | "mut" | "extern" => &["keyword"],
            _ => &["built_in", "type"],
        };
    }
    best
}

fn parse_tokens(
    code: &str,
    syntax: &SyntaxReference,
    ignore_illegals: bool,
    cache: &mut HashMap<Scope, ThemeKeys>,
    mut token: impl FnMut(Range<usize>, ThemeKeys),
) -> Option<()> {
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut offset = 0;
    for raw in code.split_inclusive('\n') {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let ops = state.parse_line(raw, &SYNTAXES).ok()?;
        let mut start = 0;
        for (end, op) in ops
            .into_iter()
            .chain(std::iter::once((line.len(), ScopeStackOp::Noop)))
        {
            let end = end.min(line.len());
            if start < end {
                let keys = token_keys(line.get(start..end)?, &stack, cache);
                if keys == ILLEGAL && !ignore_illegals {
                    return None;
                }
                token(offset + start..offset + end, keys);
            }
            stack.apply(&op).ok()?;
            if stack.scopes.len() > MAX_SCOPE_DEPTH {
                return None;
            }
            start = end;
        }
        offset += raw.len();
    }
    Some(())
}

fn fits_highlight_budget(code: &str) -> bool {
    code.len() <= MAX_BYTES
        && code
            .split('\n')
            .enumerate()
            .all(|(index, line)| index < MAX_LINES && line.len() <= MAX_LINE_BYTES)
}

fn auto_syntax(
    code: &str,
    subset: Option<&[String]>,
    cache: &mut HashMap<Scope, ThemeKeys>,
) -> Option<&'static SyntaxReference> {
    if subset.is_none()
        && let Some(first_line) = code.lines().next()
        && let Some(syntax) = SYNTAXES.find_syntax_by_first_line(first_line)
    {
        return Some(syntax);
    }
    let sample = code.get(..code.floor_char_boundary(AUTO_SAMPLE_BYTES.min(code.len())))?;
    let sample = if sample.len() < code.len() {
        sample
            .rsplit_once('\n')
            .map_or(sample, |(prefix, _)| prefix)
    } else {
        sample
    };
    let names: Box<dyn Iterator<Item = &str>> = match subset {
        Some(names) => Box::new(names.iter().map(String::as_str)),
        None => Box::new(EAGER_LANGUAGES.iter().copied()),
    };
    names
        .filter_map(syntax_for)
        .filter(|syntax| syntax.name != "Plain Text")
        .take(32)
        .filter_map(|syntax| {
            let mut score = 0;
            parse_tokens(sample, syntax, false, cache, |_, keys| {
                score += match keys.first() {
                    Some(&("keyword" | "addition" | "deletion")) => 3,
                    Some(&("number" | "string" | "literal" | "meta" | "title")) => 1,
                    _ => 0,
                };
            })?;
            (score > 0).then_some((score, syntax))
        })
        .reduce(|best, next| if next.0 > best.0 { next } else { best })
        .map(|(_, syntax)| syntax)
}

fn render_plain(code: &str, theme: &HighlightTheme) -> String {
    let Some(format) = theme.get("default") else {
        return code.to_owned();
    };
    code.split('\n')
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format(line)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 高亮时保留输入字节和换行。过大的输入或未能解析的语法按纯文本格式化。
pub fn highlight(code: &str, options: &HighlightOptions) -> String {
    if options.theme.is_empty() || !fits_highlight_budget(code) {
        return render_plain(code, &options.theme);
    }
    let mut cache = HashMap::new();
    let syntax = match options.language.as_deref().filter(|name| !name.is_empty()) {
        Some(name) => syntax_for(name),
        None => auto_syntax(code, options.language_subset.as_deref(), &mut cache),
    };
    let Some(syntax) = syntax.filter(|syntax| syntax.name != "Plain Text") else {
        return render_plain(code, &options.theme);
    };
    let mut spans: Vec<(Range<usize>, Option<&HighlightFormatter>)> = Vec::new();
    let default = options.theme.get("default");
    let parsed = parse_tokens(
        code,
        syntax,
        options.ignore_illegals,
        &mut cache,
        |range, keys| {
            let formatter = keys
                .iter()
                .find_map(|key| options.theme.get(*key))
                .or(default);
            if let Some((previous, previous_formatter)) = spans.last_mut()
                && previous.end == range.start
                && previous_formatter.map(|f| Arc::as_ptr(f).cast::<()>())
                    == formatter.map(|f| Arc::as_ptr(f).cast::<()>())
            {
                previous.end = range.end;
            } else {
                spans.push((range, formatter));
            }
        },
    );
    if parsed.is_none() {
        return render_plain(code, &options.theme);
    }
    let mut output = String::with_capacity(code.len());
    let mut end = 0;
    for (range, formatter) in spans {
        output.push_str(&code[end..range.start]);
        end = range.end;
        if let Some(formatter) = formatter {
            output.push_str(&formatter(&code[range]));
        } else {
            output.push_str(&code[range]);
        }
    }
    output.push_str(&code[end..]);
    output
}
