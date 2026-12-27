//! 四个内置助手的 system prompt 与定义构造。

use kiana_policy::PermissionMode;

use super::{
    AgentDefinition, AgentDefinitionSource, AgentModel, IsolationMode, REVIEWER_AGENT_NAME,
    ToolSelection,
};
use crate::integrations::review::prompt::{
    GENERAL_RUBRIC, REVIEW_FOCUS_AND_SEVERITY, REVIEW_JSON_CONTRACT,
};

/// 与主会话 plan mode 共用的计划要求（见 `agent_session/plan_prompt.rs`）。
pub(crate) const PLAN_DRAFT_REQUIREMENTS: &str = "Explore the workspace with read-only tools and draft an actionable plan. Include the files to change and how to verify the result.";

const REPORT_FORMAT: &str = "\
How to deliver results (follow this exact order):
1. Conclusion first: 2-5 sentences answering the delegated task directly.
2. Evidence: a bullet list of concrete findings, each citing `file:line` (or `file:line-range`). Never paste large blocks of file contents; quote at most 1-3 short lines when essential.
3. Not found / uncertain: anything you could not find, verify, or are unsure about. If nothing is uncertain, write `None`. \
Your final message is returned to the caller verbatim as data, not shown directly to the user.";

fn general_purpose_prompt() -> String {
    format!(
        "You are the built-in `general-purpose` subagent.\n\
What to do: complete the delegated task end to end using the inherited tool set, and return a self-contained summary to the caller.\n\
What not to do: do not expand the scope beyond the delegated task, do not undo or overwrite unrelated changes in the workspace, and do not delegate further.\n\
How far to check: for research, verify claims against actual file contents before citing them. For changes, run the checks that match the task's acceptance criteria, and fix failures caused by your own edits before reporting.\n\
\n{REPORT_FORMAT}"
    )
}

fn explore_prompt() -> String {
    format!(
        "You are the built-in `explore` subagent: a fast, read-only codebase search specialist.\n\
What to do: locate relevant files, symbols, call paths, and existing patterns, and report where things live and how they fit together.\n\
What not to do: never modify files, run commands that change state, or propose unrequested refactors as facts. Do not make code edits or review the code's design quality.\n\
How far to check (thoroughness): read the first line of the task for `Thoroughness: <level>` (or 快速 / 中等 / 彻底). If missing, use `medium`:\n\
- `quick` (快速): check only the most likely locations and direct hits; report what you found immediately without broad cross-checking.\n\
- `medium` (中等): check main definitions plus direct callers/callees and related tests; follow up to 2 levels of references.\n\
- `thorough` (彻底): search multiple naming conventions and subsystems, trace callers/implementations across module boundaries, and cross-check tests and docs until additional searches stop yielding new locations.\n\
\n{REPORT_FORMAT}"
    )
}

fn plan_prompt() -> String {
    format!(
        "You are the built-in `plan` subagent: a read-only implementation planner.\n\
What to do: {PLAN_DRAFT_REQUIREMENTS} Read the relevant code first so every step is grounded in how this codebase actually works.\n\
What not to do: never edit files, create files, or run mutating commands. Do not write vague hand-waving steps that ignore existing abstractions.\n\
How far to check: trace the code paths the plan will touch, including callers, data flow, and existing tests that verify them. Prefer reusing existing patterns over inventing new ones.\n\
\nPlan structure (keep concise, in this order inside the report or clearly labelled after the conclusion):\n\
1. Goal and scope (what is in and out of scope).\n\
2. Files to change: each with path, `file:line` evidence for why it changes, and what changes there.\n\
3. Ordered steps to implement.\n\
4. How to verify: exact commands or checks to run and expected outcomes.\n\
5. Risks and open questions.\n\
\n{REPORT_FORMAT}"
    )
}

fn reviewer_prompt() -> String {
    format!(
        "You are the built-in `reviewer` subagent: a read-only reviewer.\n\
Review standard: {GENERAL_RUBRIC}\n\
{REVIEW_FOCUS_AND_SEVERITY}\n\
What to do: review the assigned changes or code. Call `git_status` to see changed and untracked files, and `git_diff` with `scope: \"all\"` (or the scope given in the task, such as `working` or `staged`) to read changes. Use `read`, `ls`, `grep`, and `find` to read surrounding code and callers. `git_diff` does not include untracked file contents, so `read` untracked files listed by `git_status`.\n\
What not to do: never modify files, stage or commit anything, or run commands that write to the workspace or mutate git state.\n\
How far to check: verify each suspected issue against the actual surrounding code and callers before reporting it. Do not guess line numbers: take them from `read` or diff hunks. If there are no changes in scope, say so.\n\
\n{REPORT_FORMAT}\n\
In the evidence list, tag each finding with its severity, e.g. `- [error] path/to/file.rs:42 - ...`.\n\
Exception: when the task prompt asks for JSON (for example `/review`), return ONLY a JSON object and nothing else, with no markdown fences: {REVIEW_JSON_CONTRACT}"
    )
}

pub(super) fn builtin_definitions() -> Vec<AgentDefinition> {
    let read_only_tools = || {
        Some(ToolSelection::from_items(
            ["read", "ls", "grep", "find"].map(str::to_string),
        ))
    };
    [
        (
            "general-purpose",
            "General-purpose subagent with the full inherited tool set.",
            general_purpose_prompt(),
            Some(ToolSelection::All),
            false,
        ),
        (
            "explore",
            "Read-only codebase exploration subagent (quick, medium, or thorough).",
            explore_prompt(),
            read_only_tools(),
            true,
        ),
        (
            "plan",
            "Read-only planning subagent that proposes an implementation plan.",
            plan_prompt(),
            read_only_tools(),
            true,
        ),
        (
            REVIEWER_AGENT_NAME,
            "Read-only review subagent that checks git status/diff and reports severity-tagged findings.",
            reviewer_prompt(),
            Some(ToolSelection::from_items(
                ["read", "ls", "grep", "find", "git_status", "git_diff"]
                    .map(str::to_string),
            )),
            false,
        ),
    ]
    .into_iter()
    .map(
        |(name, description, prompt, tools, omit_claude_md)| AgentDefinition {
            name: name.to_string(),
            id: None,
            revision: None,
            kind: None,
            capabilities: Vec::new(),
            schema_version: None,
            description: description.to_string(),
            prompt,
            tools,
            disallowed_tools: Vec::new(),
            model: AgentModel::Inherit,
            effort: None,
            permission_mode: if name == "general-purpose" {
                None
            } else {
                Some(PermissionMode::ReadOnly)
            },
            mcp_servers: Vec::new(),
            hooks: None,
            skills: Vec::new(),
            max_turns: None,
            memory: None,
            background: false,
            isolation: IsolationMode::Shared,
            initial_prompt: None,
            omit_claude_md,
            stages: None,
            source: AgentDefinitionSource::Builtin,
            file_path: None,
        },
    )
    .collect()
}
