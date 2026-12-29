//! HTML 资产装配与模板占位符替换。

use std::borrow::Cow;

use base64::Engine as _;

use crate::export::assets::{
    HIGHLIGHT_MIN_JS, MARKED_CJK_FRIENDLY_MIN_JS, MARKED_MIN_JS, TEMPLATE_CSS, TEMPLATE_HTML,
    TEMPLATE_JS,
};

use super::node_fs::{FsSyscall, node_fs_error};
use super::payload::session_data_json_string;
use super::{ExportError, ExportThemeResolver, SessionData, theme, theme_headless};

/// `deriveExportColors` 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DerivedExportColors {
    pub(super) page_bg: String,
    pub(super) card_bg: String,
    pub(super) info_bg: String,
}

/// 生成内嵌样式、脚本和会话载荷的自包含 HTML。
///
/// `KIANA_PACKAGE_DIR` 显式指定资产时，读取失败会返回 [`ExportError::Io`]。
/// 未设置时使用内嵌资产。无效主题名称会返回 [`ExportError::Theme`]。
pub fn generate_html(
    session_data: &SessionData,
    theme_name: Option<&str>,
) -> Result<String, ExportError> {
    generate_html_with_theme(session_data, theme_name, None)
}

pub(super) fn generate_html_with_theme(
    session_data: &SessionData,
    theme_name: Option<&str>,
    theme_resolver: Option<ExportThemeResolver>,
) -> Result<String, ExportError> {
    // KIANA_PACKAGE_DIR is the runtime override. The default Rust binary carries
    // the same assets even when no npm directory is co-located with the test
    // or release executable; an explicit package must surface missing files.
    let template_dir = std::env::var_os("KIANA_PACKAGE_DIR")
        .map(|_| kiana_core::config::get_export_template_dir());
    let read_asset = |relative: &str| {
        let Some(template_dir) = &template_dir else {
            return match relative {
                "template.html" => Ok(TEMPLATE_HTML.to_string()),
                "template.css" => Ok(TEMPLATE_CSS.to_string()),
                "template.js" => Ok(TEMPLATE_JS.to_string()),
                "vendor/marked.min.js" => Ok(MARKED_MIN_JS.to_string()),
                "vendor/marked-cjk-friendly.min.js" => Ok(MARKED_CJK_FRIENDLY_MIN_JS.to_string()),
                "vendor/highlight.min.js" => Ok(HIGHLIGHT_MIN_JS.to_string()),
                _ => unreachable!("known export asset"),
            };
        };
        let path = template_dir.join(relative);
        std::fs::read_to_string(&path).map_err(|error| {
            ExportError::Io(node_fs_error(
                &path.to_string_lossy(),
                error,
                FsSyscall::Open,
            ))
        })
    };
    let template_html = read_asset("template.html")?;
    let template_css = read_asset("template.css")?;
    let template_js = read_asset("template.js")?;
    let marked_js = read_asset("vendor/marked.min.js")?;
    let marked_cjk_friendly_js = read_asset("vendor/marked-cjk-friendly.min.js")?;
    let highlight_js = read_asset("vendor/highlight.min.js")?;
    let (theme_vars, backgrounds) = match theme_resolver {
        Some(resolve_theme) => theme::export_theme(resolve_theme(theme_name)?),
        None => theme_headless::export_theme(theme_name)?,
    };
    let css = fill_template(
        &template_css,
        [
            ("{{THEME_VARS}}", &theme_vars),
            ("{{BODY_BG}}", &backgrounds.page_bg),
            ("{{CONTAINER_BG}}", &backgrounds.card_bg),
            ("{{INFO_BG}}", &backgrounds.info_bg),
        ],
    );

    // The base64 alphabet contains no HTML delimiters.
    let session_data_base64 = base64::engine::general_purpose::STANDARD
        .encode(session_data_json_string(session_data, true));
    Ok(fill_template(
        &template_html,
        [
            ("{{CSS}}", &css),
            ("{{JS}}", &escape_inline_script(&template_js)),
            ("{{SESSION_DATA}}", &session_data_base64),
            ("{{MARKED_JS}}", &escape_inline_script(&marked_js)),
            (
                "{{MARKED_CJK_FRIENDLY_JS}}",
                &escape_inline_script(&marked_cjk_friendly_js),
            ),
            ("{{HIGHLIGHT_JS}}", &escape_inline_script(&highlight_js)),
        ],
    ))
}

/// Only the first occurrence of each known marker in the original template is replaced.
pub(super) fn fill_template<const N: usize>(
    template: &str,
    replacements: [(&str, &str); N],
) -> String {
    let mut output = String::with_capacity(
        template.len()
            + replacements
                .iter()
                .map(|(_, value)| value.len())
                .sum::<usize>(),
    );
    let mut used = [false; N];
    let mut written = 0;
    for (start, _) in template.match_indices("{{") {
        if start < written {
            continue;
        }
        if let Some((index, (marker, value))) = replacements
            .iter()
            .enumerate()
            .find(|(index, (marker, _))| !used[*index] && template[start..].starts_with(marker))
        {
            output.push_str(&template[written..start]);
            output.push_str(value);
            written = start + marker.len();
            used[index] = true;
        }
    }
    output.push_str(&template[written..]);
    output
}

/// Keep HTML's script-data tokenizer from recognizing embedded markup. Both escapes preserve
/// the matched characters in the bundled JavaScript string and regular expression literals.
pub(super) fn escape_inline_script(script: &str) -> Cow<'_, str> {
    let mut output = String::new();
    let mut written = 0;
    for (start, _) in script.match_indices('<') {
        let bytes = &script.as_bytes()[start..];
        if bytes
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"</script"))
        {
            output.push_str(&script[written..start + 1]);
            output.push('\\');
            written = start + 1;
        } else if bytes.starts_with(b"<!--") {
            output.push_str(&script[written..start]);
            output.push_str(r"\x3C");
            written = start + 1;
        }
    }
    if written == 0 {
        return Cow::Borrowed(script);
    }
    output.push_str(&script[written..]);
    Cow::Owned(output)
}
