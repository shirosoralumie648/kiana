/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod common;
mod ui_kit_common;

mod alt_screen_large_transcript_bench;
mod chat_simple;
mod exit_restore;
mod index;
mod kiana_logo;
mod layout;
mod motion_scheduler;
mod overlay_non_capturing;
mod overlay_options;
mod overlay_short_content;
mod overlay_style_leak;
mod program_status;
mod regression_overlay_cjk_boundary;
mod regression_regional_indicator_width;
mod regression_review_fixes;
mod regression_sigwinch_kill_eacces;
mod regression_slice_by_column_ansi_order;
mod render_churn_bench;
mod render_safety;
mod sanitizer;
mod scrollbar_theme;
mod text_component_trim;
mod tui_alt_screen;
mod tui_render;
mod tui_shrink;
mod viewport_overwrite_repro;
mod visible_width;
mod visual_truncate;
mod wheel_scroll;
mod wrap_ansi;
