//! 用户明确拒绝过的「稳定效果」。
//!
//! 一次拒绝被抽象成与工具无关的效果：删除某个规范路径、写入某个路径。之后无论换成
//! 什么工具、哪一轮，只要新请求命中同一效果，宿主就要让用户按当前目标、动作和参数
//! 重新明确批准一次，而不能自动执行。
//!
//! 只识别宿主能稳定解析的边界：路径来自 `PermissionRequest::paths` 或 shell 子命令的
//! 操作数。解析不完整或看不出意图时返回空（未知不拦）。

use std::path::PathBuf;

use crate::request::{ActionKind, PermissionRequest, resolve_path};
use crate::shell::{ShellAnalysis, ShellKind, ShellSubcommand};

/// 一次被用户拒绝的稳定效果。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DeniedEffect {
    /// 删除一个路径。`recursive` 只用于展示；匹配时按路径包含关系判断。
    DeletePath { path: PathBuf, recursive: bool },
    /// 写入一个路径。
    WritePath { path: PathBuf },
}

impl DeniedEffect {
    /// 两个效果是否冲突：删除按路径相等或祖先/后代关系，写入只按精确相等。
    pub fn conflicts_with(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::DeletePath { path: left, .. }, Self::DeletePath { path: right, .. }) => {
                left == right || left.starts_with(right) || right.starts_with(left)
            }
            (Self::WritePath { path: left }, Self::WritePath { path: right }) => left == right,
            _ => false,
        }
    }

    /// 给用户和审计看的效果摘要。
    pub fn summary(&self) -> String {
        match self {
            Self::DeletePath { path, recursive } if *recursive => {
                format!("递归删除 {}", path.display())
            }
            Self::DeletePath { path, .. } => format!("删除 {}", path.display()),
            Self::WritePath { path } => format!("写入 {}", path.display()),
        }
    }
}

/// 从一次权限请求里算出它要做的稳定效果。
///
/// 只有宿主能稳定解析出路径的效果才返回；未知或分析不完整时返回空。
pub fn effects_for_request(request: &PermissionRequest) -> Vec<DeniedEffect> {
    match request.action {
        ActionKind::Execute => shell_delete_effects(request),
        ActionKind::Mcp => mcp_effects(request),
        ActionKind::Write => request
            .paths
            .iter()
            .cloned()
            .map(|path| DeniedEffect::WritePath { path })
            .collect(),
        _ => Vec::new(),
    }
}

fn shell_delete_effects(request: &PermissionRequest) -> Vec<DeniedEffect> {
    let Some(shell) = request.shell.as_ref() else {
        return Vec::new();
    };
    let static_path_list = powershell_static_path_list(request, shell);
    if (request.analysis_incomplete
        && !powershell_static_false_switches(request, shell)
        && !static_path_list)
        || (!shell.is_trustworthy() && !static_path_list)
        || shell.has_command_substitution
        || shell.has_unclosed_quote
        || (crate::shell::has_dynamic_expansion(&shell.command, shell)
            && !powershell_static_false_switches(request, shell))
    {
        return Vec::new();
    }
    let mut effects = Vec::new();
    for subcommand in &shell.subcommands {
        effects.extend(subcommand_delete_effects(request, shell.kind, subcommand));
    }
    effects
}

/// Only re-analyze literal false switches for effect detection. The original request,
/// including its incomplete flag, remains unchanged for authorization.
fn powershell_static_false_switches(request: &PermissionRequest, shell: &ShellAnalysis) -> bool {
    if shell.kind != ShellKind::PowerShell
        || !shell.is_trustworthy()
        || shell.subcommands.len() != 1
        || shell.command.contains(['`', '#'])
    {
        return false;
    }
    let mut changed = false;
    let mut sanitized = String::new();
    let mut start = 0;
    let mut quote = None;
    for (index, character) in shell.command.char_indices() {
        match character {
            '\'' | '"' if quote == Some(character) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(character),
            _ => {}
        }
        if character.is_whitespace() && quote.is_none() {
            append_static_switch(&mut sanitized, &shell.command[start..index], &mut changed);
            sanitized.push(character);
            start = index + character.len_utf8();
        }
    }
    append_static_switch(&mut sanitized, &shell.command[start..], &mut changed);
    if !changed {
        return false;
    }
    let mut args = request.args.clone();
    let Some(command) = args.get_mut("command") else {
        return false;
    };
    if command.as_str() != Some(shell.command.as_str()) {
        return false;
    }
    *command = sanitized.into();
    let checked = PermissionRequest::from_tool_call_with(
        &request.tool_name,
        &args,
        request.cwd.clone(),
        request.builtin,
    );
    !checked.analysis_incomplete
}

/// Recheck a narrow literal path list for effect detection only. Authorization keeps
/// the original incomplete analysis, including the opaque comma syntax.
fn powershell_static_path_list(request: &PermissionRequest, shell: &ShellAnalysis) -> bool {
    if shell.kind != ShellKind::PowerShell || shell.truncated || shell.subcommands.len() != 1 {
        return false;
    }
    let words: Vec<&str> = shell.command.split_whitespace().collect();
    let mut list_seen = false;
    for (index, word) in words.iter().enumerate() {
        if !word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._/\\:,".contains(c))
        {
            return false;
        }
        if word.contains(',') {
            if list_seen
                || index == 0
                || !["-path", "-literalpath"]
                    .iter()
                    .any(|flag| words[index - 1].eq_ignore_ascii_case(flag))
                || !word.split(',').all(is_static_operand)
            {
                return false;
            }
            list_seen = true;
        }
    }
    if !list_seen {
        return false;
    }
    let mut args = request.args.clone();
    let Some(command) = args.get_mut("command") else {
        return false;
    };
    if command.as_str() != Some(shell.command.as_str()) {
        return false;
    }
    *command = shell.command.replace(',', "_").into();
    let checked = PermissionRequest::from_tool_call_with(
        &request.tool_name,
        &args,
        request.cwd.clone(),
        request.builtin,
    );
    !checked.analysis_incomplete
}

fn append_static_switch(output: &mut String, word: &str, changed: &mut bool) {
    if ["-whatif:$false", "-recurse:$false", "-force:$false"]
        .iter()
        .any(|flag| word.eq_ignore_ascii_case(flag))
    {
        *changed = true;
        let colon = word.find(':').expect("literal switch contains colon");
        output.push_str(&word[..colon]);
        output.push_str(":'$false'");
    } else {
        output.push_str(word);
    }
}

fn subcommand_delete_effects(
    request: &PermissionRequest,
    kind: ShellKind,
    subcommand: &ShellSubcommand,
) -> Vec<DeniedEffect> {
    let words = crate::command::analyze_words(&subcommand.words);
    let Some(first) = words.first() else {
        return Vec::new();
    };
    let program = crate::command::normalized_program(first);
    if kind == ShellKind::PowerShell {
        if matches!(
            program.as_str(),
            "remove-item" | "ri" | "del" | "erase" | "rm" | "rmdir" | "rd"
        ) {
            return powershell_delete_effects(request, &words);
        }
        return Vec::new();
    }
    match program.as_str() {
        "rm" => posix_delete_effects(request, &words, posix_recursive(&words)),
        "rmdir" | "unlink" => posix_delete_effects(request, &words, false),
        "find" => find_delete_effects(request, &words),
        "git" => git_rm_effects(request, subcommand, &words),
        _ => Vec::new(),
    }
}

fn posix_delete_effects(
    request: &PermissionRequest,
    words: &[String],
    recursive: bool,
) -> Vec<DeniedEffect> {
    operands_from(words, 1)
        .into_iter()
        .map(|operand| DeniedEffect::DeletePath {
            path: resolve_path(&request.cwd, &operand),
            recursive,
        })
        .collect()
}

fn find_delete_effects(request: &PermissionRequest, words: &[String]) -> Vec<DeniedEffect> {
    let (roots, deletes) = crate::command::find_delete_targets(words);
    if !deletes {
        return Vec::new();
    }
    roots
        .into_iter()
        .filter(|word| is_static_operand(word))
        .map(|word| DeniedEffect::DeletePath {
            path: resolve_path(&request.cwd, &word),
            recursive: true,
        })
        .collect()
}

fn git_rm_effects(
    request: &PermissionRequest,
    subcommand: &ShellSubcommand,
    words: &[String],
) -> Vec<DeniedEffect> {
    let index = if subcommand.subcommand.as_deref() == Some("rm") {
        words
            .iter()
            .skip(1)
            .position(|word| word == "rm")
            .map(|i| i + 1)
    } else if words.get(1).map(String::as_str) == Some("rm") {
        Some(1)
    } else {
        None
    };
    let Some(index) = index else {
        return Vec::new();
    };
    let recursive = posix_recursive(&words[index..]);
    if words[index..].iter().any(|word| word == "--cached") {
        // `git rm --cached` 只改索引，磁盘上的文件还在，不算删除效果。
        return Vec::new();
    }
    operands_from(words, index + 1)
        .into_iter()
        .map(|operand| DeniedEffect::DeletePath {
            path: resolve_path(&request.cwd, &operand),
            recursive,
        })
        .collect()
}

fn powershell_delete_effects(request: &PermissionRequest, words: &[String]) -> Vec<DeniedEffect> {
    let has_flag = |name: &str| {
        words.iter().skip(1).any(|word| {
            let Some((flag, value)) = powershell_flag(word) else {
                return false;
            };
            name.starts_with(flag.as_str())
                && !value.is_some_and(|value| value.eq_ignore_ascii_case("$false"))
        })
    };
    if has_flag("whatif") {
        return Vec::new();
    }
    let recursive = has_flag("recurse") || has_flag("force");
    let mut operands = Vec::new();
    let mut index = 1;
    while index < words.len() {
        let word = &words[index];
        if word.starts_with('-') {
            let Some((flag, value)) = powershell_flag(word) else {
                index += 1;
                continue;
            };
            if "path".starts_with(flag.as_str()) || "literalpath".starts_with(flag.as_str()) {
                if let Some(value) = value {
                    push_powershell_paths(&mut operands, &value);
                } else if let Some(next) = words.get(index + 1) {
                    push_powershell_paths(&mut operands, next);
                    index += 1;
                }
                index += 1;
                continue;
            }
            if value.is_none() && is_powershell_value_flag(&flag) {
                index += 1;
            }
            index += 1;
            continue;
        }
        push_powershell_paths(&mut operands, word);
        index += 1;
    }
    operands
        .into_iter()
        .map(|operand| DeniedEffect::DeletePath {
            path: resolve_path(&request.cwd, &operand),
            recursive,
        })
        .collect()
}

/// 把 `-Flag:value` / `-Flag` 拆成小写名与可选值；空名或 `--` 不算参数。
fn powershell_flag(word: &str) -> Option<(String, Option<String>)> {
    let rest = word.strip_prefix('-')?;
    if rest.is_empty() || rest.starts_with('-') {
        return None;
    }
    let (name, value) = match rest.split_once(':') {
        Some((name, value)) => (name, Some(value.to_string())),
        None => (rest, None),
    };
    if name.is_empty() {
        return None;
    }
    Some((name.to_ascii_lowercase(), value))
}

fn is_powershell_value_flag(flag: &str) -> bool {
    matches!(
        flag,
        "include"
            | "exclude"
            | "filter"
            | "credential"
            | "stream"
            | "erroraction"
            | "warningaction"
            | "informationaction"
            | "errorvariable"
            | "warningvariable"
            | "outvariable"
            | "outbuffer"
            | "pipelinevariable"
    )
}

fn push_powershell_paths(operands: &mut Vec<String>, value: &str) {
    for part in value.split(',') {
        let part = part.trim();
        if is_static_operand(part) {
            operands.push(part.to_string());
        }
    }
}

fn mcp_effects(request: &PermissionRequest) -> Vec<DeniedEffect> {
    if request.paths.is_empty() {
        return Vec::new();
    }
    let name = request
        .tool_name
        .strip_prefix("mcp__")
        .unwrap_or(&request.tool_name);
    // mcp__<server>__<tool>：服务器名里也可能有下划线，取最后一段当工具名。
    let tool = name.rsplit("__").next().unwrap_or(name);
    let tokens = tool_tokens(tool);
    if contains_word(
        &tokens,
        &[
            "delete", "remove", "rmdir", "unlink", "purge", "destroy", "rm", "del", "erase",
        ],
    ) {
        return request
            .paths
            .iter()
            .cloned()
            .map(|path| DeniedEffect::DeletePath {
                path,
                recursive: true,
            })
            .collect();
    }
    if contains_word(
        &tokens,
        &[
            "write", "edit", "update", "create", "put", "patch", "append",
        ],
    ) {
        return request
            .paths
            .iter()
            .cloned()
            .map(|path| DeniedEffect::WritePath { path })
            .collect();
    }
    Vec::new()
}

/// 把工具名的一段按 `_`/`-` 和驼峰边界切成小写词（`deleteFile` → `delete`/`file`）。
fn tool_tokens(tool: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for part in tool.split(['_', '-', '.', ' ']) {
        let chars: Vec<char> = part.chars().collect();
        let mut current = String::new();
        for (index, character) in chars.iter().enumerate() {
            if character.is_ascii_uppercase() && index > 0 {
                let previous = chars[index - 1];
                let next_is_lower = chars
                    .get(index + 1)
                    .is_some_and(|next| next.is_ascii_lowercase());
                if !current.is_empty()
                    && (previous.is_ascii_lowercase()
                        || previous.is_ascii_digit()
                        || (previous.is_ascii_uppercase() && next_is_lower))
                {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            current.push(character.to_ascii_lowercase());
        }
        if !current.is_empty() {
            tokens.push(current);
        }
    }
    tokens
}

/// 词里是否含完整关键词（按分词后的完整 token 比较，不做前缀匹配）。
fn contains_word(tokens: &[String], words: &[&str]) -> bool {
    tokens.iter().any(|token| words.contains(&token.as_str()))
}

/// 从 `start` 起取操作数：跳过选项，`--` 之后全当操作数，跳过动态和通配符操作数。
fn operands_from(words: &[String], start: usize) -> Vec<String> {
    let mut operands = Vec::new();
    let mut after_double_dash = false;
    let mut skip_next = false;
    for word in words.iter().skip(start) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if !after_double_dash && word == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash {
            match crate::command::redirection_prefix(word) {
                Some(true) => {
                    skip_next = true;
                    continue;
                }
                Some(false) => continue,
                None => {}
            }
        }
        if !after_double_dash && word.starts_with('-') && word != "-" {
            continue;
        }
        if is_static_operand(word) {
            operands.push(word.clone());
        }
    }
    operands
}

/// 静态字面操作数：含变量展开或通配符的路径解析不出来，跳过（未知不拦）。
fn is_static_operand(word: &str) -> bool {
    !word.is_empty()
        && word != "-"
        && !word.contains('$')
        && !word.contains('`')
        && !word.contains('*')
        && !word.contains('?')
        && !word.contains('[')
        && !word.contains('~')
        && !word.contains('{')
        && !word.contains('}')
        && !word.contains('%')
}

/// `rm` 风格的递归开关：`-r`/`-R`/`-rf` 或 `--recursive` 的缩写。
fn posix_recursive(words: &[String]) -> bool {
    for word in words.iter().skip(1) {
        if word == "--" {
            break;
        }
        if let Some(long) = word.strip_prefix("--") {
            if long.len() >= 2 && "recursive".starts_with(long) {
                return true;
            }
        } else if word
            .strip_prefix('-')
            .is_some_and(|flags| flags.chars().any(|flag| matches!(flag, 'r' | 'R')))
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests;
