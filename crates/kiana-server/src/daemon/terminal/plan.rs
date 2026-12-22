//! Builds the launch plan for a workspace terminal and preserves existing mounts.

use std::io;
use std::path::{Path, PathBuf};

use kiana_config::settings::layers::ConfigLayers;
use kiana_core::project_environment::{NodeEnvironment, ProjectEnvironment};
use kiana_session::agent_session::sandbox_config::{
    SandboxEnvSnapshot, SandboxPlatform, SandboxProbe, SandboxResolveInputs, SandboxResolveSource,
    resolve_sandbox,
};
use tokio::process::Command;

use super::TerminalRequest;

pub(super) struct LaunchPlan {
    root: PathBuf,
    cwd: PathBuf,
    launcher: PathBuf,
    args: Vec<String>,
    skip_missing_default_mounts: bool,
    environment: ProjectEnvironment,
    pub(super) cols: u16,
    pub(super) rows: u16,
}

impl LaunchPlan {
    pub(super) fn new(
        root: PathBuf,
        cwd: PathBuf,
        request: TerminalRequest,
    ) -> Result<Self, &'static str> {
        let (layers, _) = ConfigLayers::load_standard(&root);
        let inputs = SandboxResolveInputs {
            cwd: cwd.clone(),
            workspace_roots: vec![root.clone()],
            additional_roots: Vec::new(),
            session_override: Default::default(),
            env: SandboxEnvSnapshot::from_env(),
            platform: SandboxPlatform::current(),
            probe: SandboxProbe::default(),
        };
        let sandbox = resolve_sandbox(
            &layers,
            Default::default(),
            SandboxResolveSource::Host(&inputs),
        );
        if sandbox.policy.writable_roots().iter().any(|path| {
            !path
                .canonicalize()
                .is_ok_and(|path| path.starts_with(&root))
        }) {
            return Err("terminal sandbox grants writes outside the workspace");
        }
        let (shell, args): (_, &[&str]) = if Path::new("/bin/bash").is_file() {
            ("/bin/bash", &["--noprofile", "--norc", "-i"])
        } else {
            ("/bin/sh", &["-i"])
        };
        let args = args
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        let mut wrapped = sandbox
            .manager
            .wrap_command(shell, &args)
            .map_err(|_| "terminal sandbox is unavailable")?;
        let bubblewrap = match wrapped.sandbox_type.as_str() {
            "linux-bubblewrap" => {
                // The child already owns its PTY session. Starting another one here
                // would detach the interactive shell from that controlling terminal.
                if let Some(index) = wrapped.args.iter().position(|arg| arg == "--new-session") {
                    wrapped.args.remove(index);
                }
                true
            }
            "macos-seatbelt" => false,
            _ => return Err("terminal sandbox requires the Bubblewrap or Seatbelt backend"),
        };
        let launcher = Path::new(&wrapped.program)
            .canonicalize()
            .map_err(|_| "terminal sandbox executable is unavailable")?;
        if launcher.starts_with(&root) || !launcher.is_file() {
            return Err("terminal sandbox executable is in an untrusted location");
        }
        let environment = ProjectEnvironment::resolve(&root, &cwd, true);
        Ok(Self {
            root,
            cwd,
            launcher,
            environment,
            args: wrapped.args,
            skip_missing_default_mounts: bubblewrap
                && !sandbox
                    .origins
                    .contains_key("sandbox.filesystem.readOnlySubpaths"),
            cols: request.cols.get(),
            rows: request.rows.get(),
        })
    }

    pub(super) fn command(&self) -> io::Result<Command> {
        if self.root.canonicalize()? != self.root || self.cwd.canonicalize()? != self.cwd {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "workspace path changed",
            ));
        }
        let mut command = Command::new(&self.launcher);
        let mut args = self.args.clone();
        if self.skip_missing_default_mounts {
            preserve_existing_mounts(&self.root, &mut args)?;
        }
        command
            .args(args)
            .current_dir(&self.cwd)
            .kill_on_drop(true)
            .env_clear()
            .env("TERM", "xterm-256color");
        for key in [
            "COLORTERM",
            "HOME",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "LOGNAME",
            "TZ",
            "USER",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let inherited = std::env::var_os("PATH");
        if self.environment.python.is_none() && self.environment.node.is_none() {
            if let Some(path) = inherited {
                command.env("PATH", path);
            }
        } else {
            let path = self
                .environment
                .path(inherited.as_deref())
                .map_err(io::Error::other)?;
            command.env("PATH", path);
        }
        if let Some(python) = &self.environment.python {
            command.env("VIRTUAL_ENV", &python.root);
        }
        Ok(command)
    }

    pub(super) fn environment_summary(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.environment.python.is_some() {
            lines.push("Python · .venv".into());
        }
        if let Some(NodeEnvironment::Installed { version, .. }) = &self.environment.node {
            lines.push(format!("Node · {version}"));
        }
        let node_warning = self
            .environment
            .node
            .as_ref()
            .and_then(NodeEnvironment::problem);
        for warning in self
            .environment
            .python_problem
            .iter()
            .chain(node_warning.iter())
        {
            lines.push(format!("Runtime warning · {warning}"));
        }
        lines
    }
}

fn preserve_existing_mounts(root: &Path, args: &mut Vec<String>) -> io::Result<()> {
    for name in [".git", ".kiana"] {
        let path = root.join(name);
        let Some(index) = args.windows(4).position(|window| {
            window[0] == "--tmpfs"
                && window[2] == "--remount-ro"
                && Path::new(&window[1]) == path
                && Path::new(&window[3]) == path
        }) else {
            continue;
        };
        match path.symlink_metadata() {
            Ok(_) => {
                // A directory created between POST and attachment still needs protection.
                let source = args[index + 1].clone();
                args.splice(
                    index..index + 4,
                    ["--ro-bind".into(), source.clone(), source],
                );
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Bubblewrap would create this mount point on the host. Leave it to
                // the trusted terminal user to create any new workspace directories.
                args.drain(index..index + 4);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
