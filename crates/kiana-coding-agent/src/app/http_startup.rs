//! 在模型和集成服务创建前应用 HTTP 配置，避免各客户端自行解释启动参数。

use super::support::select_http_proxy_settings;
use crate::cli::setup::{CliExit, CliResult, Output, Style};
use kiana_config::settings::SettingsManager;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource};
use kiana_core::http_dispatcher::{
    TlsEnvInput, TlsSettingsInput, apply_http_proxy_settings, apply_http_proxy_settings_override,
    configure_http_dispatcher_with_tls, resolve_tls_options,
};
use std::path::PathBuf;
use std::sync::Arc;

pub(super) fn configure_startup_http(
    settings: &SettingsManager,
    cli_layer: Option<&Arc<ConfigLayer>>,
    ephemeral: bool,
    output: &Output,
) -> CliResult<()> {
    let fail = |message: &str| {
        output.write_line_stderr(&Style::detect().red(&format!("Error: {message}")));
        CliExit::new(1)
    };
    let idle_timeout = settings
        .get_http_idle_timeout_ms()
        .map_err(|error| fail(&error.to_string()))?;
    let cli_proxy = cli_layer
        .and_then(|layer| layer.value.get("httpProxy"))
        .and_then(serde_json::Value::as_str);
    let user_proxy = (!ephemeral)
        .then(|| settings.get_global_settings().http_proxy)
        .flatten();
    match select_http_proxy_settings(cli_proxy, user_proxy.as_deref()) {
        Some((proxy, true)) => {
            if proxy.contains('\0') {
                return Err(fail("httpProxy cannot contain a NUL byte"));
            }
            apply_http_proxy_settings_override(proxy);
        }
        None if ephemeral => apply_http_proxy_settings_override(""),
        fallback => apply_http_proxy_settings(fallback.map(|(proxy, _)| proxy)),
    }

    let http = settings.get_http_settings();
    let ca_from_untrusted_project = !settings.is_project_trusted()
        && matches!(
            settings.resolved().origin("http.caFile"),
            Some(ConfigLayerSource::Project | ConfigLayerSource::Local)
        );
    let tls = resolve_tls_options(
        &TlsSettingsInput {
            ca_file: http.ca_file.map(PathBuf::from),
            client_cert: http.client_cert.map(PathBuf::from),
            client_key: http.client_key.map(PathBuf::from),
            client_key_passphrase: http.client_key_passphrase,
            ca_from_untrusted_project,
        },
        &TlsEnvInput::from_env(),
    )
    .map_err(|error| fail(&format!("{}: {}", error.code, error.message)))?;
    for warning in &tls.warnings {
        output.write_line_stderr(&Style::detect().yellow(&format!("Warning: {warning}")));
    }
    configure_http_dispatcher_with_tls(idle_timeout as i64, &tls)
        .map_err(|error| fail(&error.to_string()))?;
    Ok(())
}
