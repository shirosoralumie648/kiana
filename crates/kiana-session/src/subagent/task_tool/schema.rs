//! `task` 工具族的参数 schema，按调用角色与后台能力裁剪模型可见字段。

use serde_json::{Value, json};

/// 普通 Agent 的 `task` schema（默认支持后台任务）。
pub fn task_parameters_schema() -> Value {
    task_parameters_schema_for(false, true)
}

/// 生成 `task` 参数 schema。
///
/// 普通 Agent 不暴露 Work PM 专用字段（`work_id`、`final_submission`、`sub_pm`），
/// 且 `acceptance_criteria` 可选；Project PM 保留这些字段并要求验收标准。
/// `continuity.background` 不可用时省略 `run_in_background`。
pub fn task_parameters_schema_for(pm: bool, background: bool) -> Value {
    let mut properties = common_properties();
    if pm {
        let pm_fields = pm_properties();
        for (key, value) in pm_fields.as_object().expect("pm properties object") {
            properties[key.as_str()] = value.clone();
        }
    }
    if background {
        properties["run_in_background"] = json!({
            "type": "boolean",
            "description": "Run the Worker as a bounded background task and return immediately with task/work identities. Completion arrives as a background notification; requires continuity.background and a durable Work ledger. Defaults to false."
        });
    }
    let required = if pm {
        json!(["description", "prompt", "acceptance_criteria"])
    } else {
        json!(["description", "prompt"])
    };
    json!({
        "type": "object",
        "required": required,
        "properties": properties,
    })
}

fn common_properties() -> Value {
    json!({
        "description": {
            "type": "string",
            "description": "Task summary for logs and UI (3-5 words)."
        },
        "prompt": {
            "type": "string",
            "description": "Give the goal, constraints, relevant paths and expected report. The worker sees no prior conversation."
        },
        "subagent_type": {
            "type": "string",
            "description": "general-purpose (default) uses the full inherited tool set for research or implementation. Read-only profiles: explore (codebase search with thoroughness), plan (implementation planning), reviewer (git_diff/git_status review with severity-tagged findings). Custom agent file profiles are allowed."
        },
        "thoroughness": {
            "type": "string",
            "enum": ["quick", "medium", "thorough"],
            "description": "Only for explore. quick finds direct hits, medium (default) includes definitions and direct callers, thorough searches all modules exhaustively."
        },
        "resumable": {
            "type": "boolean",
            "description": "Save the transcript for task_resume or task_send. Defaults to false. Requires a durable Work ledger."
        },
        "acceptance_criteria": {
            "type": "array",
            "minItems": 1,
            "items": {
                "type": "string",
                "description": "One deterministic check, for example `tests_passed:cargo test -p kiana-tools` or `file:src/lib.rs exists`."
            },
            "description": "Optional deterministic checks used to verify the result. Omit for read-only helpers (explore, plan, reviewer) and for work with no automatic check; the result is then recorded as Unverified instead of failed. Required for Project PM assignments. Supported forms only: run_answered:non_empty (a nonempty final reply), tests_passed:<exact test command>, file_written:<relative path>, file:<relative path> exists, file:<relative path> non-empty, file:<relative path> json-valid (syntax only), file:<relative path> json-exact:<JSON> (literal, ignores whitespace outside strings), file:<relative path> csv-columns:<columns>. List only the applicable checks; include qualitative constraints in prompt. Natural language here is unverifiable and is recorded as Unverified (rejected under Project PM verification). When multiple checks are listed, all of them must pass."
        }
    })
}

fn pm_properties() -> Value {
    json!({
        "work_id": {
            "type": "integer",
            "minimum": 1,
            "description": "Project PM only. At Home, supply the existing Work ID to continue. Omit for new or focused Work."
        },
        "final_submission": {
            "type": "boolean",
            "description": "Project PM only. Request independent host verification against stored criteria once the final run is saved. Defaults to true for non-resumable general-purpose tasks with tests_passed or file_written. Use false for drafts and interim work. Queued jobs have no verdict yet."
        },
        "sub_pm": {
            "type": "object",
            "additionalProperties": false,
            "description": "Project PM only. For a separable sub-goal, set subagent_type to sub-pm and authorize one foreground worker.",
            "required": ["worker", "token_budget"],
            "properties": {
                "worker": {
                    "type": "string",
                    "enum": ["explore", "reviewer", "general-purpose"],
                    "description": "Worker profile the sub-PM may dispatch."
                },
                "token_budget": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Positive token budget shared by the sub-PM and worker."
                }
            }
        }
    })
}
