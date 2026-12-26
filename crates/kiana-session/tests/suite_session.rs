/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod common;
mod session_support;

mod auth_env_wiring;
mod builtin_init_command;
mod cache_ledger;
mod command_registry;
mod continuity_wiring;
mod crate_surface;
mod cross_crate_wiring;
mod edit_lsp_diagnostics;
mod export_html_theme_colors;
mod export_html_whitespace;
mod fast_mode_session;
mod git_status_section;
mod ide_context_update;
mod integration_cancel;
mod interruption_recovery;
mod lax_message_content;
mod log_bridge;
mod nested_instructions;
mod no_ide_smoke;
mod open_diff_wiring;
mod output_language_prompt;
mod porting_e2e;
mod precheck_cost_wiring;
mod radiance_runtime_contract;
mod regression_11227_recovery_omits_tool_results;
mod regression_1717_2113_event_settlement;
mod regression_2023_queued_slash_command_followup;
mod regression_2753_reload_stale_resource_settings;
mod regression_2835_tools_allowlist;
mod regression_2860_replaced_session_context;
mod regression_3592_no_builtin_tools;
mod regression_3686_session_name_event;
mod regression_3688_tree_cancel_compacting;
mod regression_3982_message_end_cost_override;
mod regression_5109_exclude_tools;
mod regression_5217_compaction_reason;
mod regression_6324_branch_summary_ambient_auth;
mod regression_6363_agent_settled_event;
mod regression_6647_compaction_retries;
mod regression_7048_compaction_truncated_summary;
mod regression_7253_manual_compact_during_response;
mod regression_8328_zero_usage_auto_compaction;
mod regression_8537_custom_message_ordering;
mod regression_8724_in_memory_fork_active_tool;
mod regression_8935_parallel_preflight_abort;
mod regression_9178_tree_during_compaction;
mod regression_9340_auto_compaction_cancellation;
mod regression_9789_context_system_messages;
mod regression_default_stream_identity;
mod regression_live_resource_loader;
mod regression_pre_prompt_compaction_no_continue;
mod regression_replaced_context_errors;
mod regression_session_compact_first_entry;
mod regression_tree_during_streaming;
mod regression_tree_empty_summary;
mod remote_workspace;
mod replay_marker;
mod request_policy_wiring;
mod rules;
mod sdk_client_identity;
mod sdk_session_manager;
mod sdk_skills;
mod sdk_stream_options;
mod side_session;
mod stream_fn_bypass;
mod telemetry_export_loop;
mod telemetry_settings;
mod telemetry_wiring;
mod tool_renderer;
