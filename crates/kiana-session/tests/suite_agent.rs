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

mod agent_session_always_thinking;
mod agent_session_auto_compaction_queue;
mod agent_session_bash_persistence;
mod agent_session_boundaries;
mod agent_session_boundaries_extra;
mod agent_session_branching;
mod agent_session_compaction;
mod agent_session_compaction_live;
mod agent_session_compaction_model_overrides;
mod agent_session_compaction_prefix;
mod agent_session_concurrent;
mod agent_session_dynamic_provider;
mod agent_session_dynamic_tools;
mod agent_session_fallback_models;
mod agent_session_model_extension;
mod agent_session_plan_unattended;
mod agent_session_prompt;
mod agent_session_prompt_extra;
mod agent_session_queue;
mod agent_session_range_recovery;
mod agent_session_retry;
mod agent_session_retry_events;
mod agent_session_retry_events_extra;
mod agent_session_runtime;
mod agent_session_runtime_events;
mod agent_session_stats;
mod agent_session_takeover_model;
mod agent_session_tool_orchestration;
mod agent_session_tool_result_images;
mod agent_session_tree_navigation;
mod agent_session_virtual_models;
