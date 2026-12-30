/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod file_tools_test_support;
mod remote_common;
mod search_shell_test_support;

mod apply_patch;
mod apply_patch_gate;
mod conformance;
mod definition;
mod deployment;
mod diff_presenter;
mod differential;
mod edit;
mod edit_diff;
mod file_mutation_queue;
mod file_tools_renderers;
mod find;
mod find_sort;
mod grep;
mod index;
mod ls;
mod ls_max_entries;
mod lsp_tool;
mod multi_edit_fuzzy;
mod native_search;
mod notebook_edit;
mod notebook_edit_atomic;
mod path_utils;
mod read;
mod read_before_write;
mod read_gate_after_compaction;
mod read_large;
mod read_notebook;
mod read_pdf;
mod read_pdf_records;
mod read_scopes;
mod read_text;
mod render_utils;
mod tool_definitions_golden;
mod tool_renderers;
mod truncate;
mod write;
