/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod client_process_exit;
mod daemon_local_surfaces;
mod daemon_post_rpc;
mod daemon_prompt_lifecycle;
mod daemon_ui_pending;
mod dispatch_approval_owner;
mod dual_client_cas_race;
mod export_surface;
mod headless_commands;
mod headless_result_and_stream;
mod js_json_parity;
mod last_message;
mod mesh_client;
mod mesh_live_e2e;
mod print_integration_commands;
mod print_mode_parity;
mod session_recover;
mod signal_exit_codes;
mod stdout_cleanliness;
