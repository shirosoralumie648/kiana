//! The embedded export palette for builds without terminal theme support.

use super::ExportError;
use super::html::DerivedExportColors;

pub(super) fn export_theme(
    theme_name: Option<&str>,
) -> Result<(String, DerivedExportColors), ExportError> {
    if let Some(name) = theme_name
        && !matches!(name, "dark" | "system")
    {
        return Err(ExportError::Theme {
            message: format!("Theme not available without terminal theme support: {name}"),
        });
    }
    Ok((
        include_str!("../assets/headless-palette.css")
            .trim_end()
            .into(),
        DerivedExportColors {
            page_bg: "var(--exportPageBg)".into(),
            card_bg: "var(--exportCardBg)".into(),
            info_bg: "var(--exportInfoBg)".into(),
        },
    ))
}
