//! Bind a declared runtime to its own toolchain invocations.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_agent_core::AgentToolError;
use kiana_config::settings::SettingsManager;
use kiana_core::project_environment::{NodeEnvironment, ProjectEnvironment, Runtime};
use kiana_policy::{ShellAnalysis, ShellKind};
use kiana_tools::bash::{BashEnvironmentHook, BashSpawnContext};

pub(super) fn prepare(
    root: PathBuf,
    kind: ShellKind,
    settings: SettingsManager,
) -> BashEnvironmentHook {
    Arc::new(move |context| {
        let Some((runtime, program)) = runtime(&context.command, kind) else {
            return Ok(());
        };
        let trusted = settings.is_project_trusted();
        let environment = ProjectEnvironment::resolve(&root, Path::new(&context.cwd), trusted);
        let problem = match runtime {
            Runtime::Python => environment.python_problem.clone(),
            Runtime::Node => environment.node_warning(),
            Runtime::Rust => environment.rust_problem.clone(),
            Runtime::Go => environment.go_problem.clone(),
            Runtime::Java => environment.java_problem.clone(),
        };
        if let Some(problem) = problem {
            return Err(tool_error(problem));
        }
        if let Some(bin) = selected_bin(&environment, runtime)
            && checks_program(runtime, &program)
            && !provides_program(bin, &program)
        {
            return Err(tool_error(format!(
                "The selected project runtime does not provide {program}. Install it in the project environment before retrying."
            )));
        }
        apply_environment(context, &environment)
    })
}

fn selected_bin(environment: &ProjectEnvironment, runtime: Runtime) -> Option<&Path> {
    match runtime {
        Runtime::Python => environment
            .python
            .as_ref()
            .map(|python| python.bin.as_path()),
        Runtime::Node => match environment.node.as_ref() {
            Some(NodeEnvironment::Installed { bin, .. }) => Some(bin.as_path()),
            _ => None,
        },
        Runtime::Rust => environment
            .rust
            .as_ref()
            .map(|toolchain| toolchain.bin.as_path()),
        Runtime::Go => environment
            .go
            .as_ref()
            .map(|toolchain| toolchain.bin.as_path()),
        Runtime::Java => environment
            .java
            .as_ref()
            .map(|toolchain| toolchain.bin.as_path()),
    }
}

fn checks_program(runtime: Runtime, program: &str) -> bool {
    let lower = program.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .unwrap_or(&lower);
    !matches!(runtime, Runtime::Java) || !matches!(stem, "mvn" | "gradle")
}

fn apply_environment(
    context: &mut BashSpawnContext,
    environment: &ProjectEnvironment,
) -> Result<(), AgentToolError> {
    if !environment.has_runtime() {
        return Ok(());
    }
    let base = context
        .env
        .keys()
        .find(|key| environment_key(key, "PATH"))
        .cloned()
        .unwrap_or_else(|| "PATH".to_owned());
    let inherited = context.env.get(&base).map(OsStr::new);
    let value = environment
        .path(inherited)
        .map_err(|error| tool_error(error.to_string()))?;
    let value = value
        .into_string()
        .map_err(|_| tool_error("The project runtime path cannot be represented as text."))?;
    context.env.insert(base, value);
    let removed = environment.removed_env();
    context
        .env
        .retain(|key, _| !removed.iter().any(|name| environment_key(key, name)));
    for (key, value) in environment.env_overrides() {
        context.env.insert(key, value);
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

fn runtime(command: &str, kind: ShellKind) -> Option<(Runtime, String)> {
    let analysis = ShellAnalysis::analyze_with_kind(command, kind);
    let direct = analysis.is_simple();
    let compound = analysis.subcommands.len() > 1
        && !analysis.truncated
        && !analysis.has_redirection
        && !analysis.has_heredoc
        && !analysis.has_command_substitution
        && !analysis.has_newline
        && !analysis.has_unclosed_quote
        && analysis
            .subcommands
            .iter()
            .all(|subcommand| subcommand.simple);
    if !direct && !compound {
        return None;
    }
    // Do not change lookup for arbitrary executables, shell wrappers, script
    // expressions or compounds. Explicit interpreter paths remain user-owned.
    let mut found = None;
    for subcommand in &analysis.subcommands {
        let Some(program) = subcommand.words.first() else {
            continue;
        };
        // 换了目录以后，该用哪个版本要看新目录的声明。这里只认得出发目录，不替用户选。
        if ["cd", "chdir", "pushd", "popd", "set-location"]
            .iter()
            .any(|name| program.eq_ignore_ascii_case(name))
        {
            return None;
        }
        if !program
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            continue;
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
        let Some(selected) = runtime_for(name) else {
            continue;
        };
        match &found {
            Some((existing, _)) if *existing != selected => return None,
            Some(_) => {}
            None => found = Some((selected, normalized)),
        }
    }
    found
}

fn runtime_for(name: &str) -> Option<Runtime> {
    match name {
        "python" | "python3" | "pytest" | "pip" | "pip3" | "mypy" | "ruff" => Some(Runtime::Python),
        "node" | "npm" | "npx" | "corepack" => Some(Runtime::Node),
        "cargo" | "rustc" | "rustfmt" => Some(Runtime::Rust),
        "go" | "gofmt" => Some(Runtime::Go),
        "java" | "javac" | "jar" | "mvn" | "gradle" => Some(Runtime::Java),
        _ => {
            let version = name.strip_prefix("python3.")?;
            (!version.is_empty() && version.bytes().all(|b| b.is_ascii_digit()))
                .then_some(Runtime::Python)
        }
    }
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
        assert_eq!(
            runtime("source .venv/bin/activate && pytest -q", ShellKind::Posix),
            Some((Runtime::Python, "pytest".into()))
        );
        assert_eq!(
            runtime("source .venv/bin/activate && npm test", ShellKind::Posix),
            Some((Runtime::Node, "npm".into()))
        );
        assert_eq!(
            runtime(
                "source .venv/bin/activate && pytest && npm test",
                ShellKind::Posix
            ),
            None
        );
        assert_eq!(runtime("source .venv/bin/activate", ShellKind::Posix), None);
        assert_eq!(runtime("cd frontend && npm test", ShellKind::Posix), None);
        assert_eq!(
            runtime("rustc --version", ShellKind::Posix),
            Some((Runtime::Rust, "rustc".into()))
        );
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
        let settings = SettingsManager::in_memory(Default::default());
        let error = prepare(root.into(), ShellKind::Posix, settings)(&mut context).unwrap_err();
        assert!(error.message.contains("does not provide pytest"));
        assert!(context.env.is_empty());

        let untrusted = SettingsManager::in_memory(Default::default());
        untrusted.set_project_trusted(false);
        let mut context = BashSpawnContext {
            command: "pytest -q".into(),
            cwd: root.to_str().unwrap().into(),
            env: Default::default(),
        };
        prepare(root.into(), ShellKind::Posix, untrusted)(&mut context).unwrap();
        assert!(context.env.is_empty());
    }
}
