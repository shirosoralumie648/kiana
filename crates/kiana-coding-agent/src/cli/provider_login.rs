//! Provider authentication policy shared by the interactive terminal and
//! `kiana auth`. Keep public labels separate from the credential itself.
use kiana_ai::auth::{
    login::credential_page,
    oauth::openai_chatgpt::OpenAIChatGPTOAuth,
    types::{Credential, LoginOptions, OAuthCredential},
};
use kiana_ai::utils::abort::AbortScope;
use kiana_config::settings::{CredentialsStoreMode, SettingsManager};

use super::auth_status::public_status_value;
use crate::{credential_store_factory::InvocationCredentialStore, ephemeral::clear_credential};

pub(crate) fn headless() -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    set("SSH_CONNECTION")
        || set("SSH_TTY")
        || set("SSH_CLIENT")
        || (cfg!(target_os = "linux") && !set("DISPLAY") && !set("WAYLAND_DISPLAY"))
}

pub(crate) fn key_page(
    runtime: &kiana_config::models::runtime::ModelRuntime,
    id: &str,
) -> Option<&'static str> {
    (runtime.provider_login_method(id) == kiana_ai::auth::login::LoginMethod::for_provider(id))
        .then(|| credential_page(id))
        .flatten()
}

pub(crate) fn setup_link(
    runtime: &kiana_config::models::runtime::ModelRuntime,
    id: &str,
) -> &'static str {
    key_page(runtime, id).unwrap_or("请向该渠道的管理员申请凭据")
}

pub(crate) fn options(mode: CredentialsStoreMode) -> LoginOptions {
    if mode == CredentialsStoreMode::Ephemeral {
        let host = uuid::Uuid::new_v4().to_string();
        return LoginOptions {
            get_device_id: Some(std::sync::Arc::new(move || host.clone())),
            ..Default::default()
        };
    }
    let path = std::path::PathBuf::from(kiana_config::auth::storage::default_auth_path());
    LoginOptions {
        registration_dir: Some(path.with_file_name("chatgpt-accounts")),
        ..Default::default()
    }
}

/// Only open known authorization pages. Enterprise device codes remain
/// available for manual use without launching a URL supplied by a gateway.
pub(crate) fn open_authorization(link: &str) {
    if headless() || link.chars().any(char::is_control) {
        return;
    }
    let Ok(url) = url::Url::parse(link) else {
        return;
    };
    if url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            (url.host_str(), url.path()),
            (Some("auth.openai.com"), "/api/accounts/authorize")
                | (Some("openrouter.ai"), "/auth")
                | (Some("github.com"), "/login/device")
        )
    {
        kiana_core::clipboard::open_browser(link);
    }
}

/// OAuth refresh is scheduled early. Display the actual server expiry where
/// available. OpenRouter's permanent key has no meaningful expiration date.
pub(crate) fn expires_at(account: &OAuthCredential) -> Option<i64> {
    let ms = account
        .get("expiresAt")
        .and_then(|v| v.as_i64())
        .unwrap_or(account.expires as i64);
    (ms > 0 && ms < 253_402_300_800_000).then_some(ms)
}

pub(crate) fn format_expiry(expires: Option<i64>) -> String {
    expires
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|at| {
            format!(
                "到期 {}",
                at.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M %:z")
            )
        })
        .unwrap_or_else(|| "无固定到期时间".into())
}

pub(crate) fn signed_in(credential: &Credential) -> String {
    let Some(oauth) = credential.as_oauth() else {
        return "已登录 · API 密钥".into();
    };
    let email = oauth
        .get_str("email")
        .and_then(|s| public_status_value(s, &[&oauth.access, &oauth.refresh]));
    let account = email.map(|s| format!("{s} · ")).unwrap_or_default();
    let expires = expires_at(oauth);
    let state = if expires.is_some_and(|at| at <= chrono::Utc::now().timestamp_millis()) {
        "已过期"
    } else {
        "已登录"
    };
    format!("{state} · {account}{}", format_expiry(expires))
}

/// Attempt server revocation first. A disconnected machine must always be
/// able to remove its own credentials. Only this installation's verified
/// ChatGPT client can supply a refresh token to the revocation endpoint.
pub(crate) async fn revocation_warning(
    settings: &SettingsManager,
    provider: &str,
    offline: bool,
) -> Option<&'static str> {
    if provider != "openai" {
        return None;
    }
    let warning = "无法确认 ChatGPT 已撤销服务器会话，请在账号设置中检查授权。";
    let Ok(store) = InvocationCredentialStore::open(settings, true).await else {
        return Some(warning);
    };
    let saved = store.store().read(provider, Default::default()).await;
    let credential = match saved {
        Ok(Some(credential)) => credential,
        Ok(None) => return None,
        Err(_) => return Some(warning),
    };
    let revoked = match credential.as_oauth() {
        None => true,
        Some(_) if offline || kiana_core::config::is_offline_mode_enabled() => false,
        Some(account) => {
            OpenAIChatGPTOAuth::new()
                .revoke(account, &AbortScope::new())
                .await
        }
    };
    clear_credential(credential);
    (!revoked).then_some(warning)
}
