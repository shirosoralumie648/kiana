/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod file_tools_test_support;
mod remote_common;
mod search_shell_test_support;

mod bash;
mod bash_executor;
mod bash_sandbox;
mod env_scrub;
mod execution_policy_gate;
mod output_accumulator;
mod output_budget;
mod powershell;
mod remote;
mod resource_lifecycle;
mod sandbox_outcomes;
mod shell_diagnostics;
mod shell_future_drop;
mod shell_login;
mod shell_max_output_chars;
mod shell_persist_cwd;
mod shell_snapshot;
mod shell_timeout;
mod ssh;
mod ssh_external;
mod terminal;

mod bash_read_changes;
