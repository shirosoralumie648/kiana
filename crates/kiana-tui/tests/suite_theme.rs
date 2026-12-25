/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod common;
mod theme_common;
mod ui_kit_common;

mod bug_regression_isimageline_startswith_bug;
mod cell_size_input;
mod colors;
mod curated_themes;
mod diff;
mod diff_golden;
mod diff_guardrails;
mod image_test;
mod latex;
mod latex_review_regression;
mod markdown;
mod oklab_parity;
mod radiance_theme;
mod system_theme;
mod tab_width;
mod terminal;
mod terminal_colors;
mod terminal_image;
mod terminal_restore;
mod theme_command;
mod theme_controller;
mod theme_detection;
mod theme_export;
mod theme_picker;
mod theme_schema;
mod theme_style;
mod theme_watcher;
mod themed_text;
mod token_compatibility;
mod truncate_to_width;
mod truncated_text;
