//! 系统提示按缓存层级排列，便于复用稳定前缀和发送会话内的段落更新。
//! `preamble` 保留裸文本，其他内容段带 XML 标签。自定义段可覆盖同名内容。

use std::sync::LazyLock;

use indexmap::IndexMap;
use kiana_ai::types::{SystemContent, SystemMessage, SystemRole};
use kiana_ai::utils::text::get_system_message_text;
use kiana_ext_api::system_prompt::{
    BuildSystemPromptOptions, ContextFile, NormalizedBuildSystemPromptOptions,
};
use regex::{Captures, Regex};

use crate::{
    loader::instructions::InstructionEscape,
    skills::prompt::{SkillReader, format_skills_for_prompt},
};

mod clarification;
mod layered;
pub mod pmp;
mod templates;

pub use kiana_ai::utils::text::{CacheTier, DYNAMIC_BOUNDARY, order_layered_prompt_sections};
pub use kiana_core::locale::{OutputLanguage, output_language_system_rule};
pub use layered::{
    LayeredSystemPrompt, PromptMode, PromptSectionEstimate, build_delegated_system_prompt,
    build_layered_system_prompt, build_personal_desk_system_prompt,
};

/// 有序的系统提示段，可用 [`CacheTier::for_section`] 查询每段的缓存层级。
pub type SystemPromptSections = IndexMap<String, String>;

/// section 名校验错误。`Display` 逐字等于 TS 的
/// `Invalid system prompt section name: ${name}`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidSystemPromptSectionName {
    /// 非法的 section 名。
    pub name: String,
}

impl std::fmt::Display for InvalidSystemPromptSectionName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Invalid system prompt section name: {}",
            self.name
        )
    }
}

impl std::error::Error for InvalidSystemPromptSectionName {}

impl From<InvalidSystemPromptSectionName> for String {
    fn from(error: InvalidSystemPromptSectionName) -> Self {
        error.to_string()
    }
}

/// `buildSystemPromptState` 的结果。TS: `{ content: string; sections?: SystemPromptSections }`。
#[derive(Debug, Clone, PartialEq)]
pub struct SystemPromptState {
    /// 强制 prompt 的正文（非强制时为空串）。
    pub content: String,
    /// 结构化 section（仅非强制时存在）。
    pub sections: Option<SystemPromptSections>,
}

/// JS 规范数组索引字符串（`"0"`、`"1"`…；无前导零；`< 2^32 - 1`）。
///
/// 用来复刻 JS 对象的键枚举顺序：数组索引键按数值升序排在前面，其余键保持插入序。
/// 判定与 `Array.prototype` 一致：空串、非纯 ASCII 数字、多位数带前导零、以及
/// `2^32 - 1` 本身都不算索引。
fn js_array_index(key: &str) -> Option<u64> {
    if key.is_empty() || key.len() > 10 || (key.len() > 1 && key.starts_with('0')) {
        return None;
    }
    if !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u64 = key.parse().ok()?;
    (value < u64::from(u32::MAX)).then_some(value)
}

/// `SYSTEM_PROMPT_SECTION_NAME`：`^[a-z][a-z0-9_-]*$`（JS 无 `m` 时 `$` 只匹配输入末尾）。
///
/// 逐字符实现与正则等价：首字符必须是小写 ASCII 字母，其余只允许小写字母、数字、`_`、`-`；
/// 空串不合法。注意只接受 ASCII，非 ASCII 小写字母也不通过。
fn is_valid_section_name(name: &str) -> bool {
    let mut characters = name.chars();
    match characters.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    characters.all(|character| {
        character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || character == '_'
            || character == '-'
    })
}

/// 把输入归一化为集合字段齐全、可变（供扩展修改）的形状。
///
/// TS: `system-prompt.ts#normalizeBuildSystemPromptOptions`。
///
/// `selected_tools` 缺省为 `["read", "bash", "edit", "write"]`；`hidden_tools`、
/// `tool_snippets`、`tool_guidelines`、`prompt_guidelines`、`append_system_prompt`、
/// `sections`、`context_files`、`skills` 缺省为空；`custom_prompt`、`force_system_prompt`
/// 与 `cwd` 原样透传。返回值各字段都是 `Vec`/`IndexMap`，扩展可在再次构建前直接修改。
pub fn normalize_build_system_prompt_options(
    input: &BuildSystemPromptOptions,
) -> NormalizedBuildSystemPromptOptions {
    NormalizedBuildSystemPromptOptions {
        custom_prompt: input.custom_prompt.clone(),
        force_system_prompt: input.force_system_prompt.clone(),
        selected_tools: input.selected_tools.clone().unwrap_or_else(|| {
            ["read", "bash", "edit", "write"]
                .map(str::to_string)
                .to_vec()
        }),
        hidden_tools: input.hidden_tools.clone().unwrap_or_default(),
        tool_snippets: input.tool_snippets.clone().unwrap_or_default(),
        tool_guidelines: input.tool_guidelines.clone().unwrap_or_default(),
        prompt_guidelines: input.prompt_guidelines.clone().unwrap_or_default(),
        append_system_prompt: input.append_system_prompt.clone().unwrap_or_default(),
        sections: input.sections.clone().unwrap_or_default(),
        cwd: input.cwd.clone(),
        context_files: input.context_files.clone().unwrap_or_default(),
        skills: input.skills.clone().unwrap_or_default(),
    }
}

/// 将上下文文件放入 XML 区块，兼容已经转义的路径和正文。
pub fn render_project_context(context_files: &[ContextFile]) -> String {
    let mut parts: Vec<String> = vec!["Project-specific instructions and guidelines:".to_string()];
    for file in context_files {
        let path = file.path.replace('"', "&quot;").replace('<', "&lt;");
        let content = InstructionEscape::Xml.escape_content(&file.content);
        parts.push(format!(
            "<project_instructions path=\"{path}\">\n{content}\n</project_instructions>"
        ));
    }
    parts.join("\n\n")
}

/// 把操作说明拼成英文枚举：`a`、`a and b`、`a, b and c`。
fn join_english(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [only] => (*only).to_string(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// TS: `system-prompt.ts#buildRules`。
///
/// 规则按固定顺序收集：
/// 1. shell 提示：选中 `bash` 和/或 `powershell` 时，只为**没有**对应专用工具的
///    文件操作提示用 shell（`ls`/`grep`/`find` 分别对应列目录、搜内容、找文件）；
/// 2. 专用搜索工具偏好：`grep`/`find`/`ls` 各自激活时，提示优先用它们而不是
///    `rg`/`fd`/shell；
/// 3. 每个已声明工具自己的指南（按 `selected_tools` 顺序取 `tool_guidelines`）；
/// 4. `prompt_guidelines`；
/// 5. 两条固定默认规则（简洁、显示文件路径）。
///
/// 每条先做 JS 语义的 `trim`，空串与“trim 后完全相同”的重复项跳过（首次出现的保留）。
/// 输出为每行 `- <rule>`，用换行连接。
fn build_rules(
    selected_tools: &[&str],
    tool_guidelines: &IndexMap<String, Vec<String>>,
    prompt_guidelines: &[String],
) -> String {
    let mut rules: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let add_rule =
        |rule: &str, rules: &mut Vec<String>, seen: &mut std::collections::HashSet<String>| {
            let normalized = kiana_json::js_string::js_trim(rule).to_string();
            if normalized.is_empty() || !seen.insert(normalized.clone()) {
                return;
            }
            rules.push(normalized);
        };

    let has_bash = selected_tools.contains(&"bash");
    let has_power_shell = selected_tools.contains(&"powershell");
    let has_grep = selected_tools.contains(&"grep");
    let has_find = selected_tools.contains(&"find");
    let has_ls = selected_tools.contains(&"ls");

    let shell_name = match (has_bash, has_power_shell) {
        (true, true) => Some("bash or PowerShell"),
        (true, false) => Some("bash"),
        (false, true) => Some("PowerShell"),
        (false, false) => None,
    };
    if let Some(shell_name) = shell_name {
        let mut operations: Vec<&str> = Vec::new();
        if !has_ls {
            operations.push("listing files");
        }
        if !has_grep {
            operations.push("searching file contents");
        }
        if !has_find {
            operations.push("finding files");
        }
        if !operations.is_empty() {
            add_rule(
                &format!(
                    "Use {shell_name} for file operations like {}",
                    join_english(&operations)
                ),
                &mut rules,
                &mut seen,
            );
        }
    }
    if has_grep {
        add_rule(
            "Prefer the grep tool over rg for searching file contents",
            &mut rules,
            &mut seen,
        );
    }
    if has_find {
        add_rule(
            "Prefer the find tool over fd or find for locating files",
            &mut rules,
            &mut seen,
        );
    }
    if has_ls {
        add_rule(
            "Prefer the ls tool over shell ls for listing directories",
            &mut rules,
            &mut seen,
        );
    }

    for &name in selected_tools {
        if let Some(guidelines) = tool_guidelines.get(name) {
            for rule in guidelines {
                add_rule(rule, &mut rules, &mut seen);
            }
        }
    }
    for rule in prompt_guidelines {
        add_rule(rule, &mut rules, &mut seen);
    }
    add_rule("Be concise in your responses", &mut rules, &mut seen);
    add_rule(
        "Show file paths clearly when working with files",
        &mut rules,
        &mut seen,
    );
    rules
        .iter()
        .map(|rule| format!("- {rule}"))
        .collect::<Vec<_>>()
        .join("\n")
}

const DEFAULT_PREAMBLE: &str = "You are an expert coding assistant operating inside kiana, a coding agent harness. You help users by reading files, executing commands, editing code, and writing new files.";

const DEFAULT_DOCS: &str = "Kiana documentation (read only when the user asks about kiana itself, its SDK, extensions, themes, skills, or TUI):
- The installation's documentation and example paths are listed in <docs_paths>
- When reading kiana docs or examples, resolve docs/... under Additional docs and examples/... under Examples, not the current working directory
- When asked about: extensions (docs/extensions.md, examples/extensions/), themes (docs/themes.md), skills (docs/skills.md), prompt templates (docs/prompt-templates.md), TUI components (docs/tui.md), keybindings (docs/keybindings.md), SDK integrations (docs/sdk.md), custom providers (docs/custom-provider.md), adding models (docs/models.md), kiana packages (docs/packages.md), environment variables (docs/environment-variables.md), MCP servers (docs/mcp.md), codemode scripts and non-LLM models such as classifiers and image models (docs/codemode.md)
- When working on kiana topics, read the docs and examples, and follow .md cross-references before implementing
- Always read kiana .md files completely and follow links to related docs (e.g., tui.md for TUI API details)";

static DOCS_PATHS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "- Main documentation: {}\n- Additional docs: {}\n- Examples: {} (extensions, custom tools, SDK)",
        kiana_core::config::get_readme_path().to_string_lossy(),
        kiana_core::config::get_docs_path().to_string_lossy(),
        kiana_core::config::get_examples_path().to_string_lossy(),
    )
});

/// 构造有序、可独立替换的系统提示 section。
///
/// 返回的 map 中，`preamble` 和 [`DYNAMIC_BOUNDARY`] 是裸文本，内容段带 XML 标签。
/// 通过 [`build_system_prompt_state`] 处理强制提示。自定义段名须合法且不能为 `preamble`。
pub fn build_system_prompt_sections(
    input: &BuildSystemPromptOptions,
) -> Result<SystemPromptSections, InvalidSystemPromptSectionName> {
    let options = normalize_build_system_prompt_options(input);
    validate_custom_sections(&options.sections, &["preamble"])?;

    let declared_tools = declared_tools(&options);
    let mut sections = SystemPromptSections::new();
    if let Some(custom_prompt) = options
        .custom_prompt
        .as_ref()
        .filter(|prompt| !prompt.is_empty())
    {
        sections.insert("preamble".into(), custom_prompt.clone());
    } else {
        sections.insert("preamble".into(), DEFAULT_PREAMBLE.into());
        insert_tool_sections(&mut sections, &options, &declared_tools, true);
        sections.insert("docs".into(), DEFAULT_DOCS.into());
        sections.insert("docs_paths".into(), (*DOCS_PATHS).clone());
    }

    insert_dynamic_sections(&mut sections, &options, &declared_tools);
    sections.extend(
        options
            .sections
            .into_iter()
            .filter(|(_, text)| !text.is_empty()),
    );
    sections.insert(DYNAMIC_BOUNDARY.into(), DYNAMIC_BOUNDARY.into());
    sections.sort_by_key(|name, _| section_order(name));
    let trusted = if sections
        .get("docs")
        .is_some_and(|text| text == DEFAULT_DOCS)
    {
        ["docs"].as_slice()
    } else {
        &[]
    };
    wrap_sections(&mut sections, &[], trusted);
    Ok(sections)
}

fn validate_custom_sections(
    sections: &SystemPromptSections,
    reserved: &[&str],
) -> Result<(), InvalidSystemPromptSectionName> {
    // Match JS Object.keys order for the first invalid key.
    let mut names: Vec<_> = sections.keys().collect();
    names.sort_by_key(|name| js_array_index(name).unwrap_or(u64::MAX));
    if let Some(name) = names
        .into_iter()
        .find(|name| !is_valid_section_name(name) || reserved.contains(&name.as_str()))
    {
        return Err(InvalidSystemPromptSectionName { name: name.clone() });
    }
    Ok(())
}

fn declared_tools(options: &NormalizedBuildSystemPromptOptions) -> Vec<&str> {
    options
        .selected_tools
        .iter()
        .filter(|name| !options.hidden_tools.contains(name))
        .map(String::as_str)
        .collect()
}

fn insert_tool_sections(
    sections: &mut SystemPromptSections,
    options: &NormalizedBuildSystemPromptOptions,
    declared_tools: &[&str],
    legacy_format: bool,
) {
    let visible_tools: Vec<_> = declared_tools
        .iter()
        .filter_map(|&name| {
            match options
                .tool_snippets
                .get(name)
                .filter(|text| !text.is_empty())
            {
                Some(snippet) => Some(format!("- {name}: {snippet}")),
                None if legacy_format => None,
                None => Some(format!("- {name}")),
            }
        })
        .collect();
    let mut tools = if visible_tools.is_empty() {
        "(none)".to_string()
    } else {
        visible_tools.join("\n")
    };
    if legacy_format {
        tools.push_str("\n\nIn addition to the tools above, you may have access to other custom tools depending on the project.");
    }
    sections.insert("tools".into(), tools);
    sections.insert(
        "rules".into(),
        build_rules(
            declared_tools,
            &options.tool_guidelines,
            &options.prompt_guidelines,
        ),
    );
}

fn insert_dynamic_sections(
    sections: &mut SystemPromptSections,
    options: &NormalizedBuildSystemPromptOptions,
    declared_tools: &[&str],
) {
    if !options.append_system_prompt.is_empty() {
        sections.insert("addendum".into(), options.append_system_prompt.clone());
    }
    if !options.context_files.is_empty() {
        sections.insert(
            "project_context".into(),
            render_project_context(&options.context_files),
        );
    }

    // Prefer a declared reader. An indirectly callable reader is described without its name.
    let readers = ["read", "bash"];
    let skill_file_read_tool = readers
        .iter()
        .find(|tool| declared_tools.contains(tool))
        .copied()
        .map(SkillReader::from_tool)
        .or_else(|| {
            readers
                .iter()
                .any(|tool| options.selected_tools.iter().any(|name| name == tool))
                .then_some(SkillReader::Indirect)
        });
    if let Some(reader) = skill_file_read_tool
        && !options.skills.is_empty()
    {
        let skills = format_skills_for_prompt(&options.skills, reader);
        let skills = kiana_json::js_string::js_trim(&skills);
        if !skills.is_empty() {
            sections.insert("skills".into(), skills.to_string());
        }
    }

    sections.insert("cwd".into(), options.cwd.replace('\\', "/"));
}

fn wrap_sections(sections: &mut SystemPromptSections, reserved: &[&str], trusted: &[&str]) {
    let active_tags: Vec<_> = sections.keys().cloned().collect();
    for (name, content) in sections {
        if name != DYNAMIC_BOUNDARY && !trusted.contains(&name.as_str()) {
            escape_reserved_markers(content, &active_tags, reserved);
        }
        if name != "preamble" && name != DYNAMIC_BOUNDARY {
            *content = format!("<{name}>\n{content}\n</{name}>");
        }
    }
}

fn escape_reserved_markers(text: &mut String, active: &[String], reserved: &[&str]) {
    static SECTION_TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u:</?([a-z][a-z0-9_-]*)[\t\r\n />])").expect("system prompt tag")
    });
    if text.contains(DYNAMIC_BOUNDARY) {
        *text = text.replace(DYNAMIC_BOUNDARY, &format!("&lt;{}", &DYNAMIC_BOUNDARY[1..]));
    }
    if let std::borrow::Cow::Owned(escaped) = SECTION_TAG.replace_all(text, |tag: &Captures<'_>| {
        let name = &tag[1];
        let names = active
            .iter()
            .map(String::as_str)
            .chain(reserved.iter().copied())
            .chain(["memory", "output_language"]);
        if names
            .into_iter()
            .any(|section| section.eq_ignore_ascii_case(name))
        {
            format!("&lt;{}", &tag[0][1..])
        } else {
            tag[0].to_owned()
        }
    }) {
        *text = escaped;
    }
}

fn section_order(name: &str) -> usize {
    const ORDER: &[&str] = &[
        "preamble",
        "docs",
        "tools",
        "rules",
        DYNAMIC_BOUNDARY,
        "addendum",
        "project_context",
        "skills",
        "cwd",
        "git_status",
        "memory",
        "planning",
        "docs_paths",
    ];
    ORDER
        .iter()
        .position(|&section| section == name)
        .unwrap_or(ORDER.len())
}

/// 完整 prompt 状态：强制 prompt 不透明地放在 `content` 且没有 sections；否则 `content` 为空、
/// 结构化 sections 承载 prompt。
///
/// TS: `system-prompt.ts#buildSystemPromptState`。
///
/// `force_system_prompt` 为 `Some` 时直接返回：即使内容是空串也照用，不校验 section、
/// 不包装标签、不生成 sections；否则 `content` 为空串，结构化结果放在 `sections`。
pub fn build_system_prompt_state(
    input: &BuildSystemPromptOptions,
) -> Result<SystemPromptState, InvalidSystemPromptSectionName> {
    if let Some(force_system_prompt) = &input.force_system_prompt {
        return Ok(SystemPromptState {
            content: force_system_prompt.clone(),
            sections: None,
        });
    }
    Ok(SystemPromptState {
        content: String::new(),
        sections: Some(build_system_prompt_sections(input)?),
    })
}

/// 构造系统提示文本（与 transcript 回放 system 消息的渲染完全一致）。
///
/// TS: `system-prompt.ts#buildSystemPrompt`。
///
/// 实现上先取 [`build_system_prompt_state`]，再把 sections 转成
/// `IndexMap<String, Option<String>>`（全部为 `Some`），交给
/// `kiana_ai::utils::text::get_system_message_text` 渲染：正文在前，各 section 按顺序用
/// 空行连接，空段被过滤。`timestamp` 只是占位，本函数不把它写入会话历史。
pub fn build_system_prompt(
    input: &BuildSystemPromptOptions,
) -> Result<String, InvalidSystemPromptSectionName> {
    let state = build_system_prompt_state(input)?;
    Ok(render_prompt(&state.content, state.sections.as_ref()))
}

fn render_prompt(content: &str, sections: Option<&SystemPromptSections>) -> String {
    let sections = sections.map(|sections| {
        sections
            .iter()
            .map(|(key, value)| (key.clone(), Some(value.clone())))
            .collect()
    });
    let message = SystemMessage {
        role: SystemRole::System,
        content: SystemContent::Text(content.to_string()),
        sections,
        tools_added: None,
        tools_removed: None,
        timestamp: 0,
    };
    get_system_message_text(&message)
}

/// 对比模型当前持有的 sections 与期望 sections，生成 `SystemMessage.sections` patch；
/// 无变化时返回 `None`。`None` 值表示删除该 section。
///
/// TS: `system-prompt.ts#diffSystemPromptSections`。patch 键序：先新增/修改（按 `current`
/// 顺序），再删除（按 `previous` 顺序）。
///
/// `previous` 的值是模型当前持有的内容：`None` 表示该 section 已被删除，`Some(text)` 表示
/// 存在。只有 `Some(相同文本)` 才视为未变；因此“已删除 → 重新出现”也会进 patch。
///
/// patch 的值直接取自 `current`（对非 `preamble` 项已经含 `<name>` 包装），删除项为
/// `None`；调用方按顺序覆盖即可。完全没有变化时返回 `None`，避免发送空更新。
pub fn diff_system_prompt_sections(
    previous: &IndexMap<String, Option<String>>,
    current: &SystemPromptSections,
) -> Option<IndexMap<String, Option<String>>> {
    let mut patch: IndexMap<String, Option<String>> = IndexMap::new();
    for (name, text) in current {
        if previous.get(name) != Some(&Some(text.clone())) {
            patch.insert(name.clone(), Some(text.clone()));
        }
    }
    for name in previous.keys() {
        if !current.contains_key(name) {
            patch.insert(name.clone(), None);
        }
    }
    if patch.is_empty() { None } else { Some(patch) }
}
