//! 选择令牌端点使用的客户端认证方式。
//! 按选定方式构造 Basic 认证头或表单凭据。

use base64::Engine as _;
use kiana_json::js_string::{is_truthy, js_string};
use serde_json::Value;

use crate::auth_provider::JsHeaders;
use crate::oauth::errors::OAuthFailure;
use crate::oauth::types::{OAuthClientInformation, OAuthClientInformationMixed};

use super::protocol_compat::{js_includes, js_length, params_set};

const AUTH_METHODS_FIELD: &str = "token_endpoint_auth_methods_supported";

/// base64（标准字母表、带 padding）：`Buffer.from(...).toString("base64")`。
const BASE64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::STANDARD;

/// `ClientAuthMethod`：令牌端点的客户端认证方式。
///
/// TS: `oauth/flow.ts#ClientAuthMethod`（模块内的类型别名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientAuthMethod {
    /// `"client_secret_basic"`：`Authorization: Basic base64(client_id:client_secret)`。
    ClientSecretBasic,
    /// `"client_secret_post"`：`client_id` + `client_secret` 放在表单体里。
    ClientSecretPost,
    /// `"none"`：只放 `client_id`（公共客户端）。
    None,
}

impl ClientAuthMethod {
    /// TS 的字面量值。
    pub fn as_str(self) -> &'static str {
        match self {
            ClientAuthMethod::ClientSecretBasic => "client_secret_basic",
            ClientAuthMethod::ClientSecretPost => "client_secret_post",
            ClientAuthMethod::None => "none",
        }
    }
}

/// `information.client_secret` 的 JS 真值判定（空串、`0`、`null` 是假值；对象是真值）。
fn has_client_secret(information: &OAuthClientInformationMixed) -> bool {
    is_truthy(information.get("client_secret"))
}

/// `ClientAuthMethod` 的字面量值解析（只对三种已知取值调用）。
fn client_auth_method_from_str(method: &str) -> ClientAuthMethod {
    match method {
        "client_secret_basic" => ClientAuthMethod::ClientSecretBasic,
        "client_secret_post" => ClientAuthMethod::ClientSecretPost,
        _ => ClientAuthMethod::None,
    }
}

/// `selectClientAuthMethod(information, supported)`。
///
/// 顺序：提示值（在三种方法内且 `supported` 为空或包含它）→ `supported` 为空时按是否有 secret
/// 选 basic/none → basic → post → none → 兜底（有 secret 用 post，否则 none）。
///
/// TS: `oauth/flow.ts#selectClientAuthMethod`（模块内）。
pub fn select_client_auth_method(
    information: &OAuthClientInformationMixed,
    supported: &[&str],
) -> ClientAuthMethod {
    let supported: Vec<Value> = supported
        .iter()
        .map(|method| Value::String((*method).to_owned()))
        .collect();
    // 数组的 `length`/`includes` 永远可用，不会抛 TypeError。
    select_client_auth_method_js(information, Some(&Value::Array(supported)))
        .expect("string arrays never throw in selectClientAuthMethod")
}

/// `selectClientAuthMethod` 的 JS 值版本：`supported` 是 `?? []` 之后的原始属性值
/// （`undefined`/`null` 已变成 `None` = `[]`）。字符串的 `length`/`includes` 是 JS 语义
/// （空串等于空列表；非空串按子串匹配），其它类型返回 TypeError 并定位元数据字段。
pub(super) fn select_client_auth_method_js(
    information: &OAuthClientInformationMixed,
    supported: Option<&Value>,
) -> Result<ClientAuthMethod, OAuthFailure> {
    // `"token_endpoint_auth_method" in information ? information.token_endpoint_auth_method : undefined`
    // 再经 `["client_secret_basic", …].includes(hinted)`：只有这三个字符串能通过。
    let hinted = match information.get("token_endpoint_auth_method") {
        Some(Value::String(hinted))
            if matches!(
                hinted.as_str(),
                "client_secret_basic" | "client_secret_post" | "none"
            ) =>
        {
            Some(hinted.as_str())
        }
        _ => None,
    };
    // `supported.length === 0`：`None` 是 `?? []` 的结果；空串/空数组同样是空列表。
    let supported_empty = supported.is_none() || js_length(supported) == Some(0);
    if let Some(hinted) = hinted
        && (supported_empty || js_includes(supported, hinted, AUTH_METHODS_FIELD)?)
    {
        return Ok(client_auth_method_from_str(hinted));
    }
    let secret = has_client_secret(information);
    if supported_empty {
        return Ok(if secret {
            ClientAuthMethod::ClientSecretBasic
        } else {
            ClientAuthMethod::None
        });
    }
    if secret && js_includes(supported, "client_secret_basic", AUTH_METHODS_FIELD)? {
        return Ok(ClientAuthMethod::ClientSecretBasic);
    }
    if secret && js_includes(supported, "client_secret_post", AUTH_METHODS_FIELD)? {
        return Ok(ClientAuthMethod::ClientSecretPost);
    }
    if js_includes(supported, "none", AUTH_METHODS_FIELD)? {
        return Ok(ClientAuthMethod::None);
    }
    Ok(if secret {
        ClientAuthMethod::ClientSecretPost
    } else {
        ClientAuthMethod::None
    })
}

/// `applyClientAuthentication(method, information, headers, params)`。
///
/// basic 缺 secret（JS 真值判定）→ `Error("client_secret_basic requires a client secret")`；
/// basic 用标准 base64（带 padding）编码 UTF-8 的 `String(client_id):String(client_secret)`。
/// 其余方法把 `client_id` 的 `String()` 结果放进表单（缺失即 `"undefined"`），post 且 secret
/// 为真值时再放 `String(client_secret)`。
///
/// TS: `oauth/flow.ts#applyClientAuthentication`（模块内）。
pub fn apply_client_authentication(
    method: ClientAuthMethod,
    information: &OAuthClientInformation,
    headers: &mut JsHeaders,
    params: &mut Vec<(String, String)>,
) -> Result<(), OAuthFailure> {
    // 模板字符串与 `URLSearchParams.set` 都做 `String(value)` 强制转换。
    let client_id = js_string(information.get("client_id"));
    let secret = information.get("client_secret");
    if method == ClientAuthMethod::ClientSecretBasic {
        if !is_truthy(secret) {
            return Err(OAuthFailure::error(
                "client_secret_basic requires a client secret",
            ));
        }
        let encoded = BASE64.encode(format!("{client_id}:{}", js_string(secret)));
        headers.set("Authorization", format!("Basic {encoded}"))?;
        return Ok(());
    }
    params_set(params, "client_id", client_id);
    if method == ClientAuthMethod::ClientSecretPost && is_truthy(secret) {
        params_set(params, "client_secret", js_string(secret));
    }
    Ok(())
}
