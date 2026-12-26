//! PDF 读取的逐页结果类型：成功页、跳过页和失败页。

use kiana_ai::types::UserContentBlock;

/// 单页读取结果，供会话级 PDF 资料记录使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PdfPageOutcome {
    pub page: usize,
    pub status: &'static str,
    pub mode: Option<&'static str>,
    pub truncated: bool,
    pub reason: Option<String>,
    pub text: Option<String>,
    pub digest: Option<String>,
}

impl PdfPageOutcome {
    pub(crate) fn rendered(
        page: usize,
        mode: &'static str,
        truncated: bool,
        text: Option<String>,
        digest: Option<String>,
    ) -> Self {
        Self {
            page,
            status: "rendered",
            mode: Some(mode),
            truncated,
            reason: None,
            text,
            digest,
        }
    }

    pub(crate) fn skipped(page: usize, status: &'static str, reason: &str) -> Self {
        let reason = Some(reason.to_string());
        Self {
            page,
            status,
            mode: None,
            truncated: false,
            reason,
            text: None,
            digest: None,
        }
    }
}

/// 一次 PDF 读取的内容与逐页结果。
#[derive(Debug, Clone)]
pub(crate) struct PdfReadOutcome {
    pub content: Vec<UserContentBlock>,
    pub pages: Vec<PdfPageOutcome>,
    pub total: usize,
}

/// PDF 读取失败，带上已知页数与失败页。
#[derive(Debug, Clone)]
pub(crate) struct PdfReadFailure {
    pub message: String,
    pub total: Option<usize>,
    pub pages: Vec<PdfPageOutcome>,
}

impl PdfReadFailure {
    pub(crate) fn new(message: String) -> Self {
        Self {
            message,
            total: None,
            pages: Vec::new(),
        }
    }

    pub(crate) fn with_pages(message: String, total: usize, pages: Vec<PdfPageOutcome>) -> Self {
        Self {
            message,
            total: Some(total),
            pages,
        }
    }
}
