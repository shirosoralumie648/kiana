/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod abort;
mod ansi_utils;
mod atomic_file;
mod changelog;
mod child_process;
mod clipboard;
mod clipboard_command;
mod clipboard_image;
mod clipboard_image_bmp_conversion;
mod codemode_worker_config;
mod command_metadata;
mod config;
mod content_retry;
mod deprecation;
mod diagnostics;
mod exec;
mod frontmatter;
mod fs_watch;
mod git_ssh_url;
mod html;
mod http_tls;
mod image_process;
mod image_processing;
mod json;
mod kiana_manifest;
mod kiana_user_agent;
mod legacy_document_jsonl;
mod management_http;
mod mcp_servers;
mod mime;
mod output_files;
mod paths;
mod paths_reference;
mod powershell_config;
mod redact_scan;
mod regressions_5303_bash_output_truncation;
mod regressions_6596_taskkill_enoent;
mod regressions_7193_event_bus_lifecycle;
mod regressions_8337_utf8_bom_parsing;
mod release_notes;
mod shell_kill_process_tree;
mod shell_path_exists;
mod shell_spawn_args;
mod slash_commands;
mod sleep;
mod source_info;
mod syntax_highlight;
mod syntax_highlight_reference;
mod text;
mod timings;
mod tool_result_images;
mod tools_manager;
mod version_cache;
mod version_check;
mod windows_self_update;
mod windows_shell_config;
mod workflow_checkpoint;
mod wsl;
mod zip;
