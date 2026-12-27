//! HTTP and CLI entry point for the Worker device pairing exchange.

use std::time::Duration;

use kiana_config::cloud::{CloudError, DeviceSession, cloud_origin, load_device_session, now_ms};
use kiana_core::config::is_offline_mode_enabled;
use kiana_json::js_object::stringify;
use reqwest::{Client, header};
use serde_json::json;
use tokio_util::bytes::Bytes;

use super::{BODY_LIMIT, DeviceAuthResponse, with_device_session};
use crate::cli::setup::Output;
use crate::cloud_error;

async fn request(
    client: &Client,
    base: &str,
    path: &str,
    body: Bytes,
) -> Result<DeviceAuthResponse, CloudError> {
    let mut reply = client
        .post(format!("{base}{path}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                CloudError::Timeout(error)
            } else {
                CloudError::Network(error)
            }
        })?;
    let status = reply.status().as_u16();
    let retry_after = reply
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok()?.parse().ok());
    let mut response = DeviceAuthResponse::new(status, retry_after, Vec::with_capacity(BODY_LIMIT));
    while let Some(chunk) = reply
        .chunk()
        .await
        .map_err(CloudError::ResponseInterrupted)?
    {
        if response.body.0.len().saturating_add(chunk.len()) > BODY_LIMIT {
            return Err(CloudError::ResponseTooLarge { limit: BODY_LIMIT });
        }
        response.body.0.extend_from_slice(&chunk);
    }
    Ok(response)
}

async fn run_online(output: &Output, name: Option<String>) -> Result<(), CloudError> {
    let base = cloud_origin()?.ok_or(
        "未配置 Kiana 账号服务。可选：\n① 用别人提供的服务地址：设置 KIANA_API_BASE_URL 后运行 kiana login --device-code。\n② 自己部署：运行 kiana cloud deploy（需要 Node.js，先运行 npx wrangler login）。\n③ 只在本机使用：无需账号服务；如需登录模型供应商，运行 kiana auth login --provider <名称>。"
    )?;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(CloudError::ClientBuild)?;
    if let Some(name) = name {
        let metadata = json!({"name": name, "os": std::env::consts::OS, "persistent": true});
        let mut grant = super::pair(
            output,
            async |path, body| request(&client, &base, path, body).await,
            Bytes::from(stringify(&metadata)),
            Some(&base),
        )
        .await?;
        if grant.token_type != "Bearer" || !(1..=90 * 86400).contains(&grant.expires_in) {
            return Err(CloudError::InvalidDeviceAuthResponse);
        }
        let device = DeviceSession::new(
            &base,
            grant
                .account_id
                .ok_or(CloudError::InvalidDeviceAuthResponse)?,
            grant.session_id,
            now_ms() + grant.expires_in * 1000,
            std::mem::take(&mut grant.access_token.0),
        )?;
        device.save()?;
        output.write_line_stdout(&format!(
            "设备已登记  {name}  {}\n运行 kiana devices list 查看账号设备。",
            device.device_id
        ));
        crate::product::after_login(output).await;
        return Ok(());
    }
    with_device_session(
        output,
        async |path, body| request(&client, &base, path, body).await,
        async |_| {
            output.write_line_stderr(
                "Device-code preview: authorization succeeded. This command ends the temporary session and discards its credential.",
            );
        },
    )
    .await
}

const USAGE: &str = "Usage: kiana auth device-code [--ephemeral] [--offline]
       kiana login
       kiana login --device-code [--name <设备名>] [--ephemeral]
       kiana devices list [--json] | usage [--json] | revoke <ID> | logout [--local]
       kiana cloud deploy [--name <Worker>] [--yes] [--push] [--force]

login 登记本机并保存私有凭据。auth device-code 或 --ephemeral 只做临时配对。
SSH 环境可在另一台设备的浏览器确认验证码。可用 KIANA_API_BASE_URL 指定自托管地址。
自托管可用 kiana cloud deploy 部署账号服务（需要 Node.js，先运行 npx wrangler login）。";

fn device_name(args: &[String], ephemeral: bool) -> Result<Option<String>, &'static str> {
    let args = args
        .iter()
        .map(String::as_str)
        .filter(|arg| !matches!(*arg, "--ephemeral" | "--offline"))
        .collect::<Vec<_>>();
    match args.as_slice() {
        [] if ephemeral => Ok(None),
        [] => Ok(Some(format!("Kiana · {}", std::env::consts::OS))),
        ["--name", n]
            if !ephemeral
                && !n.trim().is_empty()
                && !n.starts_with('-')
                && n.chars().count() <= 64
                && !n.chars().any(char::is_control) =>
        {
            Ok(Some(n.trim().to_owned()))
        }
        _ => Err("Unknown device authorization option or invalid --name"),
    }
}

pub(crate) async fn run(args: &[String], ephemeral: bool, output: &Output) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        output.write_line_stdout(USAGE);
        return 0;
    }
    let ephemeral = ephemeral || args.iter().any(|arg| arg == "--ephemeral");
    let result: Result<(), CloudError> = if is_offline_mode_enabled()
        || args.iter().any(|arg| arg == "--offline")
    {
        Err(CloudError::Offline)
    } else {
        match device_name(args, ephemeral) {
            Err(e) => Err(e.into()),
            Ok(name) => tokio::select! {
                result = run_online(output, name) => result,
                Ok(()) = tokio::signal::ctrl_c() => Err("Device authorization cancelled".into()),
            },
        }
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            output.write_line_stderr(&format!(
                "Error: {}",
                cloud_error::describe(cloud_error::locale_from_env(), &error)
            ));
            1
        }
    }
}

pub(crate) async fn devices(args: &[String], temporary: bool, output: &Output) -> i32 {
    match device_command(args, temporary).await {
        Ok(message) => {
            output.write_line_stdout(&message);
            0
        }
        Err(reason) => {
            output.write_line_stderr(&cloud_error::describe(
                cloud_error::locale_from_env(),
                &reason,
            ));
            1
        }
    }
}

async fn device_command(args: &[String], temporary: bool) -> Result<String, CloudError> {
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    if matches!(args.as_slice(), ["-h" | "--help"]) {
        return Ok(USAGE.into());
    }
    if temporary {
        return Err("临时会话不能管理本机设备凭据".into());
    }
    if matches!(args.as_slice(), ["logout", "--local"]) {
        kiana_config::cloud::forget_device_session()?;
        return Ok("已移除本机凭据，云端设备尚未吊销。".into());
    }
    let device = load_device_session()?.ok_or(CloudError::NotSignedIn)?;
    match args.as_slice() {
        ["usage"] | ["usage", "--json"] => {
            let request = device.request(reqwest::Method::GET, "/api/usage")?;
            let usage = kiana_config::cloud::account_request(request).await?;
            if args.len() == 2 {
                return Ok(stringify(&usage));
            }
            let day = &usage["today"];
            let mut text = format!(
                "Kiana 今日用量（UTC）  已用 {} / {} 次   成功 {} 次   输入 {} token   输出 {} token   缺用量 {} 次",
                day["requests"],
                usage["limit"],
                day["succeeded"],
                day["inputTokens"],
                day["outputTokens"],
                day["unmetered"]
            );
            // Older account servers only provide the total. Never interpolate
            // a remote label directly into the user's terminal.
            for row in usage["byProtocol"].as_array().into_iter().flatten() {
                use kiana_protocol::hosted::{GEMINI, MESSAGES, OPENAI, RESPONSES};
                let name = match row["api"].as_str() {
                    Some(OPENAI) => "Chat Completions",
                    Some(MESSAGES) => "Messages",
                    Some(RESPONSES) => "Responses",
                    Some(GEMINI) => "Gemini",
                    Some("legacy") => "升级前记录",
                    _ => continue,
                };
                let count = |key: &str| row[key].as_u64().unwrap_or_default();
                text.push_str(&format!(
                    "\n  {name}   {} 次   成功 {} 次   输入 {} token   输出 {} token",
                    count("requests"),
                    count("succeeded"),
                    count("inputTokens"),
                    count("outputTokens")
                ));
            }
            Ok(text)
        }
        ["revoke", id] => {
            device.revoke(id).await?;
            Ok(format!("已吊销设备 {id}"))
        }
        ["logout"] => {
            device.revoke(&device.device_id).await?;
            Ok("已退出并吊销本机凭据".into())
        }
        ["list", "--json"] | ["--json"] => Ok(stringify(&device.devices().await?)),
        [] | ["list"] => {
            let response = device.devices().await?;
            let rows = response
                .get("devices")
                .and_then(|v| v.as_array())
                .ok_or("设备列表无效")?;
            let mut lines = vec![];
            for row in rows {
                let field = |key: &str| {
                    row.get(key)
                        .and_then(|v| v.as_str())
                        .unwrap_or("—")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect::<String>()
                };
                let id = field("id");
                let here = if id == device.device_id {
                    "（本机）"
                } else {
                    ""
                };
                let state = if row["online"] == true {
                    "在线"
                } else {
                    "离线"
                };
                lines.push(format!(
                    "{id}  {state}  {}  {}{here}",
                    field("os"),
                    field("name")
                ));
            }
            Ok(lines.join("\n"))
        }
        _ => Err(USAGE.into()),
    }
}
