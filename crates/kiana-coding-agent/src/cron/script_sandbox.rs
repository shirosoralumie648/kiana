//! 受管脚本的沙箱解析与启动：只允许写任务状态目录，禁止联网。

use std::path::Path;

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_policy::PermissionMode;
use kiana_sandbox::SandboxManager;
use kiana_session::agent_session::sandbox_config::{
    SandboxResolveInputs, SandboxResolveSource, resolve_sandbox,
};

/// 原有行为：只强制关闭网络（会话内 sandbox 仍使用完整层栈）。
pub(crate) fn restrict_sandbox_layers(layers: ConfigLayers) -> ConfigLayers {
    layers.with_layer(ConfigLayer::new(
        ConfigLayerSource::Session,
        serde_json::json!({"sandbox": {"network": {"enabled": false}}}),
    ))
}

/// 去掉所有层里的 `sandbox.mode/filesystem/network`，只保留后端选择。
///
/// 用户层可能配置了 `danger-full-access` 或额外可写目录；直接叠加 Session 层无法把
/// 模式降级，所以受管脚本必须重建一份只用于解析脚本沙箱的层栈。重建后的层只用于
/// `resolve_sandbox`，不影响会话其他配置。
pub(super) fn restrict_script_sandbox_layers(layers: &ConfigLayers) -> ConfigLayers {
    let mut restricted = ConfigLayers::new();
    for layer in layers.layers() {
        let Some(sandbox) = layer
            .value
            .get("sandbox")
            .and_then(serde_json::Value::as_object)
        else {
            restricted.push(layer.clone());
            continue;
        };
        let mut sandbox = sandbox.clone();
        sandbox.remove("mode");
        sandbox.remove("filesystem");
        sandbox.remove("network");
        let mut value = layer.value.clone();
        if let Some(object) = value.as_object_mut() {
            if sandbox.is_empty() {
                object.remove("sandbox");
            } else {
                object.insert("sandbox".to_string(), serde_json::Value::Object(sandbox));
            }
        }
        let mut rebuilt = layer.clone();
        rebuilt.value = value;
        restricted.push(rebuilt);
    }
    restricted
}

/// 解析受管脚本沙箱：强制 `workspace-write`、禁网，唯一可写根是任务状态目录。
pub(super) fn resolve_cron_script_sandbox(
    layers: &ConfigLayers,
    workdir: &Path,
    state_dir: &Path,
) -> Result<SandboxManager, String> {
    let state_dir = state_dir
        .canonicalize()
        .map_err(|error| format!("cannot resolve cron state directory: {error}"))?;
    let state_dir_text = state_dir
        .to_str()
        .ok_or("cron state directory path must be UTF-8")?;
    let restricted = restrict_script_sandbox_layers(layers).with_layer(ConfigLayer::new(
        ConfigLayerSource::Session,
        serde_json::json!({
            "sandbox": {
                "mode": "workspace-write",
                "filesystem": {
                    "writableRoots": [state_dir_text],
                    "readOnlySubpaths": [],
                    "protectDefaults": false,
                },
                "network": {"enabled": false},
            }
        }),
    ));
    let inputs = SandboxResolveInputs {
        cwd: workdir.to_owned(),
        workspace_roots: Vec::new(),
        additional_roots: Vec::new(),
        session_override: Default::default(),
        env: Default::default(),
        platform: kiana_session::agent_session::sandbox_config::SandboxPlatform::current(),
        probe: Default::default(),
    };
    let resolution = resolve_sandbox(
        &restricted,
        PermissionMode::Workspace,
        SandboxResolveSource::Host(&inputs),
    );
    resolution
        .manager
        .native_manager()
        .map_err(|error| error.to_string())
}

/// 启动受管脚本，不附加额外环境变量。
#[cfg(all(test, unix))]
pub(super) fn spawn_managed_script(
    manager: &SandboxManager,
    script: &Path,
) -> Result<tokio::process::Child, String> {
    spawn_managed_script_with_env(manager, script, &[])
}

/// 启动受管脚本，注入 `PATH`、`KIANA_CRON_STATE_DIR` 和调用方给的额外环境变量。
pub(super) fn spawn_managed_script_with_env(
    manager: &SandboxManager,
    script: &Path,
    extra_env: &[(String, String)],
) -> Result<tokio::process::Child, String> {
    use kiana_sandbox::{SpawnOptions, StdioMode};

    if !manager.sandbox_type().is_sandboxed()
        || !manager.policy().requires_sandbox()
        || manager.policy().network_access()
        || manager.policy().writable_roots().len() != 1
    {
        return Err(
            "managed Cron scripts require a read-only sandbox without network access, except for the job state directory"
                .to_owned(),
        );
    }
    let state_dir = &manager.policy().writable_roots()[0];
    let state_dir_arg = state_dir
        .to_str()
        .ok_or("cron state directory path must be UTF-8")?;
    let state_metadata = std::fs::symlink_metadata(state_dir).map_err(|error| error.to_string())?;
    super::security_fs::validate_directory(&state_metadata)
        .and_then(|()| super::security_fs::validate_trusted_permissions(&state_metadata))
        .map_err(|error| error.to_string())?;
    let script_arg = script.to_str().ok_or("managed script path must be UTF-8")?;
    let metadata = std::fs::symlink_metadata(script).map_err(|error| error.to_string())?;
    super::security_fs::validate_file(&metadata)
        .and_then(|()| super::security_fs::validate_trusted_permissions(&metadata))
        .map_err(|error| error.to_string())?;
    let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
        ("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into()),
        ("KIANA_CRON_STATE_DIR".into(), state_dir_arg.into()),
    ];
    env.extend(
        extra_env
            .iter()
            .map(|(key, value)| (key.as_str().into(), value.as_str().into())),
    );
    let options = SpawnOptions {
        cwd: Some(manager.cwd().to_owned()),
        detached: cfg!(unix),
        stdin: StdioMode::Ignore,
        stdout: StdioMode::Pipe,
        stderr: StdioMode::Pipe,
        env: Some(env),
        ..Default::default()
    };
    manager
        .spawn("/bin/sh", &[script_arg.to_owned()], &options)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_layers_strip_mode_filesystem_and_network_but_keep_backend() {
        let layers = ConfigLayers::new()
            .with_layer(ConfigLayer::new(
                ConfigLayerSource::User,
                serde_json::json!({"sandbox": {
                    "mode": "danger-full-access",
                    "backend": "bubblewrap",
                    "filesystem": {"writableRoots": ["/tmp"]},
                    "network": {"enabled": true},
                }}),
            ))
            .with_layer(ConfigLayer::new(
                ConfigLayerSource::Project,
                serde_json::json!({"sandbox": {"mode": "read-only"}}),
            ));
        let restricted = restrict_script_sandbox_layers(&layers);
        let user = &restricted.layers()[0].value["sandbox"];
        assert_eq!(user["backend"], "bubblewrap");
        assert!(user.get("mode").is_none());
        assert!(user.get("filesystem").is_none());
        assert!(user.get("network").is_none());
        assert!(restricted.layers()[1].value.get("sandbox").is_none());
    }
}
