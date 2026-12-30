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
            "description": "Short (3-5 word) description of the delegated task for logs and UI."
        },
        "prompt": {
            "type": "string",
            "description": "The complete task for the subagent. It starts with no conversation context, so state the goal, constraints, relevant file paths and what to report back."
        },
        "subagent_type": {
            "type": "string",
            "description": "Agent profile name to run. Defaults to general-purpose. Built-in profiles: general-purpose (full inherited tool set for research or implementation), explore (read-only codebase search; accepts thoroughness), plan (read-only implementation planning), reviewer (read-only review with git_diff/git_status and severity-tagged findings). Custom profiles loaded from agent definition files are also accepted."
        },
        "thoroughness": {
            "type": "string",
            "enum": ["quick", "medium", "thorough"],
            "description": "Explore thoroughness level: quick for fast direct hits, medium (default) for definitions plus direct callers, thorough for exhaustive cross-module search. Only valid with subagent_type explore."
        },
        "resumable": {
            "type": "boolean",
            "description": "Persist the child transcript so the run can be continued later with task_resume or task_send. Defaults to false. Requires a durable Work ledger."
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
            "description": "Project PM only. At Home, pass an existing numeric Work ID to continue that assignment. Omit for a new assignment or the currently focused Work."
        },
        "final_submission": {
            "type": "boolean",
            "description": "Project PM only. Request independent host verification of the final worker against the stored acceptance criteria, after its run is saved. Defaults to true for a non-resumable general-purpose PM task with tests_passed or file_written criteria. Set false for drafts and intermediate work. A queued background task has no verdict yet."
        },
        "sub_pm": {
            "type": "object",
            "additionalProperties": false,
            "description": "Project PM only. Set subagent_type to sub-pm and authorize one foreground worker with a package token budget shared by lead and worker. Use only for a separable sub-goal.",
            "required": ["worker", "token_budget"],
            "properties": {
                "worker": {
                    "type": "string",
                    "enum": ["explore", "reviewer", "general-purpose"],
                    "description": "Worker profile the sub-PM may dispatch: explore, reviewer, or general-purpose."
                },
                "token_budget": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Positive combined token budget shared by the sub-PM lead and its worker."
                }
            }
        }
    })
}
