/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod common;
#[path = "common/large_stack.rs"]
mod large_stack;
mod session_support;

mod approval_broker;
mod approval_recovery;
mod ask_user_question;
mod base_tools_override_authz;
mod budget_config_merge;
mod config_reload;
mod config_single_source;
mod context_command;
mod context_invariants;
mod context_report_wiring;
mod default_tools_setting;
mod denied_effect_memory;
mod execution;
mod external_permission;
mod hooks_async_rewake;
mod hooks_coverage;
mod hooks_events_v2;
mod hooks_events_v2_subagent;
mod hooks_headless;
mod hooks_prompt_session;
mod hooks_subagent;
mod hooks_tool_use_id;
mod hooks_trust_wiring;
mod hooks_wiring;
mod loop_guard_wiring;
mod mcp_annotations_permissions;
mod memory_admin;
mod memory_compat;
mod memory_dream_integration;
mod memory_edit;
mod memory_literal_search;
mod memory_reload;
mod memory_wiring_integration;
mod permission_denied_wp16;
mod permissions_integration;
mod plan_approval;
mod plan_file;
mod plan_mode_gate;
mod plan_prompt;
mod plan_state_recovery;
mod plan_tool_exposure;
mod plan_tools;
mod read_outside_prompt;
mod sandbox_config;
mod sandbox_env_compat;
mod sandbox_events;
mod sandbox_filesystem;
mod security_baseline;
mod security_floor;
mod send_message_to_user;
mod shell_compat;
mod shell_cwd_state;
mod shell_headless;
mod shell_max_output_chars;
mod skill_activation_wiring;
mod skill_lookup;
mod skill_paths_plan_wiring;
mod skill_sets_replay;
mod structured_output;
mod tool_authorization_integration;
mod wait_tool;
