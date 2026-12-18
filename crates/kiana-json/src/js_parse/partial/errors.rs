//! 区分流式输入尚未收全和语法已经错误两种情况，让调用方决定继续等待还是报错。

use std::error::Error;
use std::fmt;

use crate::js_parse::{ParseError, file_location};

/// `partial-json` 的异常分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartialErrorKind {
    /// 输入不完整（`PartialJSON`）。
    Partial,
    /// 输入畸形（`MalformedJSON`）。
    Malformed,
    /// 参数错误（如空输入）。
    Plain,
    /// 底层严格解析器返回的语法错误。
    Syntax,
}

/// 部分 JSON 解析错误，可包含容器或底层严格解析的根因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialError {
    /// 对应原始 TypeScript 异常类。
    pub kind: PartialErrorKind,
    /// 原始 TypeScript 兼容文本。用户界面可使用 [`Self::display_friendly`]。
    pub message: String,
    /// 原始输入从 1 开始的行和 UTF-16 列。
    pub position: Option<(usize, usize)>,
    /// 在解析容器或单个值时触发此错误的内层诊断。
    pub cause: Option<Box<PartialError>>,
    offset: Option<usize>,
    empty: bool,
}

impl PartialError {
    fn new(kind: PartialErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            position: None,
            cause: None,
            offset: None,
            empty: false,
        }
    }

    /// 构造输入不完整的错误。
    pub fn partial(message: impl Into<String>) -> Self {
        Self::new(PartialErrorKind::Partial, message)
    }

    /// 构造输入畸形的错误。
    pub fn malformed(message: impl Into<String>) -> Self {
        Self::new(PartialErrorKind::Malformed, message)
    }

    /// 构造参数错误。
    pub fn plain(message: impl Into<String>) -> Self {
        Self::new(PartialErrorKind::Plain, message)
    }

    /// 保留严格解析错误原文与位置。
    pub fn syntax(error: ParseError) -> Self {
        let mut result = Self::new(PartialErrorKind::Syntax, error.message);
        result.position = error.position;
        result
    }

    pub(super) fn empty_input(input: &str) -> Self {
        let mut error = Self::plain(format!("{input} is empty"));
        error.empty = true;
        error.position = Some(file_location(input, usize::MAX));
        error
    }

    pub(super) fn syntax_at(error: ParseError, token: &str, start: usize, end: usize) -> Self {
        let offset = error.source_utf16_offset(token).unwrap_or(0);
        Self::syntax(error).at_offset((start + offset).min(end))
    }

    pub(super) fn at_offset(mut self, offset: usize) -> Self {
        self.offset = Some(offset);
        self
    }

    pub(super) fn with_cause(mut self, cause: Self) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    pub(super) fn in_source(mut self, input: &str, leading: usize) -> Self {
        let mut current = Some(&mut self);
        let mut previous = None;
        while let Some(error) = current {
            if let Some(offset) = error.offset.take() {
                let (offset, position) = previous
                    .filter(|&(previous_offset, _)| previous_offset == offset)
                    .unwrap_or_else(|| (offset, file_location(input, leading + offset)));
                error.position = Some(position);
                previous = Some((offset, position));
            }
            current = error.cause.as_deref_mut();
        }
        self
    }

    /// 格式化用户消息，附带原始输入位置（如果已知）。
    pub fn display_friendly(&self) -> String {
        match self.position {
            Some((line, column)) => format!("{} (line {line}, column {column})", self.summary()),
            None => self.summary().to_owned(),
        }
    }

    fn summary(&self) -> &str {
        if self.empty {
            "JSON input is empty"
        } else {
            &self.message
        }
    }
}

impl fmt::Display for PartialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.summary())
    }
}

impl Error for PartialError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref().map(|cause| cause as &dyn Error)
    }
}
