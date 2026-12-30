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

#[test]
fn creates_session_and_reads_settings_on_one_mib_stack() {
    use common::{HarnessOptions, create_harness, run};
    use kiana_config::settings::schema::Settings;
    use std::mem::{size_of, size_of_val};

    std::thread::Builder::new()
        .name("session-startup".into())
        .stack_size(1024 * 1024)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("current-thread runtime");
            let options = HarnessOptions {
                settings: Some(Settings {
                    theme: Some("dark".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            // 两层 future 都不能再内联容纳完整的启动参数。
            let startup = run(async move {
                let setup = create_harness(options);
                assert!(size_of_val(&setup) < size_of::<HarnessOptions>());
                let harness = setup.await;
                let settings = harness.session.settings_manager().get_settings();
                assert_eq!(settings.theme.as_deref(), Some("dark"));
                harness.cleanup();
            });
            assert!(size_of_val(&startup) < size_of::<HarnessOptions>());
            runtime.block_on(startup);
        })
        .expect("start session thread")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}
