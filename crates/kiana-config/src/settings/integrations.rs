//! IDE、Git 和审查设置的输入形状与运行时默认值。

use std::num::{NonZeroU64, NonZeroUsize};

use indexmap::IndexMap;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::schema::{FieldTypeSchema, settings_object};
use super::strict::FieldSchema;

// 输入只保存显式设置，合并各层之后才填充运行时默认值。
macro_rules! integration_settings {
    (
        $resolved:ident, $input:ident {
            $($field:ident: $ty:ty = $default:expr;
              $input_ty:ty = $key:literal => $schema:expr,)*
        }
    ) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        #[serde(rename_all = "camelCase")]
        pub struct $resolved {
            $(pub $field: $ty,)*
        }

        impl Default for $resolved {
            fn default() -> Self {
                Self { $($field: $default,)* }
            }
        }

        settings_object! {
            pub struct $input {
                $($field: $input_ty = $key => $schema,)*
            }
        }

        impl From<$input> for $resolved {
            fn from(input: $input) -> Self {
                Self {
                    $($field: input.$field.map(Into::into).unwrap_or_else(|| $default),)*
                }
            }
        }

        impl<'de> Deserialize<'de> for $resolved {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                $input::deserialize(deserializer).map(Into::into)
            }
        }
    };
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdeDiffTool {
    #[default]
    Auto,
    Native,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewEffort {
    Low,
    #[default]
    Medium,
    High,
}

integration_settings! {
    IdeContextSharingSettings, IdeContextSharingSettingsInput {
        enabled: bool = true; bool = "enabled" => FieldSchema::boolean(),
    }
}

integration_settings! {
    IdeDiagnosticsSettings, IdeDiagnosticsSettingsInput {
        enabled: bool = true; bool = "enabled" => FieldSchema::boolean(),
        max_summary_chars: usize = 4_000;
        NonZeroUsize = "maxSummaryChars" => FieldSchema::unsigned_integer(1, usize::MAX as u64),
    }
}

integration_settings! {
    IdeSettings, IdeSettingsInput {
        auto_connect: bool = true; bool = "autoConnect" => FieldSchema::boolean(),
        initialize_timeout_ms: u64 = 30_000;
        NonZeroU64 = "initializeTimeoutMs" => FieldSchema::unsigned_integer(1, u64::MAX),
        context_sharing: IdeContextSharingSettings = IdeContextSharingSettings::default();
        IdeContextSharingSettingsInput = "contextSharing" => closed_object::<IdeContextSharingSettingsInput>(),
        diagnostics: IdeDiagnosticsSettings = IdeDiagnosticsSettings::default();
        IdeDiagnosticsSettingsInput = "diagnostics" => closed_object::<IdeDiagnosticsSettingsInput>(),
        diff_tool: IdeDiffTool = IdeDiffTool::default();
        IdeDiffTool = "diffTool" => FieldSchema::enum_of(&["auto", "native"]),
    }
}

integration_settings! {
    GitStatusContextSettings, GitStatusContextSettingsInput {
        enabled: bool = true; bool = "enabled" => FieldSchema::boolean(),
        max_chars: usize = 2_000;
        usize = "maxChars" => FieldSchema::unsigned_integer(0, usize::MAX as u64),
        recent_commits: usize = 5;
        usize = "recentCommits" => FieldSchema::unsigned_integer(0, usize::MAX as u64),
        max_dirty_files: usize = 20;
        usize = "maxDirtyFiles" => FieldSchema::unsigned_integer(0, usize::MAX as u64),
    }
}

integration_settings! {
    GitAttributionSettings, GitAttributionSettingsInput {
        commit: Option<String> = None; String = "commit" => FieldSchema::nullable_string(),
        pr: Option<String> = None; String = "pr" => FieldSchema::nullable_string(),
    }
}

integration_settings! {
    GitWorktreeSettings, GitWorktreeSettingsInput {
        root: Option<String> = None; String = "root" => FieldSchema::nullable_string(),
        branch_prefix: String = "kiana/".to_owned();
        String = "branchPrefix" => FieldSchema::string(),
    }
}

integration_settings! {
    GitSettings, GitSettingsInput {
        status_context: GitStatusContextSettings = GitStatusContextSettings::default();
        GitStatusContextSettingsInput = "statusContext" => closed_object::<GitStatusContextSettingsInput>(),
        attribution: GitAttributionSettings = GitAttributionSettings::default();
        GitAttributionSettingsInput = "attribution" => closed_object::<GitAttributionSettingsInput>(),
        worktree: GitWorktreeSettings = GitWorktreeSettings::default();
        GitWorktreeSettingsInput = "worktree" => closed_object::<GitWorktreeSettingsInput>(),
    }
}

integration_settings! {
    ReviewGateSettings, ReviewGateSettingsInput {
        block_on_error: bool = false; bool = "blockOnError" => FieldSchema::boolean(),
    }
}

integration_settings! {
    ReviewFixSettings, ReviewFixSettingsInput {
        enabled: bool = true; bool = "enabled" => FieldSchema::boolean(),
    }
}

integration_settings! {
    ReviewSettings, ReviewSettingsInput {
        default_effort: ReviewEffort = ReviewEffort::default();
        ReviewEffort = "defaultEffort" => FieldSchema::enum_of(&["low", "medium", "high"]),
        default_scope: String = "uncommitted".to_owned();
        String = "defaultScope" => FieldSchema::string(),
        gate: ReviewGateSettings = ReviewGateSettings::default();
        ReviewGateSettingsInput = "gate" => closed_object::<ReviewGateSettingsInput>(),
        fix: ReviewFixSettings = ReviewFixSettings::default();
        ReviewFixSettingsInput = "fix" => closed_object::<ReviewFixSettingsInput>(),
    }
}

pub(super) fn closed_object<T: FieldTypeSchema>() -> FieldSchema {
    let mut schema = T::schema();
    schema.allow_unknown = false;
    schema
}
