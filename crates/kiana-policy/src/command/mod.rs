//! 命令启发式：分词、简单命令判定、写入路径、网络与灾难性命令。
//!
//! 这里是权限决策的**启发式**层，不是完整 shell 解析器。真正的隔离由
//! `kiana-sandbox` 负责；本模块只保证“明显危险的命令不会被前缀规则误放行”。

mod destructive;
mod destructive_paths;
mod fragments;
mod heredoc;
mod lexing;
mod matching;
mod network;
mod paths;
mod read_arguments;
mod script_arguments;
mod wrappers;

pub(crate) use destructive::catastrophic_reason_kind;
pub(crate) use heredoc::scan_heredocs;
pub(crate) use lexing::{
    command_is_simple, command_segments, redirection_prefix, scan_paren_end, shell_words,
    strip_shell_comments,
};
pub(crate) use matching::{
    ExactRestriction, any_segment_matches_exact_kind, any_segment_matches_wildcard_kind,
    any_segment_starts_with_kind, command_starts_with_raw, unsafe_leading_env,
};
pub(crate) use network::{looks_like_network, network_targets};
pub(crate) use paths::{
    extract_read_paths, extract_write_paths_with_completeness, find_delete_targets,
};
pub(crate) use read_arguments::{
    find_is_read_only, read_operands, reads_file_list, search_arguments,
};
pub(crate) use script_arguments::{
    has_inline_interpreter_script, has_opaque_powershell_script, interpreter_program,
    is_indirect_posix_command,
};
pub(crate) use wrappers::analyze_words;

// 拆分前可由 crate 内调用的入口仍由本模块导出。
#[allow(unused_imports, reason = "保留拆分前的 crate 内部入口")]
pub(crate) use matching::{approval_command_tokens, command_starts_with_stripped};

fn basename(word: &str) -> &str {
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}

pub(crate) fn normalized_program(word: &str) -> String {
    let name = basename(word).to_ascii_lowercase();
    for extension in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(base) = name.strip_suffix(extension) {
            return base.to_owned();
        }
    }
    name
}

#[cfg(test)]
pub(crate) use destructive::catastrophic_reason;

#[cfg(test)]
pub(crate) use matching::any_segment_starts_with;

#[cfg(test)]
pub(crate) use paths::extract_write_paths;

#[cfg(test)]
mod tests;
