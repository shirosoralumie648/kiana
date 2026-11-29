//! Prompt templates shipped with Kiana. User templates with the same name take precedence.

use std::path::Path;

use kiana_core::source_info::{SyntheticSourceInfoOptions, create_synthetic_source_info};

use super::PromptTemplate;
use super::substitute::substitute_args;

const INIT_PROMPT: &str = include_str!("builtin/init.md");
const REVIEW_PROMPT: &str = include_str!("builtin/review.md");
const REVIEW_LIST: &str =
    "Run `gh pr list` to show open pull requests and ask which one to review.";
const REVIEW_SELECT: &str = "Identify the requested pull request, then use `gh pr view <selector>` and `gh pr diff <selector>` for metadata and changes. Ask for clarification if the selector is ambiguous.";
const REVIEW_NUMBER: &str =
    "Run `gh pr view $ARGUMENTS` for metadata and `gh pr diff $ARGUMENTS` for changes.";

fn init_template(cwd: &Path) -> String {
    let task = if cwd.join("AGENTS.md").is_file() {
        "improve the existing AGENTS.md file, preserving guidance that still applies"
    } else {
        "draft an AGENTS.md file"
    };
    INIT_PROMPT.replace("{{task}}", task)
}

/// Expand the init prompt for a repository without modifying its guidance files.
pub fn init_prompt_for_dir(cwd: &Path, args: &str) -> String {
    substitute_args(&init_template(cwd), &[args.to_owned()])
}

/// Expand read-only review instructions, with commands for a numeric PR selector.
pub fn review_prompt(args: &str) -> String {
    let selector = args.trim();
    let workflow = if selector.is_empty() {
        REVIEW_LIST
    } else if selector.bytes().all(|byte| byte.is_ascii_digit()) {
        REVIEW_NUMBER
    } else {
        REVIEW_SELECT
    };
    // Substitute the raw text once. Only a decimal selector can enter command examples.
    let workflow = substitute_args(workflow, &[selector.to_owned()]);
    substitute_args(
        &REVIEW_PROMPT.replace("{{workflow}}", &workflow),
        &[args.to_owned()],
    )
}

/// Return builtin templates using the process working directory.
pub fn builtin_prompt_templates() -> Vec<PromptTemplate> {
    let cwd = std::env::current_dir().unwrap_or_default();
    builtin_prompt_templates_for_dir(&cwd)
}

/// Return builtin templates for hosts that track a workspace directory explicitly.
pub fn builtin_prompt_templates_for_dir(cwd: &Path) -> Vec<PromptTemplate> {
    [
        (
            "init",
            "Initialize an AGENTS.md file with codebase documentation",
            None,
            init_template(cwd),
        ),
        (
            "review",
            "Review a pull request or local code changes",
            Some("[pull request]"),
            REVIEW_PROMPT.replace("{{workflow}}", REVIEW_SELECT),
        ),
    ]
    .into_iter()
    .map(|(name, description, argument_hint, content)| {
        let path = format!("builtin:{name}");
        PromptTemplate {
            name: name.to_string(),
            description: description.to_string(),
            argument_hint: argument_hint.map(str::to_string),
            content,
            source_info: create_synthetic_source_info(
                &path,
                SyntheticSourceInfoOptions {
                    source: "builtin".to_string(),
                    ..Default::default()
                },
            ),
            file_path: path,
        }
    })
    .collect()
}
