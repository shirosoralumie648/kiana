/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod common;
mod ui_kit_common;

mod auth_url;
mod autocomplete;
mod autocomplete_skill_slash;
mod bordered_loader;
mod countdown_timer;
mod dynamic_border;
mod editor;
mod editor_history_keybindings;
mod editor_paste;
mod fuzzy;
mod input;
mod key_tester;
mod keybinding_hints;
mod keybindings;
mod keys;
mod mouse_components;
mod native_clipboard;
mod native_clipboard_linux;
mod native_module_path;
mod native_platform;
mod paste_store;
mod regression_word_segmentation;
mod select_list;
mod settings_list;
mod stdin_buffer;
mod word_navigation;
mod word_segmentation_node_parity;
