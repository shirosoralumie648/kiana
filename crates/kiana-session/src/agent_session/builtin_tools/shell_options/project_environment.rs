//! Bind a declared runtime to its own toolchain invocations.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_agent_core::AgentToolError;
use kiana_core::project_environment::ProjectEnvironment;
use kiana_policy::{ShellAnalysis, ShellKind};
use kiana_tools::bash::{BashEnvironmentHook, BashSpawnContext};

pub(super) fn prepare(root: PathBuf, kind: ShellKind) -> BashEnvironmentHook {
    Arc::new(move |context| {
        let Some(runtime) = runtime(&context.command, kind) else {
            return Ok(());
        };
        let mut environment = ProjectEnvironment::resolve(&root, Path::new(&context.cwd), true);
        match runtime {
            Runtime::Python => {
                environment.node = None;
                if let Some(problem) = &environment.python_problem {
                    return Err(tool_error(problem));
                }
            }
            Runtime::Node => {
                environment.python = None;
                if let Some(problem) = environment.node.as_ref().and_then(|node| node.problem()) {
                    return Err(tool_error(problem));
                }
            }
        }
        apply_environment(context, &environment)
    })
}

fn apply_environment(
    context: &mut BashSpawnContext,
    environment: &ProjectEnvironment,
) -> Result<(), AgentToolError> {
    if environment.python.is_none() && environment.node.is_none() {
        return Ok(());
    }
    let base = context
        .env
        .keys()
        .find(|key| environment_key(key, "PATH"))
        .cloned()
        .unwrap_or_else(|| "PATH".to_owned());
    let inherited = context.env.get(&base).map(|value| OsStr::new(value));
    let value = environment
        .path(inherited)
        .map_err(|error| tool_error(error.to_string()))?;
    let value = value
        .into_string()
        .map_err(|_| tool_error("The project runtime path cannot be represented as text."))?;
    context.env.insert(base, value);
    if let Some(python) = &environment.python {
        context.env.retain(|key, _| {
            !environment_key(key, "VIRTUAL_ENV") && !environment_key(key, "PYTHONHOME")
        });
        context.env.insert(
            "VIRTUAL_ENV".to_owned(),
            python.root.to_string_lossy().into_owned(),
        );
    }
    Ok(())
}

fn environment_key(actual: &str, expected: &str) -> bool {
    actual == expected || (cfg!(windows) && actual.eq_ignore_ascii_case(expected))
}

fn tool_error(message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        message: message.into(),
        name: None,
        stack: None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Runtime {
    Python,
    Node,
}

fn runtime(command: &str, kind: ShellKind) -> Option<Runtime> {
    let analysis = ShellAnalysis::analyze_with_kind(command, kind);
    if !analysis.is_simple() {
        return None;
    }
    // Do not change lookup for arbitrary executables, shell wrappers, script
    // expressions or compounds. Explicit interpreter paths remain user-owned.
    let program = analysis.subcommands[0].words.first()?;
    if !program
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return None;
    }
    let program = program.to_ascii_lowercase();
    let program = program
        .strip_suffix(".exe")
        .or_else(|| program.strip_suffix(".cmd"))
        .unwrap_or(&program);
    match program {
        "python" | "python3" | "pytest" | "pip" | "pip3" => Some(Runtime::Python),
        "node" | "npm" | "npx" => Some(Runtime::Node),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_only_direct_toolchain_invocations() {
        assert_eq!(
            runtime("pytest -q", ShellKind::Posix),
            Some(Runtime::Python)
        );
        assert_eq!(
            runtime("npm run test", ShellKind::Posix),
            Some(Runtime::Node)
        );
        assert_eq!(
            runtime("node.exe -v", ShellKind::PowerShell),
            Some(Runtime::Node)
        );
        assert_eq!(runtime("./node -v", ShellKind::Posix), None);
        assert_eq!(
            runtime("printf 'pytest' && git status", ShellKind::Posix),
            None
        );
        assert_eq!(runtime("git status", ShellKind::Posix), None);
    }
}
