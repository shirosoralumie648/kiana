//! Settings accepted by the persistent memory runtime.

use indexmap::IndexMap;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::{FieldSchema, FieldTypeSchema, settings_object};

settings_object! {
    /// Persistent memory settings. A top-level boolean also enables or disables memory.
    pub struct MemorySettings {
        enabled: bool = "enabled",
        auto_extract: bool = "autoExtract",
        root: String = "root",
        user_root: String = "userRoot",
        scopes: MemoryScopesSettings = "scopes",
        limits: MemoryLimitsSettings = "limits",
        recall: MemoryRecallSettings = "recall",
        extraction: MemoryExtractionSettings = "extraction",
        lock_timeout_ms: u64 = "lockTimeoutMs" => FieldSchema::unsigned_integer(100, 60_000),
        redact_secrets: bool = "redactSecrets",
        writes: MemoryWritesSettings = "writes",
    }
}

settings_object! {
    pub struct MemoryScopesSettings {
        user: bool = "user",
        project: bool = "project",
    }
}

settings_object! {
    pub struct MemoryLimitsSettings {
        max_index_lines: u64 = "maxIndexLines" => FieldSchema::unsigned_integer(1, 2_000),
        max_index_bytes: u64 = "maxIndexBytes" => FieldSchema::unsigned_integer(1_024, 1_000_000),
        max_total_bytes: u64 = "maxTotalBytes" => FieldSchema::unsigned_integer(1, 100_000_000),
    }
}

settings_object! {
    pub struct MemoryRecallSettings {
        max_selected: u64 = "maxSelected" => FieldSchema::unsigned_integer(1, 20),
        token_budget: u64 = "tokenBudget" => FieldSchema::unsigned_integer(200, 32_000),
    }
}

settings_object! {
    pub struct MemoryExtractionSettings {
        min_session_age_ms: u64 = "minSessionAgeMs" => FieldSchema::unsigned_integer(0, 604_800_000),
        max_runs_per_day: u64 = "maxRunsPerDay" => FieldSchema::unsigned_integer(1, 144),
        max_bytes_per_day: u64 = "maxBytesPerDay" => FieldSchema::unsigned_integer(1_024, 1_000_000_000),
    }
}

settings_object! {
    pub struct MemoryWritesSettings {
        require_approval: bool = "requireApproval",
        remember_approval: bool = "rememberApproval",
        auto_approve_sources: Vec<String> = "autoApproveSources" => FieldSchema::array(FieldSchema::enum_of(&["extraction", "tool"])),
    }
}

pub(super) fn memory_schema() -> FieldSchema {
    FieldSchema::union([FieldSchema::boolean(), MemorySettings::schema()])
}
