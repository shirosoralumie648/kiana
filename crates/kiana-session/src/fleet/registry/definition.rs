//! Role file decoding, inheritance inputs, and role authority defaults.

use std::path::Path;

use kiana_policy::PermissionMode;
use kiana_resources::agents::{AgentTemplateSource, parse_agent_template};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::fleet::scope::validate_scope;
use crate::subagent::isolation::IsolationMode;

use super::{RoleRegistryError, RoleSource};

const READ_TOOLS: &[&str] = &["read", "grep", "find", "ls"];
const VERIFIER_TOOLS: &[&str] = &[
    "read",
    "grep",
    "find",
    "ls",
    "run_verification",
    "record_verdict",
];
const VERIFIER_BODY: &str = "`Submitted ≠ Accepted`. Independently assess the designated read-only candidate against the frozen `GoalContract` and acceptance clauses. Inspect it directly and use `run_verification` when the host provides it. Verify command receipts, exit codes, and artifact pointers against the same candidate and intent revisions. Treat Builder summaries as claims.\n\nReturn a `VerificationOutcome` and use `record_verdict` when the host provides it. Return `Passed` only when every required check is evidenced, `Failed` for demonstrated defects, or `Unverifiable` for missing or stale evidence. If a test contradicts a frozen clause, return `SpecTestConflict` with exact clause and test references plus reproduction evidence. Leave the candidate and tests unchanged.";

/// Executor family selected by a Fleet role definition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleHarness {
    #[default]
    Kiana,
    Acp,
}

/// A declarative role template. Parent authority is checked separately at fleet dispatch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleDefinition {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub harness: RoleHarness,
    #[serde(default = "inherit_model")]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default)]
    pub isolation: IsolationMode,
    #[serde(default = "read_only", with = "permission_mode")]
    pub permission_mode: PermissionMode,
    /// An absent allowlist inherits the parent's tools. An empty allowlist admits none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disallowed_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write_scope: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_budget_usd: Option<f64>,
    #[serde(alias = "prompt")]
    pub body: String,
}

impl RoleDefinition {
    pub(super) fn validate(&self) -> Result<(), RoleRegistryError> {
        if !valid_id(&self.id) {
            return Err(invalid(
                "id must start with an ASCII letter or digit and contain only ASCII letters, digits, hyphens, or underscores",
            ));
        }
        for (name, value) in [
            ("display_name", self.display_name.as_str()),
            ("model", self.model.as_str()),
            ("body", self.body.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(invalid(format!("{name} must not be empty")));
            }
        }
        if self.thinking.as_deref().is_some_and(|thinking| {
            !matches!(
                thinking,
                "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
            )
        }) {
            return Err(invalid("invalid thinking level"));
        }
        if self.max_turns == Some(0) {
            return Err(invalid("max_turns must be positive"));
        }
        if self
            .max_budget_usd
            .is_some_and(|budget| !budget.is_finite() || budget < 0.0)
        {
            return Err(invalid("max_budget_usd must be finite and nonnegative"));
        }
        for (name, values) in [
            ("tools", self.tools.as_deref().unwrap_or_default()),
            ("disallowed_tools", self.disallowed_tools.as_slice()),
            ("skills", self.skills.as_slice()),
        ] {
            if values.iter().any(|value| value.trim().is_empty()) {
                return Err(invalid(format!("{name} must contain nonempty strings")));
            }
        }
        validate_scope(&self.write_scope).map_err(|error| invalid(error.to_string()))?;
        if self.id == "verifier"
            && (self.harness != RoleHarness::Kiana
                || self.permission_mode != PermissionMode::ReadOnly
                || !self.write_scope.is_empty()
                || self.body.trim() != VERIFIER_BODY
                || self.tools.as_ref().is_none_or(|tools| {
                    tools
                        .iter()
                        .any(|tool| !VERIFIER_TOOLS.contains(&tool.as_str()))
                }))
        {
            return Err(invalid(
                "the independent verifier requires its built-in instructions and read-only authority",
            ));
        }
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    id.starts_with(|character: char| character.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn inherit_model() -> String {
    "inherit".to_owned()
}

fn read_only() -> PermissionMode {
    PermissionMode::ReadOnly
}

fn invalid(message: impl Into<String>) -> RoleRegistryError {
    RoleRegistryError::InvalidRole(message.into())
}

pub(super) fn parse(
    source: RoleSource,
    path: &Path,
    text: &str,
) -> Result<RoleDefinition, RoleRegistryError> {
    let wire = if path
        .extension()
        .is_some_and(|extension| extension == "json")
    {
        kiana_json::parse_native(text).map_err(|error| invalid(error.to_string()))?
    } else {
        let flavor = if source == RoleSource::Claude {
            AgentTemplateSource::Claude
        } else {
            AgentTemplateSource::Kiana
        };
        let template =
            parse_agent_template(flavor, path, text).map_err(|error| invalid(error.to_string()))?;
        let mut fields = if source == RoleSource::Claude {
            claude_fields(&template.frontmatter)?
        } else {
            template.frontmatter
        };
        if fields.get("max_budget_usd") == Some(&Value::Null) {
            return Err(invalid("max_budget_usd must be finite and nonnegative"));
        }
        fields.insert("id".to_owned(), template.id.into());
        fields.insert("body".to_owned(), template.body.into());
        Value::Object(fields)
    };
    let mut role: RoleDefinition =
        serde_json::from_value(wire).map_err(|error| invalid(error.to_string()))?;
    if role.display_name.is_empty() {
        role.display_name.clone_from(&role.id);
    }
    role.model = role.model.trim().to_owned();
    if role.model.eq_ignore_ascii_case("inherit") {
        role.model = inherit_model();
    }
    if let Some(thinking) = &mut role.thinking {
        *thinking = thinking.trim().to_ascii_lowercase();
    }
    role.validate()?;
    Ok(role)
}

fn claude_fields(fields: &Map<String, Value>) -> Result<Map<String, Value>, RoleRegistryError> {
    let mut compatible = Map::new();
    // Compatibility imports select execution policy from known fields. Claude hooks and other
    // extensions stay with Claude and cannot replace the fleet's inherited hooks.
    for (key, value) in fields {
        let native = match key.as_str() {
            "display_name" | "model" | "thinking" | "isolation" | "skills" | "tools"
            | "permission_mode" | "max_budget_usd" | "write_scope" | "max_turns"
            | "disallowed_tools" => key.as_str(),
            "permissionMode" => "permission_mode",
            "disallowedTools" => "disallowed_tools",
            "maxTurns" => "max_turns",
            "effort" => "thinking",
            _ => continue,
        };
        let value = match native {
            "tools" | "disallowed_tools" => tool_list(value, native)?,
            _ => value.clone(),
        };
        if compatible.insert(native.to_owned(), value).is_some() {
            return Err(invalid(format!("duplicate field {native}")));
        }
    }
    Ok(compatible)
}

fn tool_list(value: &Value, field: &str) -> Result<Value, RoleRegistryError> {
    let strings = match value {
        Value::String(tools) => tools.split(',').collect(),
        Value::Array(items) => items
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| invalid(format!("invalid {field} item")))
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(invalid(format!("invalid {field}"))),
    };
    Ok(Value::Array(
        strings
            .into_iter()
            .map(|tool| match tool.trim() {
                "Read" => "read",
                "Grep" => "grep",
                "Glob" => "find",
                "LS" => "ls",
                "Edit" => "edit",
                "Write" => "write",
                "Bash" => "bash",
                other => other,
            })
            .map(|tool| Value::String(tool.to_owned()))
            .collect(),
    ))
}

pub(super) fn builtin_roles() -> [RoleDefinition; 4] {
    let scout = builtin(
        "scout",
        "Scout",
        "Trace the requested behavior through its entry points, contracts, and tests. Report findings with file:line evidence, implications, and unresolved questions. Leave files unchanged.",
        READ_TOOLS,
    );
    let reviewer = builtin(
        "reviewer",
        "Reviewer",
        "Review the designated snapshot against the frozen contract. Report severity-ordered findings with file:line evidence, triggering conditions, impact, and focused corrections. Report coverage gaps and leave files unchanged.",
        READ_TOOLS,
    );
    let verifier = builtin(
        "verifier",
        "Independent Verifier",
        VERIFIER_BODY,
        VERIFIER_TOOLS,
    );
    let builder = RoleDefinition {
        isolation: IsolationMode::Worktree,
        permission_mode: PermissionMode::Workspace,
        ..builtin(
            "builder",
            "Builder",
            "Implement the smallest complete change inside the assigned worktree and explicit task write scope. Run authorized checks. Report Conclusion, Evidence Refs, Version Anchor, and Unknowns & Risks. Mark completed work Submitted.",
            &[
                "read",
                "grep",
                "find",
                "ls",
                "edit",
                "write",
                "apply_patch",
                "bash",
            ],
        )
    };
    [scout, builder, reviewer, verifier]
}

fn builtin(id: &str, name: &str, body: &str, tools: &[&str]) -> RoleDefinition {
    RoleDefinition {
        id: id.to_owned(),
        display_name: name.to_owned(),
        harness: RoleHarness::Kiana,
        model: inherit_model(),
        thinking: Some("high".to_owned()),
        isolation: IsolationMode::Shared,
        permission_mode: PermissionMode::ReadOnly,
        tools: Some(tools.iter().map(|tool| (*tool).to_owned()).collect()),
        disallowed_tools: Vec::new(),
        write_scope: Vec::new(),
        skills: Vec::new(),
        max_turns: None,
        max_budget_usd: None,
        body: body.to_owned(),
    }
}

mod permission_mode {
    use super::{Deserialize, PermissionMode};
    use serde::{Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        mode: &PermissionMode,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match mode {
            PermissionMode::ReadOnly => "read_only",
            PermissionMode::Default => "managed",
            other => other.as_str(),
        })
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PermissionMode, D::Error> {
        let mode = String::deserialize(deserializer)?;
        match mode.as_str() {
            "read_only" | "dontAsk" => Ok(PermissionMode::ReadOnly),
            "managed" => Ok(PermissionMode::Default),
            _ => PermissionMode::parse(&mode)
                .ok_or_else(|| serde::de::Error::custom("invalid permission mode")),
        }
    }
}
