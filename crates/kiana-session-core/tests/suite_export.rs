/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod common;

mod ansi_to_html;
mod assets;
mod cache_stats;
mod cost_summary;
mod cost_summary_lines;
mod differential_ts_reference;
mod export_formats;
mod export_html_cjk;
mod export_html_cost;
mod export_html_deep_tree;
mod export_html_golden;
mod export_html_review_regressions;
mod export_html_skill_block;
mod export_html_system_messages;
mod export_html_unknown_fields;
mod export_html_whitespace;
mod export_html_xss;
mod export_redaction;
mod export_share;
mod gate_regressions;
mod gate_review_round3;
mod lax_message_content;
mod malformed_sessions;
mod session_atomic_write;
mod session_context_edit;
mod session_cwd;
mod session_discovery_symlink;
mod session_export;
mod session_info_modified_timestamp;
mod session_manager_build_context;
mod session_manager_compaction;
mod session_manager_custom_session_id;
mod session_manager_file_operations;
mod session_manager_find_by_id;
mod session_manager_invalid_file;
mod session_manager_labels;
mod session_manager_load_entries;
mod session_manager_migration;
mod session_manager_parent_cycles;
mod session_manager_paths;
mod session_manager_repair;
mod session_manager_save_entry;
mod session_manager_session_info;
mod session_manager_tree_traversal;
mod session_retention;
mod session_writer_lease;
mod stats;
mod stats_cache;
mod usage_summary;
mod usage_totals;
