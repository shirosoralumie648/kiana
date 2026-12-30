//! Office 文档解析错误：消息直接面向模型，`code` 进 `details.code`。

use thiserror::Error;

use crate::read::ToolOperationError;

#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum OfficeReadError {
    /// 文件头看起来就不是 Office 文档。
    #[error("不是有效的 Office 文档：{0}")]
    NotOffice(String),
    /// 缺少关键部件或 Content-Type 不符。
    #[error("不是有效的 Office 文档：{0}")]
    MissingPart(String),
    /// 旧版二进制格式或加密的 Office 文件。
    #[error(
        "旧版二进制格式（.doc/.xls/.ppt）或加密的 Office 文件，无法读取，请另存为 .docx/.xlsx/.pptx 或解密"
    )]
    LegacyBinaryOrEncrypted,
    /// ZIP 结构或 XML 内容损坏。
    #[error("Office 文档损坏：{0}")]
    Corrupt(String),
    /// 超过条目数 / 单条 / 总量上限。
    #[error("Office 文档过大：{0}")]
    TooLarge(String),
}

impl From<super::xml::XmlError> for OfficeReadError {
    fn from(error: super::xml::XmlError) -> Self {
        OfficeReadError::Corrupt(format!("XML 解析失败：{}", error.0))
    }
}

impl From<kiana_core::zip::ZipReadError> for OfficeReadError {
    fn from(error: kiana_core::zip::ZipReadError) -> Self {
        match error {
            kiana_core::zip::ZipReadError::TooManyEntries(_)
            | kiana_core::zip::ZipReadError::EntryTooLarge { .. }
            | kiana_core::zip::ZipReadError::TotalTooLarge => {
                OfficeReadError::TooLarge(error.to_string())
            }
            _ => OfficeReadError::Corrupt(error.to_string()),
        }
    }
}

impl OfficeReadError {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            OfficeReadError::TooLarge(_) => "office_document_too_large",
            OfficeReadError::LegacyBinaryOrEncrypted => "office_legacy_or_encrypted",
            _ => "invalid_office_document",
        }
    }

    pub(crate) fn into_operation_error(self) -> ToolOperationError {
        ToolOperationError::with_code(self.code(), self.to_string())
    }
}
