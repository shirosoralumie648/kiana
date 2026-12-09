//! 服务端和客户端可共用的遥测导出策略。调用方传入已解析的档位和可信的临时访客状态。

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::{Map, Value};

pub(crate) const REDACTED: &str = "[REDACTED]";
const LOCAL_PATH: &str = "<local-path>";
const MAX_DETAIL_DEPTH: usize = 8;

/// 由低到高的遥测隐私档位。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PrivacyTier {
    Off,
    #[default]
    Essential,
    Diagnostics,
    Full,
}

/// 分别控制产品指标、崩溃诊断、用量计费和代理审计。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelemetryPipeline {
    ProductMetrics,
    CrashDiagnostics,
    UsageBilling,
    AgentAudit,
}

impl TelemetryPipeline {
    /// 云端事件 `pipeline` 字段的值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProductMetrics => "product_metrics",
            Self::CrashDiagnostics => "crash_diagnostics",
            Self::UsageBilling => "usage_billing",
            Self::AgentAudit => "agent_audit",
        }
    }
}

/// 管道的档位准入规则。实际导出还需应用访客门禁和字段脱敏。
pub const fn is_pipeline_enabled(tier: PrivacyTier, pipeline: TelemetryPipeline) -> bool {
    match tier {
        PrivacyTier::Off => false,
        PrivacyTier::Essential => matches!(
            pipeline,
            TelemetryPipeline::CrashDiagnostics | TelemetryPipeline::UsageBilling
        ),
        PrivacyTier::Diagnostics => !matches!(pipeline, TelemetryPipeline::AgentAudit),
        PrivacyTier::Full => true,
    }
}

/// 导出前的原始事件。计费管道由调用方提供已经聚合的 token 计数。
pub struct TelemetryRecord {
    pub pipeline: TelemetryPipeline,
    pub name: String,
    pub properties: Map<String, Value>,
}

/// 通过准入和脱敏后的事件。只读访问避免在导出前把原始内容写回事件。
#[derive(Debug, Clone, PartialEq)]
pub struct SanitizedRecord(Value);

impl SanitizedRecord {
    pub fn as_value(&self) -> &Value {
        &self.0
    }

    /// 使用仓库的 JS 兼容键序、数字和字符串编码。
    pub fn to_json(&self) -> String {
        kiana_json::js_object::stringify(&self.0)
    }
}

pub struct PrivacyRedactor;

impl PrivacyRedactor {
    /// 临时访客一律按 `Off` 处理。Essential 和用量计费仅导出安全的汇总字段。
    pub fn prepare_for_export(
        tier: PrivacyTier,
        record: &TelemetryRecord,
        is_ephemeral_guest: bool,
    ) -> Option<SanitizedRecord> {
        if is_ephemeral_guest || !is_pipeline_enabled(tier, record.pipeline) {
            return None;
        }

        let pipeline = record.pipeline.as_str();
        let summary =
            tier == PrivacyTier::Essential || record.pipeline == TelemetryPipeline::UsageBilling;
        let (name, properties) = if summary {
            // 汇总事件的名称来自管道，避免把自由文本当作汇总标签导出。
            (pipeline.to_owned(), summarize(&record.properties))
        } else {
            (
                redact_text(&record.name),
                redact_properties(&record.properties, 0),
            )
        };
        Some(SanitizedRecord(Value::Object(Map::from_iter([
            ("pipeline".into(), Value::from(pipeline)),
            ("name".into(), Value::from(name)),
            ("properties".into(), Value::Object(properties)),
        ]))))
    }
}

fn summarize(properties: &Map<String, Value>) -> Map<String, Value> {
    const COUNTS: &[&str] = &[
        "inputTokens",
        "outputTokens",
        "promptTokens",
        "completionTokens",
        "cachedTokens",
        "totalTokens",
    ];
    let labels = ["errorCode", "version", "platform"]
        .into_iter()
        .filter_map(|key| {
            let input = properties.get(key)?;
            let value = match input {
                Value::String(text)
                    if !text.is_empty()
                        && text.len() <= 40
                        && text
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)) =>
                {
                    Value::String(redact_text(text))
                }
                Value::Number(number) if key == "errorCode" && number.is_i64() => input.clone(),
                _ => return None,
            };
            Some((key.to_owned(), value))
        });
    let counts = COUNTS.iter().filter_map(|&key| {
        let value = properties.get(key)?.as_u64()?;
        Some((key.to_owned(), Value::from(value)))
    });
    labels.chain(counts).collect()
}

fn redact_properties(properties: &Map<String, Value>, depth: usize) -> Map<String, Value> {
    properties
        .iter()
        .map(|(key, value)| {
            let value = if is_sensitive_key(key) {
                Value::from(REDACTED)
            } else {
                redact_value(value, depth + 1)
            };
            (redact_text(key), value)
        })
        .collect()
}

fn redact_value(value: &Value, depth: usize) -> Value {
    match value {
        Value::String(text) => Value::String(redact_text(text)),
        Value::Array(_) | Value::Object(_) if depth >= MAX_DETAIL_DEPTH => Value::Null,
        Value::Array(values) => {
            if let [Value::String(key), _] = values.as_slice()
                && is_sensitive_key(key)
            {
                return Value::Array(vec![Value::String(redact_text(key)), Value::from(REDACTED)]);
            }
            Value::Array(
                values
                    .iter()
                    .map(|item| redact_value(item, depth + 1))
                    .collect(),
            )
        }
        Value::Object(properties) => Value::Object(redact_properties(properties, depth)),
        _ => value.clone(),
    }
}

pub(crate) fn is_sensitive_key(key: &str) -> bool {
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:^(?:x?auth|tokens?|secrets?)$|",
            r"(?:authorization|(?:set)?cookies?|(?:api|access|secret|private|ssh|signing|encryption)keys?|",
            r"(?:access|api|auth|bearer|csrf|device|github|oauth|refresh|session)tokens?|",
            r"(?:client|webhook|signing|session)secrets?|pass(?:word|wd|phrase)|credentials?)$)"
        ))
        .expect("valid sensitive key pattern")
    });
    let normalized: String = key
        .bytes()
        .filter(u8::is_ascii_alphabetic)
        .map(|byte| char::from(byte.to_ascii_lowercase()))
        .collect();
    KEY.is_match(&normalized)
        || key.split(['.', ':', '/']).any(|part| {
            ["auth", "token", "secret", "password", "authorization"]
                .iter()
                .any(|candidate| part.eq_ignore_ascii_case(candidate))
        })
}

fn redact_text(text: &str) -> String {
    redact_export_text(text, true).into_owned()
}

pub(crate) fn scrub_text(text: &mut String, scrub_paths: bool) {
    if let std::borrow::Cow::Owned(redacted) = redact_export_text(text, scrub_paths) {
        *text = redacted;
    }
}

fn redact_export_text(text: &str, scrub_paths: bool) -> std::borrow::Cow<'_, str> {
    static URL_CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/?#@<>"']*:[^\s/?#@<>"']*@"#)
            .expect("valid credential URL pattern")
    });
    static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
        // A quoted credential may be incomplete in a bounded error preview.
        Regex::new(concat!(
            r#"(?ix)(?-u:\b)(?:"#,
            r"(?P<label>(?:[\w-]+[-_])?api[-_\x20]?key|(?:proxy[-_\x20]?)?authorization|",
            r"(?:(?:access|api|auth|bearer|csrf|device|github|oauth|refresh|session)[-_\x20]?)?token|",
            r"(?:(?:client|webhook|signing|session)[-_\x20]?)?secret|",
            r"(?:access|secret|private|ssh|signing|encryption)[-_\x20]?key|",
            r"(?:set[-_\x20]?)?cookie|pass(?:word|wd|phrase)|credentials?)",
            r#"(?P<separator>["']?\s*[:=]\s*)"#,
            r#"(?:(?:bearer|basic)\s+)?(?:"(?:\\.|[^"\\\r\n])*(?:"|\\?\z)|'(?:\\.|[^'\\\r\n])*(?:'|\\?\z)|<local-path>|[^\s,;{}\[\]"'<>]+)"#,
            r#"|(?P<scheme>bearer|basic)\s+(?:"(?:\\.|[^"\\\r\n])*(?:"|\\?\z)|'(?:\\.|[^'\\\r\n])*(?:'|\\?\z)|<local-path>|[^\s,;{}\[\]"'<>]+)"#,
            r"|sk[-_][a-z0-9_-]+|rk[-_][a-z0-9_-]{8,}|gh[opusr]_[a-z0-9_-]+|github_pat_[a-z0-9_-]+",
            r"|xox[baprs]-[a-z0-9_-]{8,}|aiza[a-z0-9_-]{20,}|(?:akia|asia)[a-z0-9]{8,}",
            r"|eyj[a-z0-9_-]{8,}(?:\.[a-z0-9_-]+){0,2})"
        ))
        .expect("valid credential pattern")
    });
    let urls = URL_CREDENTIAL.replace_all(text, "${1}[REDACTED]@");
    let credentials = CREDENTIAL.replace_all(&urls, |captures: &Captures<'_>| {
        if let Some(label) = captures.name("label") {
            format!(
                "{}{sep}{REDACTED}",
                label.as_str(),
                sep = &captures["separator"]
            )
        } else if let Some(scheme) = captures.name("scheme") {
            format!("{} {REDACTED}", scheme.as_str())
        } else {
            REDACTED.to_owned()
        }
    });
    if scrub_paths && let Some(paths_redacted) = redact_paths(&credentials) {
        return std::borrow::Cow::Owned(paths_redacted);
    }
    match credentials {
        std::borrow::Cow::Owned(credentials) => std::borrow::Cow::Owned(credentials),
        std::borrow::Cow::Borrowed(_) => urls,
    }
}

fn redact_paths(text: &str) -> Option<String> {
    static PATH_ROOT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)(?-u:\b)(?:file://|file%3a%2f%2f|[a-z](?::[\\/]|%3a(?:%2f|%5c)))",
            r"|\\\\[?.]\\(?:[a-z]:[\\/]|unc[\\/])|\\\\|%5c%5c|//?|%2f"
        ))
        .expect("valid path root pattern")
    });
    let mut result = String::new();
    let mut copied_until = 0;
    for root in PATH_ROOT.find_iter(text) {
        let start = root.start();
        if start < copied_until {
            continue;
        }
        let previous = text[..start].chars().next_back();
        if let Some(previous) = previous
            && ((!previous.is_whitespace() && !"=([{,;:>\"'`（【｛，；：。！“‘".contains(previous))
                || (previous == ':' && root.as_str() == "//"))
        {
            // “//” 紧跟冒号时属于 URL 方案，file:// 已由独立前缀处理。
            continue;
        }
        let tail = &text[root.end()..];
        let quote = match previous {
            Some(quote @ ('"' | '\'' | '`')) => Some(quote),
            Some('“') => Some('”'),
            Some('‘') => Some('’'),
            _ => None,
        };
        let path_len = quote
            .and_then(|quote| quoted_path_end(tail, quote))
            .unwrap_or_else(|| bare_path_end(tail, root.as_str().contains('%')));
        if (root.as_str() == "/" || root.as_str().eq_ignore_ascii_case("%2f"))
            && !is_local_unix_path(&tail[..path_len])
        {
            continue;
        }
        result.push_str(&text[copied_until..start]);
        result.push_str(LOCAL_PATH);
        copied_until = root.end() + path_len;
    }
    if copied_until == 0 {
        return None;
    }
    result.push_str(&text[copied_until..]);
    Some(result)
}

fn is_local_unix_path(tail: &str) -> bool {
    static SEPARATOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)/|%2f").expect("valid Unix path separator"));
    // A slash command is a single word. Spaces in later path components do
    // not turn "/help path/to/docs" into an absolute path.
    let first_word = tail.split(char::is_whitespace).next().unwrap_or_default();
    let Some(separator) = SEPARATOR.find(first_word) else {
        return false;
    };
    let root = &first_word[..separator.start()];
    if root.is_empty()
        || root.eq_ignore_ascii_case("api")
        || root.strip_prefix(['v', 'V']).is_some_and(|version| {
            !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        return false;
    }
    separator.end() < first_word.len()
        || matches!(
            root,
            "Applications"
                | "Library"
                | "System"
                | "Users"
                | "Volumes"
                | "bin"
                | "dev"
                | "etc"
                | "home"
                | "mnt"
                | "opt"
                | "private"
                | "proc"
                | "root"
                | "run"
                | "sbin"
                | "srv"
                | "sys"
                | "tmp"
                | "usr"
                | "var"
                | "workspace"
        )
}

fn quoted_path_end(tail: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (index, ch) in tail
        .char_indices()
        .take_while(|&(_, ch)| ch != '\r' && ch != '\n')
    {
        if ch == quote && !escaped {
            return Some(index);
        }
        escaped = ch == '\\' && !escaped;
    }
    None
}

fn bare_path_end(tail: &str, percent_encoded: bool) -> usize {
    let delimiters = if percent_encoded {
        " \t\r\n,;<>\"'`&，；：。！？"
    } else {
        "\r\n,;<>，；：。！？"
    };
    let text = tail
        .split(|ch| delimiters.contains(ch))
        .next()
        .unwrap_or_default();
    let mut end = text.find(char::is_whitespace).unwrap_or(text.len());
    while end > 0 && end < text.len() {
        let rest = text[end..].trim_start();
        let next_word = rest.split_whitespace().next().unwrap_or_default();
        if !continues_bare_path(next_word) {
            break;
        }
        end = text.len() - rest.len() + next_word.len();
    }
    without_path_suffix(&text[..end]).len()
}

fn continues_bare_path(word: &str) -> bool {
    static FILE_EXTENSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\.(?:cfg|conf|csv|go|html|ini|java|js|json|key|lock|log|md|pem|",
            r"php|py|rb|rs|sh|sql|toml|ts|tsx|txt|xml|ya?ml)$"
        ))
        .expect("valid file extension pattern")
    });
    let word = without_path_suffix(word);
    !word.starts_with(['/', '\\'])
        && word.as_bytes().get(1) != Some(&b':')
        && !word.contains("://")
        && (word.contains(['/', '\\']) || FILE_EXTENSION.is_match(word))
}

fn without_path_suffix(path: &str) -> &str {
    static STACK_LOCATION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?::[0-9]+){1,2}$").expect("valid stack location pattern"));
    // Keep enclosing punctuation and stack frame coordinates with the message.
    let path = path.trim_end_matches(|ch: char| ")]}'\"`”’.!?".contains(ch));
    let end = STACK_LOCATION
        .find(path)
        .map_or(path.len(), |location| location.start());
    &path[..end]
}
