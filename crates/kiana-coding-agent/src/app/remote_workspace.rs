//! 为远端工具建立 SSH 工作区连接。帮助和模型列表无需连接，连接错误交回运行时工厂。

use std::path::Path;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use kiana_config::settings::SettingsManager;
use kiana_session::integrations::git::{
    SystemGitRunner, collect_git_status_snapshot, format_git_status_prompt,
};
use std::sync::Arc;

use kiana_session::agent_session_runtime::AgentSessionRuntimeError;
use kiana_tools::remote::tool_operations::RemoteToolOperations;
use kiana_tools::remote::{SshConnectOptions, SshTarget, ssh_connection};

use crate::cli::args::{Args, RemoteLocation, remote_availability_error};
use crate::cli::setup::Output;

pub(super) async fn connect_remote_workspace(
    args: &Args,
    output: &Output,
) -> Result<Option<Arc<RemoteToolOperations>>, AgentSessionRuntimeError> {
    let Some(location) = args.remote.as_ref() else {
        return Ok(None);
    };
    if let Some(error) = remote_availability_error(args) {
        return Err(AgentSessionRuntimeError::Other(error.to_owned()));
    }
    if args.help || args.list_models.is_some() {
        return Ok(None);
    }
    let location = RemoteLocation::parse(location)
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_owned()))?;
    let known_hosts = kiana_core::home_dir()
        .filter(|path| path.is_absolute())
        .ok_or_else(|| {
            AgentSessionRuntimeError::Other(
                "Cannot locate the home directory for SSH host key verification".to_owned(),
            )
        })?
        .join(".ssh")
        .join("known_hosts");
    let mut target = SshTarget::new(
        &location.host,
        known_hosts.to_string_lossy(),
        location.host_key_alias(),
    );
    target.user = Some(location.user);
    target.port = location.port.map(u32::from);
    let mut options = SshConnectOptions::new(target);
    options.binary = std::env::var_os("KIANA_ENV_DAEMON")
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string_lossy().into_owned());
    let output = output.clone();
    options.on_log = Some(Arc::new(move |message| output.write_stderr(message)));
    let connection = ssh_connection(options).connection;
    let cwd = args.remote_cwd.as_deref().or(location.cwd.as_deref());
    RemoteToolOperations::connect(connection, cwd)
        .await
        .map(|remote| Some(Arc::new(remote)))
        .map_err(|error| {
            AgentSessionRuntimeError::Other(format!("Could not open remote workspace: {error}"))
        })
}

pub(super) async fn session_git_status(
    settings_manager: &SettingsManager,
    cwd: &str,
) -> Option<String> {
    let git_settings = settings_manager.get_git_settings();
    if git_settings.status_context.enabled {
        let cancel = CancellationToken::new();
        let timeout = Duration::from_millis(100);
        let runner = SystemGitRunner::default().with_timeout(timeout);
        let snapshot = tokio::time::timeout(
            timeout,
            collect_git_status_snapshot(
                &runner,
                Path::new(cwd),
                &git_settings.status_context,
                &cancel,
            ),
        )
        .await;
        cancel.cancel();
        snapshot
            .ok()
            .and_then(Result::ok)
            .flatten()
            .as_ref()
            .map(format_git_status_prompt)
    } else {
        None
    }
}
