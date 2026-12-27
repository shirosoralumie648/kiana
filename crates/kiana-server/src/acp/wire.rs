//! Decodes ACP requests and negotiates the peer's protocol version.

use std::path::PathBuf;

use agent_client_protocol::{Error, Result};
use agent_client_protocol_schema::{ProtocolVersion, v1 as schema};
use kiana_ai::types::ImageContent;
use kiana_ext_api::events::InputSource;
use kiana_session::agent_session::PromptOptions;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Version {
    V1,
    V2,
}

pub(super) fn parse<T: DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|error| invalid(error.to_string()))
}

pub(super) fn invalid(message: impl Into<String>) -> Error {
    Error::invalid_params().data(message.into())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Initialize {
    protocol_version: ProtocolVersion,
    info: Option<schema::Implementation>,
}

pub(super) fn initialize(value: Value) -> Result<(Version, Value)> {
    let request = parse::<Initialize>(value)?;
    let info = schema::Implementation::new("kiana", env!("CARGO_PKG_VERSION"));
    match request.protocol_version.as_u16() {
        0 => Err(Error::new(-32022, "Unsupported protocol version")),
        2.. if request.info.is_some() => Ok((
            Version::V2,
            json!({"protocolVersion": 2, "info": info, "capabilities": {
                "session": {"prompt": {"image": true}}
            }}),
        )),
        2.. => Err(invalid("info is required when requesting ACP v2")),
        _ => Ok((
            Version::V1,
            json!(
                schema::InitializeResponse::new(ProtocolVersion::V1)
                    .agent_info(info)
                    .agent_capabilities(
                        schema::AgentCapabilities::new()
                            .prompt_capabilities(schema::PromptCapabilities::new().image(true))
                    )
            ),
        )),
    }
}

// ACP 5.6.1 gates its typed v2 API behind an optional dependency feature.
// These payloads cover the v2 baseline on its version-neutral SDK connection.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionSetup {
    pub cwd: PathBuf,
    pub session_id: Option<schema::SessionId>,
    pub mcp_servers: Option<Vec<Value>>,
    pub system_prompt: Option<Value>,
    pub replay_from: Option<Value>,
}

impl SessionSetup {
    /// Requires an absolute workspace path and rejects unsupported client-supplied configuration.
    pub fn validate(&self) -> Result<()> {
        if !self.cwd.is_absolute() {
            return Err(invalid("cwd must be an absolute path"));
        }
        if self
            .mcp_servers
            .as_ref()
            .is_some_and(|servers| !servers.is_empty())
        {
            return Err(invalid("client MCP servers are unavailable"));
        }
        if self.system_prompt.is_some() {
            return Err(invalid("client system prompts are unavailable"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ListSessions {
    pub cwd: Option<PathBuf>,
    pub cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionTarget {
    pub session_id: schema::SessionId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Prompt {
    pub session_id: schema::SessionId,
    pub prompt: Vec<schema::ContentBlock>,
    pub idempotency_key: Option<String>,
}

impl Prompt {
    /// Builds a session turn from supported ACP content blocks and validates any v2 idempotency key.
    pub fn into_turn(self, version: Version) -> Result<Turn> {
        let mut text = Vec::new();
        let mut images = Vec::new();
        if self.prompt.is_empty() {
            return Err(invalid("prompt must contain content"));
        }
        if version == Version::V2
            && self
                .idempotency_key
                .as_ref()
                .is_some_and(|key| key.is_empty() || key.chars().count() > 255)
        {
            return Err(invalid("idempotencyKey must contain 1 to 255 characters"));
        }
        for block in &self.prompt {
            match block {
                schema::ContentBlock::Text(content) => text.push(content.text.clone()),
                schema::ContentBlock::Image(content) => images.push(ImageContent {
                    data: content.data.clone(),
                    mime_type: content.mime_type.clone(),
                    ..Default::default()
                }),
                schema::ContentBlock::ResourceLink(content) => {
                    let mut line = format!("{} ({})", content.name, content.uri);
                    if let Some(description) = &content.description {
                        line.push('\n');
                        line.push_str(description);
                    }
                    text.push(line)
                }
                schema::ContentBlock::Resource(content) => match &content.resource {
                    schema::EmbeddedResourceResource::TextResourceContents(resource) => {
                        text.push(format!("[file: {}]\n{}", resource.uri, resource.text))
                    }
                    schema::EmbeddedResourceResource::BlobResourceContents(_) => {
                        return Err(invalid("embedded blob resources are not supported"));
                    }
                    _ => return Err(invalid("unsupported embedded resource")),
                },
                _ => return Err(invalid("unsupported prompt content block")),
            }
        }
        let idempotency_key = self.idempotency_key.filter(|_| version == Version::V2);
        let digest = if idempotency_key.is_some() {
            let prompt =
                serde_json::to_value(&self.prompt).map_err(|error| invalid(error.to_string()))?;
            let content = kiana_session::work_d0::canonical_json_string(&prompt);
            Sha256::digest(content.as_bytes()).into()
        } else {
            [0; 32]
        };
        Ok(Turn {
            text: text.join("\n"),
            options: PromptOptions {
                source: Some(InputSource::Rpc),
                images: (!images.is_empty()).then_some(images),
                ..Default::default()
            },
            content: self.prompt,
            idempotency_key,
            digest,
        })
    }
}

pub(super) struct Turn {
    pub text: String,
    pub options: PromptOptions,
    pub content: Vec<schema::ContentBlock>,
    pub idempotency_key: Option<String>,
    pub digest: [u8; 32],
}
