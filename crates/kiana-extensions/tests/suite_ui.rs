/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

#[path = "support/truecolor.rs"]
mod truecolor;

mod auth_url_copy;
mod codemode_renderer;
mod corpus;
mod extension_ui_context;
mod extensions_loader;
mod js_component;
mod mcp_manager_view;
mod mcp_tool_renderers_regression;
mod public_surface;
mod render;
mod tool_renderers;
