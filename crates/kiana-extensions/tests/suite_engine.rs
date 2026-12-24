/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod native_lifecycle;
mod support;
#[path = "fixtures/virtual/support.rs"]
mod virtual_support;

mod boundary;
mod cjs_loader;
mod engine;
mod engine_promise;
mod engine_shutdown;
mod engine_timers;
mod globals;
mod intl;
mod loader_impl;
mod module_cache;
mod module_resolver;
mod node_shims;
mod ts_transpile;
mod typebox;
mod virtual_module_identity;
mod virtual_modules;
