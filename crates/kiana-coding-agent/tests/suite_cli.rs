/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod ops_support;

mod args;
mod auth_check;
mod auth_cli;
mod cli_recover;
mod cli_smoke;
mod compat_old_data;
mod config_audit_cli;
mod config_cli;
mod config_crash;
mod config_env_e2e;
mod config_headless;
mod config_rollback_cli;
mod config_settings_cli;
mod config_value_migration;
mod connect_cli;
mod credential_print;
mod device_auth_cli;
mod docs_memory;
mod docs_sandbox;
mod doctor;
mod doctor_bundle;
mod doctor_json;
mod doctor_sandbox_parity;
mod doctor_updates;
mod ephemeral_zero_trace;
mod file_processor;
mod git_tools;
mod headless_last_message;
mod headless_permission;
mod headless_result;
mod headless_stdin;
mod headless_stream_input;
mod headless_structured_output;
mod ide_cli;
mod import_cli;
mod initial_message;
mod install_telemetry;
mod keybindings_migration;
mod leading_global_flags;
mod max_thinking;
mod mcp_governance_e2e;
mod memory_cli;
mod migrations_file_moves;
mod opencode_go_catalog;
mod ops_status;
mod package_command_paths;
mod package_distribution;
mod permission_cli;
mod protocol_migration;
mod regressions_5661_uppercase_header_values;
mod regressions_7269_cli_end_of_options;
mod regressions_gate_fixes;
mod release_artifacts;
mod sandbox_ci_contract;
mod sandbox_e2e;
mod sdk_surface;
mod self_update;
mod self_update_install;
mod self_update_layout;
mod self_update_lock;
mod session_file_invalid;
mod session_id_readonly;
mod sessions_cli;
mod stats_json;
mod stdout_cleanliness;
mod sync_cli;
mod update_action;
mod web_fetch_denied_timeout;
mod web_fetch_prompt;
mod work_auto;
