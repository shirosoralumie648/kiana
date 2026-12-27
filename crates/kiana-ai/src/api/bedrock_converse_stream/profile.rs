//! 读取 AWS 配置与凭据文件中的命名配置，解析角色、来源配置及区域等选项。

use super::client_config::{
    BedrockClientConfig, BedrockCredentials, get_configured_bedrock_credentials,
    get_configured_bedrock_region,
};
use super::credentials::ResolvedCredentials;
use super::failure::BedrockFailure;
use super::metadata_credentials::{ecs_container_credentials, imds_credentials};
use super::options::BedrockOptions;
use super::sts::{assume_role, assume_role_with_web_identity};
use crate::types::ProviderEnv;
use crate::utils::provider_env::get_provider_env_value;
use indexmap::IndexMap;
use serde_json::Value;

// ---------------------------------------------------------------------------
// AWS 默认凭据链（`@aws-sdk/credential-provider-node` 的等价物）
// ---------------------------------------------------------------------------

/// 读取 AWS 共享配置文件（INI 风格的极简解析）：返回指定 section 的键值。
///
/// 与 `@smithy/core` 的 `parseIni` 一致：`#`/`;` 注释、`key = value`，小节名区分大小写。
/// 键名统一转小写（调用方按 `aws_access_key_id` 这类小写名查找）。结果分两种：文件
/// 读不到（不存在、无权限、非 UTF-8 等）时返回 `None`；文件可读但没有该小节时返回
/// `Some(empty)`（空表），后者不是错误。
fn read_ini_section(path: &std::path::Path, section: &str) -> Option<IndexMap<String, String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut current: Option<String> = None;
    let mut values = IndexMap::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            current = Some(name.trim().to_string());
            continue;
        }
        if current.as_deref() != Some(section) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        values.insert(key.trim().to_lowercase(), value.trim().to_string());
    }
    Some(values)
}

/// 从 env 取家目录。Windows 也支持 `USERPROFILE`。
fn home_dir(env: Option<&ProviderEnv>) -> Option<std::path::PathBuf> {
    let home = get_provider_env_value("HOME", env);
    #[cfg(windows)]
    let home = home.or_else(|| get_provider_env_value("USERPROFILE", env));
    home.map(std::path::PathBuf::from)
}

/// `AWS_SHARED_CREDENTIALS_FILE` 或 `~/.aws/credentials`。
pub(super) fn credentials_file_path(env: Option<&ProviderEnv>) -> Option<std::path::PathBuf> {
    if let Some(path) = get_provider_env_value("AWS_SHARED_CREDENTIALS_FILE", env) {
        return Some(std::path::PathBuf::from(path));
    }
    home_dir(env).map(|home| home.join(".aws").join("credentials"))
}

/// `AWS_CONFIG_FILE` 或 `~/.aws/config`。
pub(super) fn config_file_path(env: Option<&ProviderEnv>) -> Option<std::path::PathBuf> {
    if let Some(path) = get_provider_env_value("AWS_CONFIG_FILE", env) {
        return Some(std::path::PathBuf::from(path));
    }
    home_dir(env).map(|home| home.join(".aws").join("config"))
}

/// `parseKnownFiles`：config 文件（`[profile x]` / `[default]`）与 credentials 文件合并，
/// credentials 文件里的同名键优先。
///
/// profile 为 `"default"` 时 config 小节名是 `[default]`，否则是 `[profile <name>]`；
/// credentials 文件统一用 `[<name>]`。两个文件都缺失时返回 `None`。
fn aws_profile_values(
    profile: &str,
    env: Option<&ProviderEnv>,
) -> Option<IndexMap<String, String>> {
    let mut merged: IndexMap<String, String> = IndexMap::new();
    if let Some(path) = config_file_path(env) {
        let section = if profile == "default" {
            "default".to_string()
        } else {
            format!("profile {profile}")
        };
        if let Some(values) = read_ini_section(&path, &section) {
            merged.extend(values);
        }
    }
    if let Some(path) = credentials_file_path(env)
        && let Some(values) = read_ini_section(&path, profile)
    {
        merged.extend(values);
    }
    if merged.is_empty() {
        None
    } else {
        Some(merged)
    }
}

/// 从共享配置里读 region（含 `source_profile` 的回退）。
///
/// 当前 profile 没有 region 时沿 `source_profile` 链向上找；最多 8 层，防止循环
/// 或病态配置导致无限递归。找不到返回 `None`。
pub(super) fn profile_region(profile: Option<&str>, env: Option<&ProviderEnv>) -> Option<String> {
    if !crate::utils::provider_env::allows_process_env(env) {
        return None;
    }
    let mut name = profile.unwrap_or("default").to_string();
    for _ in 0..8 {
        let values = aws_profile_values(&name, env);
        let region = values
            .as_ref()
            .and_then(|values| values.get("region"))
            .cloned()
            .filter(|region| !region.is_empty());
        if region.is_some() {
            return region;
        }
        let source = values
            .as_ref()
            .and_then(|values| values.get("source_profile"))
            .cloned()
            .filter(|source| !source.is_empty() && *source != name);
        name = source?;
    }
    None
}

/// 从 profile 的键值里取静态凭据：AK/SK 必须同时存在且非空，session token 可选。
fn static_profile_credentials(values: &IndexMap<String, String>) -> Option<BedrockCredentials> {
    let access_key_id = values.get("aws_access_key_id")?.clone();
    let secret_access_key = values.get("aws_secret_access_key")?.clone();
    if access_key_id.is_empty() || secret_access_key.is_empty() {
        return None;
    }
    Some(BedrockCredentials {
        access_key_id,
        secret_access_key,
        session_token: values
            .get("aws_session_token")
            .cloned()
            .filter(|token| !token.is_empty()),
    })
}

/// `fromIni` 的 `resolveProfileData`（role → static → web identity → process → SSO/未知）。
///
/// 分支顺序：
///
/// 1. `role_arn` 且 `source_profile`/`credential_source` **恰好给了一个**：先解析源
///    凭据，再 `AssumeRole`；`source_profile` 递归时用 `visited` 检测环并报错。
///    两者都给或都不给时不进入该分支，继续后面的静态凭据判断。
/// 2. 静态 AK/SK。
/// 3. `web_identity_token_file` + `role_arn`：读 token 后 `AssumeRoleWithWebIdentity`。
/// 4. `credential_process`：执行命令；失败是 `tryNextLink`，返回 `Ok(None)` 继续找。
/// 5. SSO/login profile 尚未移植，返回 `Ok(None)`。
///
/// ERROR：检测到 profile 环、token 文件读失败、STS 失败都会向上传播；普通“没有该
/// profile/该分支”返回 `Ok(None)`。
pub(super) async fn resolve_profile_credentials(
    profile: &str,
    config: &BedrockClientConfig,
    options: &BedrockOptions,
    visited: &mut Vec<String>,
) -> Result<Option<ResolvedCredentials>, BedrockFailure> {
    let env = options.base.env.as_ref();
    let Some(values) = aws_profile_values(profile, env) else {
        return Ok(None);
    };
    let role_arn = values
        .get("role_arn")
        .cloned()
        .filter(|value| !value.is_empty());
    let source_profile = values
        .get("source_profile")
        .cloned()
        .filter(|value| !value.is_empty());
    let credential_source = values
        .get("credential_source")
        .cloned()
        .filter(|value| !value.is_empty());
    if let Some(role_arn) = role_arn
        && (source_profile.is_some() != credential_source.is_some())
    {
        let source = match (&source_profile, &credential_source) {
            (Some(source_profile), _) => {
                if visited.iter().any(|name| name == source_profile) {
                    return Err(BedrockFailure::named(
                        "Error",
                        format!(
                            "Detected a cycle attempting to resolve credentials for profile {profile}. Profiles visited: {}",
                            visited.join(", ")
                        ),
                    ));
                }
                visited.push(source_profile.clone());
                let source = Box::pin(resolve_profile_credentials(
                    source_profile,
                    config,
                    options,
                    visited,
                ))
                .await?;
                visited.pop();
                let Some(source) = source else {
                    return Ok(None);
                };
                source.credentials
            }
            (_, Some(credential_source)) => {
                // credential_source 只支持三种来源；未知值直接报错（与 SDK 一致）。
                let source = match credential_source.as_str() {
                    "Environment" => get_configured_bedrock_credentials(env),
                    "Ec2InstanceMetadata" => Some(imds_credentials(options).await?.credentials),
                    "EcsContainer" => Some(ecs_container_credentials(options).await?.credentials),
                    other => {
                        return Err(BedrockFailure::named(
                            "Error",
                            format!("Unsupported credential_source {other} in profile {profile}"),
                        ));
                    }
                };
                let Some(source) = source else {
                    return Ok(None);
                };
                source
            }
            _ => return Ok(None),
        };
        let region = profile_region(Some(profile), env)
            .or_else(|| config.region.clone())
            .or_else(|| get_configured_bedrock_region(options))
            .unwrap_or_else(|| "us-east-1".to_string());
        let credentials = assume_role(
            &role_arn,
            values.get("role_session_name").map(String::as_str),
            values.get("external_id").map(String::as_str),
            values.get("duration_seconds").map(String::as_str),
            &region,
            &source,
            options,
        )
        .await?;
        return Ok(Some(credentials));
    }
    if let Some(credentials) = static_profile_credentials(&values) {
        return Ok(Some(ResolvedCredentials::new(credentials, None)));
    }
    if let (Some(token_file), Some(role_arn)) = (
        values
            .get("web_identity_token_file")
            .filter(|value| !value.is_empty()),
        values.get("role_arn").filter(|value| !value.is_empty()),
    ) {
        let credentials = profile_web_identity_credentials(
            profile,
            token_file,
            role_arn,
            values.get("role_session_name").map(String::as_str),
            config,
            options,
        )
        .await?;
        return Ok(Some(credentials));
    }
    if let Some(command) = values
        .get("credential_process")
        .filter(|value| !value.is_empty())
    {
        // `fromProcess` 的失败是 `tryNextLink: true`：继续走后面的 provider。
        return Ok(process_credentials(profile, command).await.ok());
    }
    // SSO / login profile：凭据链的 SSO 分支未移植（见 remainingGaps）。
    Ok(None)
}

async fn profile_web_identity_credentials(
    profile: &str,
    token_file: &str,
    role_arn: &str,
    session_name: Option<&str>,
    config: &BedrockClientConfig,
    options: &BedrockOptions,
) -> Result<ResolvedCredentials, BedrockFailure> {
    let env = options.base.env.as_ref();
    let token = std::fs::read_to_string(token_file).map_err(|error| {
        BedrockFailure::named(
            "Error",
            format!("Unable to read the web identity token file {token_file}: {error}"),
        )
    })?;
    let region = profile_region(Some(profile), env)
        .or_else(|| config.region.clone())
        .or_else(|| get_configured_bedrock_region(options))
        .unwrap_or_else(|| "us-east-1".to_string());
    assume_role_with_web_identity(role_arn, session_name, token.trim(), &region, options).await
}

/// `credential_process`（通过宿主平台的 shell 执行配置命令）。
///
/// 标准输出必须是 JSON：`Version` 必须为 1，`AccessKeyId`/`SecretAccessKey` 非空。
/// 非零退出码、非 JSON、版本不符、凭据缺失都返回错误；注意调用方
/// `resolve_profile_credentials` 会吞掉这些错误并继续下一个 provider（`tryNextLink`）。
async fn process_credentials(
    profile: &str,
    command: &str,
) -> Result<ResolvedCredentials, BedrockFailure> {
    let output = run_credential_process(command)
        .await
        .map_err(|error| BedrockFailure::named("Error", error.to_string()))?;
    if !output.status.success() {
        return Err(BedrockFailure::named(
            "Error",
            format!("Command failed: {command}"),
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(stdout.trim()).map_err(|_| {
        BedrockFailure::named(
            "Error",
            format!("Profile {profile} credential_process returned invalid JSON."),
        )
    })?;
    let version = parsed.get("Version").and_then(Value::as_i64);
    if version != Some(1) {
        return Err(BedrockFailure::named(
            "Error",
            format!("Profile {profile} credential_process did not return Version 1."),
        ));
    }
    let access_key_id = parsed
        .get("AccessKeyId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let secret_access_key = parsed
        .get("SecretAccessKey")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if access_key_id.is_empty() || secret_access_key.is_empty() {
        return Err(BedrockFailure::named(
            "Error",
            format!("Profile {profile} credential_process returned invalid credentials."),
        ));
    }
    Ok(ResolvedCredentials::new(
        BedrockCredentials {
            access_key_id: access_key_id.to_string(),
            secret_access_key: secret_access_key.to_string(),
            session_token: parsed
                .get("SessionToken")
                .and_then(Value::as_str)
                .filter(|token| !token.is_empty())
                .map(str::to_string),
        },
        parsed.get("Expiration").and_then(Value::as_str),
    ))
}

#[cfg(any(unix, windows))]
#[expect(
    clippy::disallowed_methods,
    reason = "kiana-ai 依赖方向禁止依赖 kiana-core（会成环）；凭据进程需保留 sh/cmd 参数与输出语义"
)]
async fn run_credential_process(command: &str) -> std::io::Result<std::process::Output> {
    #[cfg(unix)]
    let mut child = {
        let mut child = tokio::process::Command::new("sh");
        child.arg("-c").arg(command);
        child
    };
    #[cfg(windows)]
    let mut child = {
        let mut child = tokio::process::Command::new("cmd.exe");
        // /S removes only these outer quotes, preserving quotes in the configured command.
        child
            .args(["/D", "/S", "/C"])
            .raw_arg(format!("\"{command}\""));
        child
    };
    child.kill_on_drop(true).output().await
}

#[cfg(not(any(unix, windows)))]
async fn run_credential_process(_command: &str) -> std::io::Result<std::process::Output> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "AWS credential_process requires a Unix or Windows shell",
    ))
}
