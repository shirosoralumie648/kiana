//! Cloud opt-ins are parsed here for validation and documentation. Only the
//! user's settings file may authorize sending actual content.
use indexmap::IndexMap;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::{FieldSchema, FieldTypeSchema, settings_enum, settings_object};

settings_enum! {
    #[derive(Default)]
    pub enum BackupScope {
        #[default]
        Sessions = "sessions",
        SessionsAndArtifacts = "sessionsAndArtifacts",
        Projects = "projects",
    }
}

settings_enum! {
    #[derive(Default)]
    pub enum BackupContent {
        #[default]
        Text = "text",
        Full = "full",
    }
}

settings_object! {
    pub struct BackupSettings {
        enabled: bool = "enabled",
        scope: BackupScope = "scope",
        content: BackupContent = "content",
        include_thinking: bool = "includeThinking",
        projects: Vec<String> = "projects",
        artifacts: Vec<String> = "artifacts",
    }
}

settings_object! {
    pub struct PmSettings {
        location: String = "location",
    }
}
