//! 再导出面。
//!
//! TS 侧的 barrel 是 `components/index.ts`（由 `kiana-interactive` 拥有）；这里汇总
//! 九个模块。TS barrel 至少导出 `BorderedLoader`、`DynamicBorder`、`renderDiff`/`RenderDiffOptions`、
//! `keyHint`/`keyText`/`rawKeyHint`、`truncateToVisualLines`/`VisualTruncateResult`；其余组件在
//! TS 里由宿主按路径直接 import，这里一并再导出（**增量公开面**，方便下游 crate 使用）。
//!
//! 本文件没有 TS 对应实现，只是 `pub use`。
//!
//! # 维护约束
//!
//! 在 `kiana_tui::ui_kit` 直接公开的条目在这里维护。`tests/index.rs` 检查这些导出。

pub use crate::ui_kit::auth_url::AuthUrlComponent;
pub use crate::ui_kit::bordered_loader::{BorderedLoader, BorderedLoaderOptions};
pub use crate::ui_kit::countdown_timer::CountdownTimer;
pub use crate::ui_kit::diff::{
    ConfigurableDiffOptions, RenderDiffOptions, RenderedDiffPage, render_diff, render_diff_page,
    render_diff_with_options,
};
pub use crate::ui_kit::dynamic_border::DynamicBorder;
pub use crate::ui_kit::keybinding_hints::{
    KeyTextFormatOptions, format_key_text, key_display_text, key_hint, key_text, raw_key_hint,
};
pub use crate::ui_kit::kiana_logo::{kiana_logo_lines, kiana_wordmark, supports_kiana_logo};
pub use crate::ui_kit::themed_text::ThemedText;
pub use crate::ui_kit::visual_truncate::{
    Keep, VisualLinePreview, VisualLinePreviewOptions, VisualTruncateResult,
    truncate_to_visual_lines,
};
