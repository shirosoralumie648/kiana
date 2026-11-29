//! IDE 诊断的入站数据与模型可读摘要。

use std::fmt::Write as _;
use std::path::Path;

use kiana_session::integrations::ide::IdeSelection;
use serde::Deserialize;

const MAX_SUMMARY_FILES: usize = 20;
const MAX_SUMMARY_CHARS: usize = 4000;
const TRUNCATED: &str = "…[truncated]";

#[derive(Debug, Deserialize)]
pub struct DiagnosticFile {
    pub uri: String,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Deserialize)]
pub struct Diagnostic {
    pub message: String,
    pub severity: DiagnosticSeverity,
    pub range: IdeSelection,
    pub source: Option<String>,
    pub code: Option<DiagnosticCode>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum DiagnosticSeverity {
    Name(String),
    Number(u8),
}

impl DiagnosticSeverity {
    fn symbol(&self) -> char {
        match self {
            Self::Name(name) if name.eq_ignore_ascii_case("error") => '✗',
            Self::Name(name) if name.eq_ignore_ascii_case("warning") => '⚠',
            Self::Name(name)
                if name.eq_ignore_ascii_case("information")
                    || name.eq_ignore_ascii_case("info") =>
            {
                'ℹ'
            }
            Self::Number(1) => '✗',
            Self::Number(2) => '⚠',
            Self::Number(3) => 'ℹ',
            _ => '•',
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum DiagnosticCode {
    Text(String),
    Number(i64),
}

impl std::fmt::Display for DiagnosticCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => f.write_str(text),
            Self::Number(number) => number.fmt(f),
        }
    }
}

/// 生成最多 20 个文件的摘要，按字符数裁剪。
pub fn format_diagnostics(files: &[DiagnosticFile], max_summary_chars: usize) -> String {
    let max_summary_chars = max_summary_chars.min(MAX_SUMMARY_CHARS);
    let mut summary = String::new();
    for file in files.iter().take(MAX_SUMMARY_FILES) {
        if !summary.is_empty() {
            summary.push_str("\n\n");
        }
        let name = url::Url::parse(&file.uri)
            .ok()
            .and_then(|uri| uri.to_file_path().ok())
            .and_then(|path| path.file_name()?.to_str().map(str::to_owned));
        let name = name.as_deref().unwrap_or_else(|| {
            Path::new(&file.uri)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&file.uri)
        });
        let _ = write!(summary, "{name}:");
        for diagnostic in &file.diagnostics {
            let start = diagnostic.range.start;
            let line = u64::from(start.line) + 1;
            let column = u64::from(start.character) + 1;
            let symbol = diagnostic.severity.symbol();
            let _ = write!(
                summary,
                "\n  {symbol} [Line {line}:{column}] {}",
                diagnostic.message
            );
            if let Some(code) = &diagnostic.code {
                let _ = write!(summary, " [{code}]");
            }
            if let Some(source) = &diagnostic.source {
                let _ = write!(summary, " ({source})");
            }
        }
    }
    if summary.is_empty() {
        summary.push_str("No diagnostics found.");
    }

    if files.len() <= MAX_SUMMARY_FILES && summary.chars().count() <= max_summary_chars {
        return summary;
    }
    let suffix_chars = TRUNCATED.chars().count();
    let keep_chars = max_summary_chars.saturating_sub(suffix_chars);
    if let Some((end, _)) = summary.char_indices().nth(keep_chars) {
        summary.truncate(end);
    }
    summary.extend(TRUNCATED.chars().take(max_summary_chars));
    summary
}
