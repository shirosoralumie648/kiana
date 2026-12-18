//! 解析 Bedrock 凭据来源及到期时间。缓存命中时还要检查剩余有效期，避免在流开始前用到过期凭据。

use super::client_config::{
    BedrockClientConfig, BedrockCredentials, get_configured_bedrock_region,
};
use super::failure::BedrockFailure;
use super::metadata_credentials::remote_provider_credentials;
use super::options::BedrockOptions;
use super::profile::{
    config_file_path, credentials_file_path, profile_region, resolve_profile_credentials,
};
use super::sts::assume_role_with_web_identity;
use crate::http::ExpiringTokenCache;
use crate::types::ProviderEnv;
use crate::utils::provider_env::get_provider_env_value;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, UNIX_EPOCH};

pub(super) struct ResolvedCredentials {
    pub credentials: BedrockCredentials,
    expiration: Option<DateTime<Utc>>,
}

impl ResolvedCredentials {
    pub(super) fn new(credentials: BedrockCredentials, expiration: Option<&str>) -> Self {
        Self {
            credentials,
            expiration: expiration
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                .map(|expiration| expiration.to_utc()),
        }
    }

    fn remaining_lifetime(&self) -> Result<Option<Duration>, BedrockFailure> {
        self.expiration
            .map(|expiration| {
                (expiration - Utc::now())
                    .to_std()
                    .ok()
                    .filter(|lifetime| !lifetime.is_zero())
                    .ok_or_else(|| BedrockFailure::named("Error", "AWS credentials have expired"))
            })
            .transpose()
    }
}

type CredentialCache = ExpiringTokenCache<[u8; 32], BedrockCredentials>;

static CREDENTIAL_CACHE: OnceLock<CredentialCache> = OnceLock::new();

/// 默认凭据链：`fromIni` → `fromTokenFile` → ECS/IMDS → `Could not load credentials...`。
///
/// 顺序与 AWS SDK 的 Node 默认链一致，第一个成功的来源胜出：先看显式配置的静态
/// 凭据，再按 profile 解析（可能触发 AssumeRole/credential_process），然后环境里的
/// web identity，最后容器/EC2 元数据。全部失败才返回固定文案的错误。
pub(super) async fn resolve_bedrock_credentials(
    config: &BedrockClientConfig,
    options: &BedrockOptions,
) -> Result<BedrockCredentials, BedrockFailure> {
    if let Some(credentials) = &config.credentials {
        return Ok(credentials.clone());
    }
    if !crate::utils::provider_env::allows_process_env(options.base.env.as_ref()) {
        return Err(BedrockFailure::named(
            "Error",
            "Scoped provider requests require explicit Bedrock credentials",
        ));
    }
    let resolve = async {
        let resolved = resolve_credential_chain(config, options).await?;
        let lifetime = resolved.remaining_lifetime()?;
        Ok((resolved.credentials, lifetime))
    };
    let resolve = async {
        // Injected transports can resolve a different account for the same endpoint.
        if options.base.fetch.is_some() {
            return resolve.await.map(|(credentials, _)| credentials);
        }
        CREDENTIAL_CACHE
            .get_or_init(|| ExpiringTokenCache::new(Duration::from_secs(120)))
            .get_or_try_refresh(credential_cache_key(config, options), resolve)
            .await
    };
    let Some(signal) = &options.base.signal else {
        return resolve.await;
    };
    tokio::select! {
        biased;
        _ = signal.cancelled() => Err(BedrockFailure::Aborted(crate::http::reqwest_client::ABORTED_MESSAGE.into())),
        credentials = resolve => credentials,
    }
}

async fn resolve_credential_chain(
    config: &BedrockClientConfig,
    options: &BedrockOptions,
) -> Result<ResolvedCredentials, BedrockFailure> {
    let profile = config.profile.clone().unwrap_or_else(|| "default".into());
    if let Some(credentials) =
        resolve_profile_credentials(&profile, config, options, &mut Vec::new()).await?
    {
        return Ok(credentials);
    }
    if let Some(credentials) = web_identity_env_credentials(config, options).await? {
        return Ok(credentials);
    }
    if let Some(credentials) = remote_provider_credentials(config, options).await? {
        return Ok(credentials);
    }
    Err(BedrockFailure::named(
        "Error",
        "Could not load credentials from any providers",
    ))
}

fn credential_cache_key(config: &BedrockClientConfig, options: &BedrockOptions) -> [u8; 32] {
    let env = options.base.env.as_ref();
    let mut digest = Sha256::new();
    for value in [config.profile.as_deref(), config.region.as_deref()] {
        hash_field(&mut digest, value.unwrap_or_default().as_bytes());
    }
    let working_dir = std::env::current_dir().unwrap_or_default();
    hash_field(&mut digest, working_dir.as_os_str().as_encoded_bytes());
    // Include the effective values from the same scoped environment used by the AWS chain.
    for key in [
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "AWS_REGION",
        "AWS_DEFAULT_REGION",
        "AWS_ROLE_ARN",
        "AWS_ROLE_SESSION_NAME",
        "AWS_ENDPOINT_URL_STS",
        "AWS_STS_REGIONAL_ENDPOINTS",
        "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
        "AWS_CONTAINER_CREDENTIALS_FULL_URI",
        "AWS_CONTAINER_AUTHORIZATION_TOKEN",
        "AWS_EC2_METADATA_DISABLED",
        "AWS_EC2_METADATA_SERVICE_ENDPOINT",
    ] {
        let value = get_provider_env_value(key, env).unwrap_or_default();
        hash_field(&mut digest, value.as_bytes());
    }
    for path in [
        config_file_path(env),
        credentials_file_path(env),
        env_path("AWS_WEB_IDENTITY_TOKEN_FILE", env),
        env_path("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE", env),
    ] {
        hash_credential_file(&mut digest, path.as_deref());
    }
    digest.finalize().into()
}

fn env_path(name: &str, env: Option<&ProviderEnv>) -> Option<std::path::PathBuf> {
    get_provider_env_value(name, env).map(std::path::PathBuf::from)
}

fn hash_credential_file(digest: &mut Sha256, path: Option<&Path>) {
    let Some(path) = path else {
        hash_field(digest, &[]);
        return;
    };
    let absolute = std::path::absolute(path);
    let path = absolute.as_deref().unwrap_or(path);
    hash_field(digest, path.as_os_str().as_encoded_bytes());
    if let Ok(metadata) = std::fs::metadata(path) {
        digest.update([1]);
        digest.update(metadata.len().to_le_bytes());
        if let Some(modified) = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        {
            hash_field(digest, &modified.as_nanos().to_le_bytes());
        } else {
            hash_field(digest, &[]);
        }
    } else {
        digest.update([0]);
    }
}

fn hash_field(digest: &mut Sha256, value: &[u8]) {
    digest.update(value.len().to_le_bytes());
    digest.update(value);
}

/// `AWS_ROLE_ARN` + `AWS_WEB_IDENTITY_TOKEN_FILE`（`fromTokenFile`）。
///
/// 两个变量缺一就返回 `Ok(None)`；token 文件读失败是硬错误。region 依次取
/// config.region → profile → 显式配置 → `us-east-1`。
async fn web_identity_env_credentials(
    config: &BedrockClientConfig,
    options: &BedrockOptions,
) -> Result<Option<ResolvedCredentials>, BedrockFailure> {
    let env = options.base.env.as_ref();
    let Some(role_arn) = get_provider_env_value("AWS_ROLE_ARN", env) else {
        return Ok(None);
    };
    let Some(token_file) = get_provider_env_value("AWS_WEB_IDENTITY_TOKEN_FILE", env) else {
        return Ok(None);
    };
    let token = std::fs::read_to_string(&token_file).map_err(|error| {
        BedrockFailure::named(
            "Error",
            format!("Unable to read the web identity token file {token_file}: {error}"),
        )
    })?;
    let region = config
        .region
        .clone()
        .or_else(|| profile_region(config.profile.as_deref(), env))
        .or_else(|| get_configured_bedrock_region(options))
        .unwrap_or_else(|| "us-east-1".to_string());
    let session_name = get_provider_env_value("AWS_ROLE_SESSION_NAME", env);
    let credentials = assume_role_with_web_identity(
        &role_arn,
        session_name.as_deref(),
        token.trim(),
        &region,
        options,
    )
    .await?;
    Ok(Some(credentials))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_credentials_have_a_real_lifetime() {
        let credentials = BedrockCredentials::default();
        let future = (Utc::now() + chrono::TimeDelta::minutes(30)).to_rfc3339();
        let resolved = ResolvedCredentials::new(credentials.clone(), Some(&future));
        let lifetime = resolved
            .remaining_lifetime()
            .expect("valid expiry")
            .unwrap();
        assert!(lifetime <= Duration::from_secs(1800));
        assert!(lifetime > Duration::from_secs(1700));
        assert_eq!(
            ResolvedCredentials::new(credentials.clone(), None)
                .remaining_lifetime()
                .expect("static credentials"),
            None
        );
        assert!(
            ResolvedCredentials::new(credentials, Some("1970-01-01T00:00:00Z"))
                .remaining_lifetime()
                .is_err()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn caches_expiring_process_credentials_per_profile() {
        struct TempDirectory(std::path::PathBuf);
        impl Drop for TempDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let path = std::env::temp_dir().join(format!("bedrock-cache-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).expect("create fixture directory");
        let directory = TempDirectory(path);
        let config_path = directory.0.join("config");
        let output_path = directory.0.join("output.json");
        let output_arg = output_path.to_string_lossy().replace('\'', "'\\''");
        std::fs::write(
            &config_path,
            format!(
                "[profile first]\ncredential_process = cat '{output_arg}'\n\
                    [profile second]\ncredential_process = cat '{output_arg}'\n"
            ),
        )
        .expect("write config");
        let write_credentials = |access_key: &str| {
            let expires = (Utc::now() + chrono::TimeDelta::minutes(30)).to_rfc3339();
            std::fs::write(
                &output_path,
                format!(r#"{{"Version":1,"AccessKeyId":"{access_key}","SecretAccessKey":"secret","Expiration":"{expires}"}}"#),
            )
            .expect("write process output");
        };
        let mut options = BedrockOptions::default();
        options.base.env = Some(ProviderEnv::from_iter([
            (
                "AWS_CONFIG_FILE".into(),
                config_path.to_string_lossy().into_owned(),
            ),
            (
                "AWS_SHARED_CREDENTIALS_FILE".into(),
                directory
                    .0
                    .join("credentials")
                    .to_string_lossy()
                    .into_owned(),
            ),
        ]));
        let mut config = BedrockClientConfig {
            profile: Some("first".into()),
            ..Default::default()
        };
        write_credentials("original");
        let first = resolve_bedrock_credentials(&config, &options)
            .await
            .unwrap();
        assert_eq!(first.access_key_id, "original");
        write_credentials("updated");
        let cached = resolve_bedrock_credentials(&config, &options)
            .await
            .unwrap();
        assert_eq!(cached.access_key_id, "original");
        config.profile = Some("second".into());
        let second = resolve_bedrock_credentials(&config, &options)
            .await
            .unwrap();
        assert_eq!(second.access_key_id, "updated");
    }
}
