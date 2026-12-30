/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

#[cfg(unix)]
mod common;
mod resource_loader_support;

mod agent_templates;
mod bug_report;
mod builtin_init_review_prompts;
mod crash_log;
mod git_update;
mod instructions_config;
mod instructions_imports;
mod instructions_loader;
mod instructions_rules;
mod malformed_package_manifest;
mod package_manager;
mod package_manager_ssh;
mod package_security;
mod prompt_templates;
mod reload_stale_resource_settings;
mod resource_loader;
mod resource_loader_theme;
mod skill_collision_precedence;
mod skill_lint;
mod skill_selection_report;
mod skill_support;
mod skills;
mod skills_extended;
mod system_prompt;
mod system_prompt_modes;
mod system_prompt_updates;
