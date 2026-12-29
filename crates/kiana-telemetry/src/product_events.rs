//! The complete product analytics wire contract. Kept separate from traces,
//! spans and user-defined attributes. Both the local queue and Worker ingress
//! validate this exact allowlist before serializing or storing any events.
//!
//! No free-form text, identity, address, tool arguments, path, timestamp or
//! installation identifier is representable. Unrecognized providers and
//! protocols are classified locally before an event can be constructed.

use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u8 = 1;
pub const RELEASE_SCHEMA_VERSION: u8 = 2;
pub const MAX_BATCH: usize = 64;
pub const MAX_STACK: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProductBatch {
    pub version: u8,
    pub events: Vec<ProductEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
}

impl ProductBatch {
    pub fn new(events: Vec<ProductEvent>) -> Result<Self, &'static str> {
        let batch = Self {
            version: SCHEMA_VERSION,
            events,
            release: None,
        };
        batch.validate()?;
        Ok(batch)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !matches!(self.version, SCHEMA_VERSION | RELEASE_SCHEMA_VERSION)
            || (self.version == SCHEMA_VERSION && self.release.is_some())
        {
            return Err("unsupported product event schema");
        }
        if !(1..=MAX_BATCH).contains(&self.events.len()) {
            return Err("expected 1 to 64 product events");
        }
        self.events.iter().try_for_each(ProductEvent::validate)
    }

    pub fn with_release(&self, version: &str) -> Self {
        let mut batch = self.clone();
        batch.version = RELEASE_SCHEMA_VERSION;
        batch.release = Some(normalize_release(version).to_owned());
        batch
    }

    pub fn release_bucket(&self) -> &str {
        self.release.as_deref().map_or("other", normalize_release)
    }

    /// Use the same bytes for local inspection and for the network body.
    pub fn json(&self) -> Result<String, &'static str> {
        self.validate()?;
        let value = serde_json::to_value(self).map_err(|_| "cannot encode product events")?;
        Ok(kiana_json::js_object::stringify(&value))
    }
}

/// Only canonical three-component numeric versions are analytics dimensions.
pub fn normalize_release(raw: &str) -> &str {
    if raw.len() > 17 {
        return "other";
    }
    let parts: Vec<_> = raw.split('.').collect();
    if parts.len() == 3
        && parts.iter().all(|part| {
            part.parse::<u16>()
                .is_ok_and(|number| number.to_string() == *part)
        })
    {
        return raw;
    }
    "other"
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "event",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ProductEvent {
    Install {
        os: Platform,
    },
    FirstTurn {
        duration_ms: u32,
    },
    Command {
        command: Command,
        count: u32,
    },
    Error {
        category: Category,
    },
    Crash {
        stack: Vec<FrameId>,
        /// 正式版构建编号（编译期注入），对应一份 Release 附件里的符号包。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        build_id: Option<String>,
    },
    Session {
        duration_ms: u32,
        turns: u32,
    },
    Tool {
        count: u32,
    },
    Provider {
        provider: Provider,
        protocol: Protocol,
    },
}

impl ProductEvent {
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Crash { stack, build_id } => {
                if stack.len() > MAX_STACK {
                    return Err("too many crash frames");
                }
                if build_id.as_deref().is_some_and(|id| !valid_build_id(id)) {
                    return Err("invalid build identifier");
                }
                Ok(())
            }
            Self::Command { count: 0, .. } | Self::Tool { count: 0 } => Err("zero event count"),
            _ => Ok(()),
        }
    }

    pub fn channel(provider: &str, protocol: &str) -> Self {
        let provider = match provider {
            "openai" | "openai-codex" => Provider::Openai,
            "anthropic" => Provider::Anthropic,
            "google" | "google-vertex" => Provider::Google,
            "azure" | "azure-openai" => Provider::Azure,
            "openrouter" => Provider::Openrouter,
            "deepseek" => Provider::Deepseek,
            "local" | "ollama" | "lmstudio" => Provider::Local,
            _ => Provider::Other,
        };
        let protocol = match protocol {
            "openai-completions" => Protocol::OpenaiCompletions,
            "openai-responses" => Protocol::OpenaiResponses,
            "anthropic-messages" => Protocol::AnthropicMessages,
            "google-generative-ai" => Protocol::GoogleGenerativeAi,
            _ => Protocol::Other,
        };
        Self::Provider { provider, protocol }
    }
}

/// Build identifiers are a single safe token (no path separators, spaces or
/// user text), at most 64 characters, starting with an ASCII letter or digit.
pub fn valid_build_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
}

/// One crash frame, always 16 lowercase hex digits on the wire.
///
/// With a `buildId`, the value is the u64 big-endian encoding of the frame's
/// offset from the main module's load base (runtime address minus load base).
/// Builds without an injected build id (dev/test builds) still record these
/// offsets but omit `buildId`, so they cannot be matched to a symbol bundle.
/// Legacy events recorded before that change carry the first eight bytes of
/// the SHA-256 of a function symbol instead. Neither is a raw address or a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FrameId(pub [u8; 8]);

impl FrameId {
    pub fn from_offset(offset: u64) -> Self {
        Self(offset.to_be_bytes())
    }

    pub fn as_offset(self) -> u64 {
        u64::from_be_bytes(self.0)
    }
}

impl TryFrom<String> for FrameId {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() != 16 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("invalid frame identifier");
        }
        u64::from_str_radix(&value, 16)
            .map(|id| Self(id.to_be_bytes()))
            .map_err(|_| "invalid frame identifier")
    }
}

impl From<FrameId> for String {
    fn from(value: FrameId) -> String {
        format!("{:016x}", u64::from_be_bytes(value.0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Linux,
    Macos,
    Windows,
    Other,
}

impl Platform {
    pub fn current() -> Self {
        match std::env::consts::OS {
            "linux" => Self::Linux,
            "macos" => Self::Macos,
            "windows" => Self::Windows,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Command {
    Chat,
    Work,
    Model,
    Settings,
    Help,
    Auth,
    Session,
    Tool,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Auth,
    Network,
    Timeout,
    Quota,
    Model,
    Tool,
    Permission,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Openai,
    Anthropic,
    Google,
    Azure,
    Openrouter,
    Deepseek,
    Local,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Protocol {
    OpenaiCompletions,
    OpenaiResponses,
    AnthropicMessages,
    GoogleGenerativeAi,
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_published_event_fields_can_cross_the_boundary() {
        use ProductEvent as E;
        let batch = ProductBatch::new(vec![
            E::Install {
                os: Platform::Macos,
            },
            E::FirstTurn { duration_ms: 10 },
            E::Command {
                command: Command::Chat,
                count: 2,
            },
            E::Error {
                category: Category::Auth,
            },
            E::Crash {
                stack: vec![FrameId([0xaf; 8])],
                build_id: None,
            },
            E::Session {
                duration_ms: 210,
                turns: 1,
            },
            E::Tool { count: 4 },
            E::channel("openai", "openai-responses"),
            E::channel(
                "account@example.com/sk-secret",
                "https://my.private.domain/v1",
            ),
        ])
        .unwrap();
        let text = batch.json().unwrap();
        assert_eq!(serde_json::from_str::<ProductBatch>(&text).unwrap(), batch);
        let allowed = json!({
            "version":1,
            "events": [
                {"event":"install","os":"macos"},
                {"event":"first_turn","durationMs":10},
                {"event":"command","command":"chat","count":2},
                {"event":"error","category":"auth"},
                {"event":"crash","stack":["afafafafafafafaf"]},
                {"event":"session","durationMs":210,"turns":1},
                {"event":"tool","count":4},
                {"event":"provider","provider":"openai","protocol":"openai-responses"},
                {"event":"provider","provider":"other","protocol":"other"}
            ]
        });
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            allowed
        );
        for event in allowed["events"].as_array().unwrap() {
            for key in [
                "prompt", "answer", "file", "content", "path", "text", "key", "address", "args",
                "url",
            ] {
                let mut invalid = event.clone();
                invalid[key] = json!("/private/project/sk-secret");
                assert!(serde_json::from_value::<ProductEvent>(invalid).is_err());
            }
        }
    }

    #[test]
    fn release_schema_preserves_legacy_and_normalizes_unknown_versions() {
        let batch = ProductBatch::new(vec![ProductEvent::Tool { count: 1 }]).unwrap();
        assert!(!batch.json().unwrap().contains("release"));
        let stable = batch.with_release("2.4.12");
        assert_eq!(stable.version, RELEASE_SCHEMA_VERSION);
        assert_eq!(stable.release_bucket(), "2.4.12");
        for value in [
            "2.4.12-alpha",
            "02.4.1",
            "1.2.3+stuff",
            "/home/private",
            "1.2",
        ] {
            assert_eq!(batch.with_release(value).release_bucket(), "other");
        }
    }

    #[test]
    fn invalid_batches_and_injected_text_never_send() {
        for event in [
            json!({"event":"provider","provider":"sk-secret","protocol":"other"}),
            json!({"event":"command","command":"/bash whoami","count":1}),
            json!({"event":"crash","stack":["/project/main.rs:4"]}),
            json!({"event":"tool","count":-1}),
            json!({"event":"raw","payload":"secret"}),
        ] {
            assert!(serde_json::from_value::<ProductEvent>(event).is_err());
        }
        assert!(ProductBatch::new(vec![]).is_err());
        assert!(ProductBatch::new(vec![ProductEvent::Tool { count: 0 }]).is_err());
        assert!(ProductBatch::new(vec![ProductEvent::Tool { count: 1 }; MAX_BATCH + 1]).is_err());
        assert!(
            ProductBatch::new(vec![ProductEvent::Crash {
                stack: vec![FrameId([0; 8]); MAX_STACK + 1],
                build_id: None,
            }])
            .is_err()
        );
        assert!(
            ProductBatch {
                version: 3,
                events: vec![ProductEvent::Tool { count: 1 }],
                release: None
            }
            .json()
            .is_err()
        );
    }
}
