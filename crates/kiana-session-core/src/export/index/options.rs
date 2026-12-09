//! Output and redaction options for session transcript export.

use super::{ExportThemeResolver, ToolHtmlRenderer};

/// 对导出副本应用的敏感信息处理策略。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RedactPolicy {
    /// 保留原始内容。
    #[default]
    Off,
    /// 脱敏已知格式的密钥与结构化凭据。
    Secrets,
    /// 脱敏凭据，并以 `~` 代替会话工作目录的家目录前缀。
    FullSanitize,
}

/// 会话导出选项。
pub struct ExportOptions<'a> {
    /// 输出路径；`None` 或空串时使用默认文件名。
    pub output_path: Option<String>,
    /// HTML 主题名，交给主题解析器或内嵌配色使用。
    pub theme_name: Option<String>,
    /// 可选的主题解析器。未提供时使用内嵌配色。
    pub theme_resolver: Option<ExportThemeResolver>,
    /// [`super::export_session_to_html`] 的可选预渲染器。[`super::export_from_file`] 忽略此字段。
    pub tool_renderer: Option<&'a mut dyn ToolHtmlRenderer>,
    /// 要应用到导出副本的凭据与工作目录脱敏策略。
    pub redact: RedactPolicy,
    /// 保留运行态系统提示、会话中的系统提示及压缩快照中的系统提示。
    pub include_system_prompt: bool,
    /// 保留工具定义、工具调用、工具结果和预渲染输出。
    pub include_tools: bool,
    /// 移除结构化图像和内联图像数据，并省略可能嵌入图像的预渲染输出。
    pub strip_images: bool,
}

impl Default for ExportOptions<'_> {
    fn default() -> Self {
        Self {
            output_path: None,
            theme_name: None,
            theme_resolver: None,
            tool_renderer: None,
            redact: RedactPolicy::Off,
            include_system_prompt: true,
            include_tools: true,
            strip_images: false,
        }
    }
}

impl ExportOptions<'_> {
    /// 从输出路径构造选项，其余字段使用默认值。
    pub fn from_output_path(output_path: impl Into<String>) -> Self {
        Self {
            output_path: Some(output_path.into()),
            ..Default::default()
        }
    }
}

impl From<&str> for ExportOptions<'_> {
    fn from(output_path: &str) -> Self {
        Self::from_output_path(output_path)
    }
}

impl From<String> for ExportOptions<'_> {
    fn from(output_path: String) -> Self {
        Self::from_output_path(output_path)
    }
}
