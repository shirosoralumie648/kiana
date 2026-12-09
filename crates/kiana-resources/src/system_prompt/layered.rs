use std::sync::LazyLock;

use indexmap::IndexMap;
use kiana_ai::utils::estimate::estimate_text_tokens;
use kiana_ext_api::system_prompt::{BuildSystemPromptOptions, NormalizedBuildSystemPromptOptions};
use regex::{Captures, Regex};

use super::{
    CacheTier, DEFAULT_DOCS, DOCS_PATHS, DYNAMIC_BOUNDARY, InvalidSystemPromptSectionName,
    OutputLanguage, SystemPromptSections, declared_tools, insert_dynamic_sections,
    insert_tool_sections, normalize_build_system_prompt_options, render_prompt, templates,
    validate_custom_sections, wrap_sections,
};

const SECTION_ORDER: &[(&str, u8)] = &[
    ("mode_contract", 1),
    ("truth_and_cockpit", 2),
    ("tools", 3),
    ("rules", 3),
    ("docs", 3),
    (DYNAMIC_BOUNDARY, 0),
    ("role_template", 4),
    ("role_charter", 4),
    ("workflow_node", 4),
    ("addendum", 4),
    ("output_language", 4),
    ("project_context", 5),
    ("skills", 6),
    ("cwd", 7),
    ("git_status", 7),
    ("memory", 7),
    ("planning", 7),
    ("docs_paths", 7),
];

const RESERVED_SECTIONS: &[&str] = &[
    "preamble",
    "mode_contract",
    "truth_and_cockpit",
    "tools",
    "rules",
    "docs",
];

/// The host-selected mode. A compiled prompt has exactly one mode contract.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PromptMode {
    #[default]
    AgentPrecision,
    WorkMasterPm,
    WorkSubPm,
    IndependentVerifier,
}

impl PromptMode {
    /// Select the locked prompt contract for a host-defined role.
    pub fn for_role(role_id: &str) -> Self {
        match role_id {
            "master-pm" => Self::WorkMasterPm,
            "sub-pm" => Self::WorkSubPm,
            "verifier" => Self::IndependentVerifier,
            _ => Self::AgentPrecision,
        }
    }

    /// Returns the locked, host-authored instructions for this mode.
    pub fn contract(self) -> &'static str {
        match self {
            Self::AgentPrecision => templates::AGENT_PRECISION,
            Self::WorkMasterPm => templates::WORK_MASTER_PM,
            Self::WorkSubPm => templates::WORK_SUB_PM,
            Self::IndependentVerifier => templates::INDEPENDENT_VERIFIER,
        }
    }
}

/// Token estimate for a rendered section, including its wrapper but excluding inter-section spacing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSectionEstimate {
    pub name: String,
    pub layer: u8,
    pub cache_tier: CacheTier,
    pub estimated_tokens: u64,
}

/// A model-ready system prompt and its ordered sections for Context X-Ray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayeredSystemPrompt {
    pub content: String,
    pub sections: SystemPromptSections,
    pub section_estimates: Vec<PromptSectionEstimate>,
}

/// Compiles a mode-selected prompt. `input.sections` supplies dynamic context such as `role_template`,
/// `role_charter` (already validated by the host), and `workflow_node`. The legacy custom and force
/// prompt fields supply addendum content in mode-selected prompts. Static section names are reserved.
/// `output_language` defaults to automatic language selection and can supply a rendered language rule.
/// Work and delegated prompts list tools only when the host supplies their selected tool names.
/// Reuse the mode, visible tools, and tool rules across turns to reuse the static prefix byte-for-byte.
pub fn build_layered_system_prompt(
    mode: PromptMode,
    input: &BuildSystemPromptOptions,
) -> Result<LayeredSystemPrompt, InvalidSystemPromptSectionName> {
    let include_docs = matches!(mode, PromptMode::AgentPrecision | PromptMode::WorkMasterPm);
    build_layered(mode, input, include_docs)
}

/// Compiles a delegated prompt with the same locked contracts and without the main interaction docs.
pub fn build_delegated_system_prompt(
    mode: PromptMode,
    input: &BuildSystemPromptOptions,
) -> Result<LayeredSystemPrompt, InvalidSystemPromptSectionName> {
    build_layered(mode, input, false)
}

fn build_layered(
    mode: PromptMode,
    input: &BuildSystemPromptOptions,
    include_docs: bool,
) -> Result<LayeredSystemPrompt, InvalidSystemPromptSectionName> {
    let mut options = normalize_build_system_prompt_options(input);
    validate_custom_sections(&options.sections, RESERVED_SECTIONS)?;
    if input.selected_tools.is_none() && (mode != PromptMode::AgentPrecision || !include_docs) {
        options.selected_tools.clear();
    }
    filter_tool_references(&mut options);
    let declared_tools = declared_tools(&options);
    let mut sections = SystemPromptSections::new();
    sections.insert("mode_contract".into(), mode.contract().into());
    sections.insert(
        "truth_and_cockpit".into(),
        templates::TRUTH_AND_COCKPIT.into(),
    );
    insert_tool_sections(&mut sections, &options, &declared_tools, false);
    if include_docs {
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
    sections
        .entry("output_language".into())
        .or_insert_with(|| OutputLanguage::default().system_rule());
    if let Some(addendum) = options
        .force_system_prompt
        .or(options.custom_prompt)
        .filter(|text| !text.is_empty())
    {
        let text = sections.entry("addendum".into()).or_default();
        *text = if text.is_empty() {
            addendum
        } else {
            format!("{addendum}\n\n{text}")
        };
    }

    for (name, text) in &mut sections {
        if name != "mode_contract" && name != "truth_and_cockpit" {
            escape_reserved_markers(text);
        }
    }
    sections.insert(DYNAMIC_BOUNDARY.into(), DYNAMIC_BOUNDARY.into());
    order_layered_prompt_sections(&mut sections);
    wrap_sections(&mut sections);

    let section_estimates = sections
        .iter()
        .filter_map(|(name, text)| {
            Some(PromptSectionEstimate {
                name: name.clone(),
                layer: SECTION_ORDER
                    .get(section_index(name))
                    .map_or(7, |(_, layer)| *layer),
                cache_tier: CacheTier::for_section(name)?,
                estimated_tokens: estimate_text_tokens(text),
            })
        })
        .collect();
    let content = render_prompt("", Some(&sections));
    Ok(LayeredSystemPrompt {
        content,
        sections,
        section_estimates,
    })
}

/// Orders a layered section map for rendering, including after merging saved section updates.
pub fn order_layered_prompt_sections<T>(sections: &mut IndexMap<String, T>) {
    sections.sort_by_key(|name, _| section_index(name));
}

fn section_index(name: &str) -> usize {
    SECTION_ORDER
        .iter()
        .position(|(section, _)| *section == name)
        .unwrap_or(SECTION_ORDER.len())
}

fn escape_reserved_markers(text: &mut String) {
    static LOCKED_TAG: LazyLock<Regex> = LazyLock::new(|| {
        let names = [RESERVED_SECTIONS, &["output_language"]].concat().join("|");
        Regex::new(&format!(r"(?i)</?(?:{names})[\t\r\n />]")).expect("locked tags regex")
    });
    if text.contains(DYNAMIC_BOUNDARY) {
        *text = text.replace(
            DYNAMIC_BOUNDARY,
            "&lt;!-- KIANA_SYSTEM_PROMPT_DYNAMIC_BOUNDARY -->",
        );
    }
    if let std::borrow::Cow::Owned(escaped) =
        LOCKED_TAG.replace_all(text, |tags: &Captures<'_>| format!("&lt;{}", &tags[0][1..]))
    {
        *text = escaped;
    }
}

fn filter_tool_references(options: &mut NormalizedBuildSystemPromptOptions) {
    let hidden_names: Vec<_> = options
        .hidden_tools
        .iter()
        .filter(|name| !name.is_empty())
        .map(|name| name.to_ascii_lowercase())
        .collect();
    if hidden_names.is_empty() {
        return;
    }
    // Tool-owned metadata can refer to other registrations. Keep a visible tool's declaration
    // while dropping unsafe guidance about a hidden tool.
    for snippet in options.tool_snippets.values_mut() {
        if mentions_hidden_tool(snippet, &hidden_names) {
            *snippet = "Available to this role.".into();
        }
    }
    for guidelines in options.tool_guidelines.values_mut() {
        guidelines.retain(|rule| !mentions_hidden_tool(rule, &hidden_names));
    }
    options
        .prompt_guidelines
        .retain(|rule| !mentions_hidden_tool(rule, &hidden_names));
}

fn mentions_hidden_tool(text: &str, hidden_names: &[String]) -> bool {
    let text = text.to_ascii_lowercase();
    let identifier_byte = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    hidden_names.iter().any(|name| {
        text.match_indices(name).any(|(start, name)| {
            let bytes = text.as_bytes();
            let previous = start.checked_sub(1).and_then(|index| bytes.get(index));
            let next = bytes.get(start + name.len());
            !previous.is_some_and(identifier_byte) && !next.is_some_and(identifier_byte)
        })
    })
}

#[test]
fn pm_roles_use_their_locked_contracts() {
    assert_eq!(PromptMode::for_role("sub-pm"), PromptMode::WorkSubPm);
    assert_eq!(PromptMode::for_role("master-pm"), PromptMode::WorkMasterPm);
    assert_eq!(
        PromptMode::for_role("verifier"),
        PromptMode::IndependentVerifier
    );
    assert_eq!(PromptMode::for_role("custom"), PromptMode::AgentPrecision);
}
