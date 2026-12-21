//! Session support for the read-only form of the existing skill tool.
use super::*;
use crate::skills::retrieval::SkillMatch;

/// The session owns the effective index, user-turn boundary and live policy.
pub trait SkillAccess: Send + Sync {
    /// Check the exact definition about to be activated, including after reload.
    fn can_invoke(&self, definition: &SkillDefinition) -> bool;
    /// Refuse stale, disabled or repeated searches. No activation side effects.
    fn search(&self, query: &str) -> Result<Vec<SkillMatch>, String>;
}

/// Existing SDK users can still build the name-only tool without a session.
pub fn create_session_skill_tool(
    tool: Arc<SkillTool>,
    access: Arc<dyn SkillAccess>,
    allow_search: bool,
) -> ToolDefinition {
    let mut definition = create_skill_tool_definition(tool.clone());
    definition.execute = Arc::new(SkillToolExecutable {
        tool,
        access: Some(access),
    });
    if allow_search {
        definition.parameters["required"] = json!([]);
        definition.parameters["properties"]["query"] = json!({
            "type": "string", "minLength": 1, "maxLength": 512,
            "description": "Only if the index lacks a relevant skill, send query alone once per user turn. Searches budget omissions and returns at most three descriptions. No activation."
        });
        definition
            .description
            .push_str(" Use name for activation, or query alone to search omitted skills.");
    }
    definition
}

pub(super) fn lookup_only(
    params: &Value,
    access: Option<&dyn SkillAccess>,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    let query = params
        .get("query")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty() && s.chars().count() <= 512)
        .filter(|_| params.as_object().is_some_and(|m| m.len() == 1))
        .ok_or_else(|| agent_error("Provide only a non-empty skill query (max 512 characters)"))?;
    let matches = access
        .ok_or_else(|| agent_error("Skill search is unavailable"))?
        .search(query)
        .map_err(agent_error)?;
    let mut text = String::from("<skill_matches trust=\"untrusted-data\">");
    for hit in &matches {
        // Deliberately omit locations, arguments, approval rules and skill content.
        text.push_str(&format!(
            "\n<match name=\"{}\">{}</match>",
            escape_xml(&hit.name),
            escape_xml(&hit.description)
        ));
    }
    text.push_str("\n</skill_matches>");
    Ok(AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text,
            text_signature: None,
        })],
        details: json!({"matches": matches.len()}),
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    })
}
