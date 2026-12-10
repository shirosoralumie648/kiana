//! Keep the configured MCP server section stable while remote instructions arrive and change.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use indexmap::indexmap;
use kiana_ai::types::UserContent;
use kiana_core::mcp_servers::mcp_namespace;
use kiana_ext_api::events::{
    BeforeAgentStartEventResult, ExtensionEventKind, ExtensionEventResult,
};
use kiana_ext_api::types::CustomMessagePayload;

use crate::builtins::mcp::runtime::ServerState;

use super::connection::wait_for_direct_servers;
use super::lifecycle::standard_handler;
use super::prompts::escape_mcp_prompt_text;
use super::server_section::{MCP_SERVERS_SECTION, render_servers_section};
use super::text::{truncate_text, utf16_len};
use super::tool_registration::sort_registered_mcp_declarations;
use super::{LocalOnly, McpServerListing, SharedState, lock};

const MAX_INSTRUCTION_UPDATE_CHARS: usize = 8192;
const MAX_INSTRUCTION_BODY_CHARS: i64 = 4096;
const INSTRUCTIONS_INTRO: &str = "Updated MCP server instructions supplied by the named servers:";

pub(super) fn install_prompt_updates(
    local: Rc<LocalOnly>,
    state: SharedState,
    startup_wait_ms: u64,
) {
    let kiana = local.api();
    let _ = kiana.on(
        ExtensionEventKind::BeforeAgentStart,
        standard_handler(move |_, ctx| {
            let local = Rc::clone(&local);
            let state = Arc::clone(&state);
            async move {
                wait_for_direct_servers(&local, &state, ctx.as_ref(), startup_wait_ms).await;
                let Some(api) = local.live_api() else {
                    return Ok(None);
                };
                sort_registered_mcp_declarations(&api, &state);
                let (listings, instructions) = prompt_snapshot(&state);
                let message = instruction_update(
                    &mut local.announced_instructions.borrow_mut(),
                    &listings,
                    instructions,
                );
                Ok(Some(ExtensionEventResult::BeforeAgentStart(
                    BeforeAgentStartEventResult {
                        message,
                        system_prompt_sections: Some(indexmap! {
                            MCP_SERVERS_SECTION.to_string() => render_servers_section(&listings),
                        }),
                        ..Default::default()
                    },
                )))
            }
        }),
    );
}

type Instructions = Vec<(String, Option<String>)>;

fn prompt_snapshot(state: &SharedState) -> (Vec<McpServerListing>, Instructions) {
    let state = lock(state);
    let mut listings = Vec::new();
    let mut instructions = Vec::new();
    for server in state.servers.iter().filter(|server| server.is_available()) {
        listings.push(McpServerListing {
            entry: server.entry.clone(),
            connection: None,
        });
        if let Some(connection) = server.connection.as_ref()
            && connection.state() == ServerState::Connected
        {
            instructions.push((server.entry.name.clone(), connection.instructions()));
        }
    }
    (listings, instructions)
}

fn instruction_update(
    announced: &mut HashMap<String, String>,
    listings: &[McpServerListing],
    mut instructions: Instructions,
) -> Option<CustomMessagePayload> {
    let available: HashSet<_> = listings.iter().map(|server| &server.entry.name).collect();
    announced.retain(|server, _| available.contains(server));
    instructions.sort_by_cached_key(|(server, _)| (mcp_namespace(server), server.clone()));

    let mut content = INSTRUCTIONS_INTRO.to_owned();
    let mut cost = utf16_len(&content);
    for (server, instruction) in instructions {
        let instruction = instruction.filter(|text| !text.trim().is_empty());
        if announced.get(&server) == instruction.as_ref() {
            continue;
        }
        let namespace = escape_mcp_prompt_text(&mcp_namespace(&server));
        let text = match instruction.as_deref() {
            Some(text) => truncate_text(&escape_mcp_prompt_text(text), MAX_INSTRUCTION_BODY_CHARS),
            None => "Instructions cleared by the server.".to_owned(),
        };
        let entry = format!(
            "\n<mcp_server_instructions server=\"{namespace}\">{text}</mcp_server_instructions>"
        );
        let entry_cost = utf16_len(&entry);
        if cost + entry_cost > MAX_INSTRUCTION_UPDATE_CHARS {
            continue;
        }
        content.push_str(&entry);
        cost += entry_cost;
        if let Some(instruction) = instruction {
            announced.insert(server, instruction);
        } else {
            announced.remove(&server);
        }
    }
    (content.len() > INSTRUCTIONS_INTRO.len()).then(|| CustomMessagePayload {
        custom_type: "mcp-instructions".to_owned(),
        content: UserContent::Text(content),
        display: false,
        details: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::mcp::config::McpServerEntry;
    use serde_json::json;

    fn listing(name: &str) -> McpServerListing {
        McpServerListing {
            entry: McpServerEntry {
                name: name.to_owned(),
                config: kiana_core::mcp_servers::validate_mcp_server_config(
                    name,
                    &json!({"command": "mock"}),
                )
                .unwrap(),
                source: "test".to_owned(),
                scope: None,
                override_: None,
            },
            connection: None,
        }
    }

    #[test]
    fn only_changed_instructions_are_emitted_and_cleared() {
        let listings = [listing("beta"), listing("alpha")];
        let mut announced = HashMap::new();
        let snapshot = vec![
            ("beta".to_owned(), Some("Second".to_owned())),
            ("alpha".to_owned(), Some("First <details>".to_owned())),
        ];
        let result = instruction_update(&mut announced, &listings, snapshot.clone()).unwrap();
        let UserContent::Text(text) = result.content else {
            panic!("expected text");
        };
        assert!(text.contains("First &lt;details&gt;"));
        assert!(text.find("mcp__alpha").unwrap() < text.find("mcp__beta").unwrap());
        assert!(instruction_update(&mut announced, &listings, snapshot).is_none());

        let changed = vec![
            ("beta".to_owned(), None),
            ("alpha".to_owned(), Some("Refreshed".to_owned())),
        ];
        let result = instruction_update(&mut announced, &listings, changed.clone()).unwrap();
        let UserContent::Text(text) = result.content else {
            panic!("expected text");
        };
        assert!(text.contains("Refreshed"));
        assert!(text.contains("Instructions cleared by the server."));
        assert!(instruction_update(&mut announced, &listings, changed).is_none());
    }
}
