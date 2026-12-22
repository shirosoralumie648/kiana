//! Bind a declared runtime to its own toolchain invocations.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_agent_core::AgentToolError;
use kiana_core::project_environment::{NodeEnvironment, ProjectEnvironment};
use kiana_policy::{ShellAnalysis, ShellKind};
use kiana_tools::bash::{BashEnvironmentHook, BashSpawnContext};

pub(super) fn prepare(root: PathBuf, kind: ShellKind) -> BashEnvironmentHook {
    Arc::new(move |context| {
        let Some((runtime, program)) = runtime(&context.command, kind) else {
            return Ok(());
        };
        let mut environment = ProjectEnvironment::resolve(&root, Path::new(&context.cwd), true);
        let selected_bin = match runtime {
            Runtime::Python => {
                environment.node = None;
                if let Some(problem) = &environment.python_problem {
                    return Err(tool_error(problem));
                }
                environment
                    .python
                    .as_ref()
                    .map(|python| python.bin.as_path())
            }
            Runtime::Node => {
                environment.python = None;
                match &environment.node {
                    Some(NodeEnvironment::Installed { bin, .. }) => Some(bin.as_path()),
                    node => {
                        if let Some(problem) = node.as_ref().and_then(NodeEnvironment::problem) {
                            return Err(tool_error(problem));
                        }
                        None
                    }
                }
            }
        };
        if selected_bin.is_some_and(|bin| !provides_program(bin, &program)) {
            return Err(tool_error(format!(
                "The selected project runtime does not provide {program}. Install it in the project environment before retrying."
            )));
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

fn runtime(command: &str, kind: ShellKind) -> Option<(Runtime, String)> {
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
    let normalized = if cfg!(windows) || kind == ShellKind::PowerShell {
        program.to_ascii_lowercase()
    } else {
        program.clone()
    };
    let name = normalized
        .strip_suffix(".exe")
        .or_else(|| normalized.strip_suffix(".cmd"))
        .unwrap_or(&normalized);
    let runtime = match name {
        "python" | "python3" | "pytest" | "pip" | "pip3" => Runtime::Python,
        "node" | "npm" | "npx" => Runtime::Node,
        _ => return None,
    };
    Some((runtime, normalized))
}

fn provides_program(directory: &Path, program: &str) -> bool {
    if cfg!(windows) && Path::new(program).extension().is_none() {
        return ["exe", "com", "cmd", "bat"]
            .iter()
            .any(|extension| directory.join(format!("{program}.{extension}")).is_file());
    }
    let Ok(metadata) = directory.join(program).metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_only_direct_toolchain_invocations() {
        assert_eq!(
            runtime("pytest -q", ShellKind::Posix),
            Some((Runtime::Python, "pytest".into()))
        );
        assert_eq!(
            runtime("npm run test", ShellKind::Posix),
            Some((Runtime::Node, "npm".into()))
        );
        assert_eq!(
            runtime("node.exe -v", ShellKind::PowerShell),
            Some((Runtime::Node, "node.exe".into()))
        );
        assert_eq!(runtime("./node -v", ShellKind::Posix), None);
        assert_eq!(
            runtime("printf 'pytest' && git status", ShellKind::Posix),
            None
        );
        assert_eq!(runtime("git status", ShellKind::Posix), None);
    }

    #[test]
    fn missing_venv_program_does_not_fall_back_to_the_inherited_path() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let venv = root.join(".venv");
        let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(venv.join("pyvenv.cfg"), "home = fixture").unwrap();
        std::fs::write(
            bin.join(if cfg!(windows) {
                "python.exe"
            } else {
                "python"
            }),
            "",
        )
        .unwrap();
        let mut context = BashSpawnContext {
            command: "pytest -q".into(),
            cwd: root.to_str().unwrap().into(),
            env: Default::default(),
        };
        let error = prepare(root.into(), ShellKind::Posix)(&mut context).unwrap_err();
        assert!(error.message.contains("does not provide pytest"));
        assert!(context.env.is_empty());
    }
}
