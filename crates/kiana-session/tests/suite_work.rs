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

mod acceptance;
mod af_s2_fleet;
mod af_s2_registry;
mod af_s2_session_executor;
mod af_s2_workflow;
mod af_s3_context_xray;
mod af_s3_work;
mod af_s4_language_wire;
mod background;
mod background_durable;
mod background_model;
mod background_retention;
mod checkpoint;
mod checkpoint_defaults;
mod checkpoint_mapping;
mod cockpit_projection;
mod file_provenance;
mod panel_commands;
mod pm_v2_m0_hardening;
mod readonly_status;
mod recovery_ordering;
mod rewind;
mod role_charter;
mod signed_tool_receipt;
mod subagent_claims;
mod subagent_instructions;
mod subagent_nested_authz;
mod subagent_read_scope;
mod subagent_recovery;
mod subagent_runner;
mod subagent_runtime;
mod subagent_stages;
mod subagent_work;
mod subagent_work_background;
mod subagent_work_durable;
mod subagent_work_graph;
mod task_tool;
mod user_flow;
mod verification_critic;
mod verify_gate;
mod verify_work;
mod w18_worker_resilience;
mod work_checkpoint_isolation;
mod work_command;
mod work_compiler;
mod work_context_projection;
mod work_d0_extensions;
mod work_d0_intent;
mod work_d0_ledger_migration;
mod work_d0_observation;
mod work_d0_verification;
mod work_d1_agents_definitions;
mod work_d1_task_control;
mod work_d6_recovery_engine;
mod work_engine;
mod work_headless;
mod work_memory_checks;
mod work_memory_promotion;
mod work_ops_and_worktree;
mod work_zero_run_header;
mod wp20_git_runtime;
mod wp20_review_commands_worktree;
