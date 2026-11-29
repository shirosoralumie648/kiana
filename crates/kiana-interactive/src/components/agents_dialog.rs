use kiana_session::agent_definition::{
    AgentDefinitionLoadReport, AgentDefinitionSource, AgentModel,
};
use kiana_session::panel_commands::sanitize_status_text;
use kiana_session::subagent::canonical_tool::ToolSelection;

pub(crate) fn agent_rows(report: AgentDefinitionLoadReport) -> Vec<String> {
    let mut rows: Vec<_> = report
        .definitions
        .iter()
        .filter(|agent| agent.source != AgentDefinitionSource::Builtin)
        .map(|agent| {
            let model = match &agent.model {
                AgentModel::Inherit => "inherit",
                AgentModel::Named(name) => name,
            };
            let tools = match &agent.tools {
                None | Some(ToolSelection::All) => "all".to_owned(),
                Some(ToolSelection::Tools(patterns)) => patterns
                    .iter()
                    .map(|pattern| pattern.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            sanitize_status_text(&format!(
                "{} · {} · model {model} · tools {tools}",
                agent.name,
                agent.source.as_str()
            ))
        })
        .collect();
    if rows.is_empty() {
        rows.push("No agents found".to_owned());
    }
    rows.extend(
        report
            .errors
            .iter()
            .map(|error| sanitize_status_text(&error.to_string())),
    );
    rows
}
