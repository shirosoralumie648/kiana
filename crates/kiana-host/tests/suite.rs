/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

#[cfg(unix)]
mod support;

mod host_acp;
mod host_lifecycle;
mod host_project_trust;
mod host_second_writer;
mod host_stdout_discipline;
mod http_agent_chat;
mod http_fleet;
mod http_git_review;
mod http_lsp;
mod http_models;
mod print_schema;
