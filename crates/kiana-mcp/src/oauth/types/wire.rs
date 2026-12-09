//! Validation and normalization of OAuth metadata, token and client registration responses.

use serde_json::{Map, Value};

use crate::oauth::errors::OAuthFailure;

use super::{
    AuthorizationServerMetadata, OAuthClientInformationFull, OAuthProtectedResourceMetadata,
    OAuthTokens, absent, compact, js_number, object, optional_string, optional_strings,
    optional_url, required_string, safe_url,
};

/// JS 数字 → JSON 值：整数（含 `-0`→`0`）写成整数字面量，其余写成 f64。
///
/// `JSON.stringify` 只看数值，`3600` 与 `3600.0` 都是 `"3600"`；统一存成整数能让
/// `Value` 的相等比较与外部期望（`json!(3600)`）一致。超过 2^53 的整数保留 f64 语义
/// （JS 的 `JSON.parse` 本来就会把它舍入成 f64）。
///
/// `debug_assert!` 记录「写进 JSON 的数字必须有限」这一不变量（`serde_json::Number`
/// 表示不了 NaN/Infinity）。release 构建下断言不生效，若真收到非有限值，
/// `Number::from_f64` 返回 `None`，`unwrap_or_else` 会把它写成 `0`。
fn js_number_value(value: f64) -> Value {
    debug_assert!(
        value.is_finite(),
        "JS numbers written to JSON must be finite"
    );
    if value == 0.0 {
        return Value::Number(serde_json::Number::from(0));
    }
    if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        return Value::Number(serde_json::Number::from(value as i64));
    }
    Value::Number(
        serde_json::Number::from_f64(value).unwrap_or_else(|| serde_json::Number::from(0)),
    )
}

/// 输入对象按 JS 键序重排后的副本（`{...input}` 的键序）。
///
/// 必须克隆：`parse_*` 拿到的是借用的 `&Map`，而结果要在输入的基础上覆盖字段、因此需要
/// 自己的所有权。`sort_js_keys` 顺带重建整棵树（嵌套容器也会递归归一），所以这里是输入的
/// 深拷贝；元数据文档很大时这次复制的代价与输入规模成正比（见 `kiana_json::js_object`
/// 的模块文档）。
fn js_ordered(input: &Map<String, Value>) -> Map<String, Value> {
    match kiana_json::js_object::sort_js_keys(&Value::Object(input.clone())) {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// `{...result, key: value}` / `{...result, key: undefined}`（后者从结果里删除）。
///
/// 有值 → `Map::insert`：键已存在时覆盖并保持原位，否则追加到末尾（indexmap 语义）。
/// `parse_*` 的每个已知字段都经过它。对三个展开输入的 `parse_*`
/// （[`parse_protected_resource_metadata`]、[`parse_authorization_server_metadata`]、
/// [`parse_client_information`]），「校验通过就覆盖、缺省就删除」与 TS 的 `{...input, key}` +
/// `compact` 一一对应；[`parse_oauth_tokens`] 例外：TS 是 `compact({access_token, …})`
/// （没有 `...input`），Rust 从空 `Map` 开始，只按字面量顺序追加已知字段，未知字段不会出现。
///
/// 删除必须用 [`Map::shift_remove`]：`preserve_order` 下 [`Map::remove`] 是 `swap_remove`
/// （把最后一个元素挪到被删位置），而 JS 的 `delete`/`Object.fromEntries` 保留其余键的相对顺序。
fn set_field(fields: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    match value {
        Some(value) => {
            fields.insert(key.to_owned(), value);
        }
        None => {
            fields.shift_remove(key);
        }
    }
}

/// `parseProtectedResourceMetadata(value)`。
///
/// 求值顺序固定为：`object` → `resource` → `authorization_servers`（数组校验后逐项
/// [`safe_url`]）→ `scopes_supported`。错误文案逐字见 §18.1。
pub fn parse_protected_resource_metadata(
    value: &Value,
) -> Result<OAuthProtectedResourceMetadata, OAuthFailure> {
    // 阶段 1：输入必须是 JSON 对象；先复制成 JS 键序的副本，未知字段原样留在副本里。
    let input = object(value, "OAuth protected resource metadata")?;
    let mut fields = js_ordered(input);
    // 阶段 2：按 TS 的求值顺序校验，错误名逐字见 §18.1。resource 缺失/非法最先报；
    // 数组本身不是字符串数组时报 "authorization_servers"，数组元素非法时报
    // "authorization server URL"。空数组保留为 `[]`，与「缺省」不同。
    let resource = safe_url(
        input.get("resource"),
        "OAuth protected resource metadata resource",
    )?;
    let authorization_servers =
        match optional_strings(input.get("authorization_servers"), "authorization_servers")? {
            Some(urls) => Some(
                urls.iter()
                    .map(|url| {
                        safe_url(
                            Some(&Value::String(url.clone())),
                            "authorization server URL",
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            None => None,
        };
    let scopes_supported = optional_strings(input.get("scopes_supported"), "scopes_supported")?;
    // 阶段 3：把校验后的值写回副本（已存在的键保持原位，缺失的键追加到末尾），再 compact。
    set_field(&mut fields, "resource", Some(Value::String(resource)));
    set_field(
        &mut fields,
        "authorization_servers",
        authorization_servers
            .map(|urls| Value::Array(urls.into_iter().map(Value::String).collect())),
    );
    set_field(
        &mut fields,
        "scopes_supported",
        scopes_supported
            .map(|scopes| Value::Array(scopes.into_iter().map(Value::String).collect())),
    );
    Ok(OAuthProtectedResourceMetadata::from_fields(compact(fields)))
}

/// `parseAuthorizationServerMetadata(value)`。
///
/// `response_types_supported` 先于其它字段校验（`!responseTypes` → `Invalid
/// response_types_supported`）；布尔字段用 `typeof === "boolean"` 判定，非布尔 → 省略。
pub fn parse_authorization_server_metadata(
    value: &Value,
) -> Result<AuthorizationServerMetadata, OAuthFailure> {
    let input = object(value, "authorization server metadata")?;
    let mut fields = js_ordered(input);
    // TS 先求值 `responseTypes` 再校验其它字段：缺失、null 或 "" 都先报
    // `Invalid response_types_supported`（空对象也先报它，而不是 issuer，测试锁定）。
    let response_types = optional_strings(
        input.get("response_types_supported"),
        "response_types_supported",
    )?;
    let Some(response_types) = response_types else {
        return Err(OAuthFailure::error("Invalid response_types_supported"));
    };
    let issuer = safe_url(input.get("issuer"), "authorization server issuer")?;
    let authorization_endpoint = safe_url(
        input.get("authorization_endpoint"),
        "authorization endpoint",
    )?;
    let token_endpoint = safe_url(input.get("token_endpoint"), "token endpoint")?;
    let registration_endpoint =
        optional_url(input.get("registration_endpoint"), "registration endpoint")?;
    let scopes_supported = optional_strings(input.get("scopes_supported"), "scopes_supported")?;
    let grant_types_supported =
        optional_strings(input.get("grant_types_supported"), "grant_types_supported")?;
    let token_endpoint_auth_methods_supported = optional_strings(
        input.get("token_endpoint_auth_methods_supported"),
        "token_endpoint_auth_methods_supported",
    )?;
    let code_challenge_methods_supported = optional_strings(
        input.get("code_challenge_methods_supported"),
        "code_challenge_methods_supported",
    )?;
    // `typeof input.x === "boolean" ? input.x : undefined`：非布尔（含 null、数字、
    // 字符串）一律省略，不报错。
    let client_id_metadata_document_supported = input
        .get("client_id_metadata_document_supported")
        .and_then(Value::as_bool);
    let authorization_response_iss_parameter_supported = input
        .get("authorization_response_iss_parameter_supported")
        .and_then(Value::as_bool);

    // 全部字段校验通过后才写回：任何 `Err` 都在构造结果前返回，不会留下部分对象。
    let strings = |items: Vec<String>| Value::Array(items.into_iter().map(Value::String).collect());
    set_field(&mut fields, "issuer", Some(Value::String(issuer)));
    set_field(
        &mut fields,
        "authorization_endpoint",
        Some(Value::String(authorization_endpoint)),
    );
    set_field(
        &mut fields,
        "token_endpoint",
        Some(Value::String(token_endpoint)),
    );
    set_field(
        &mut fields,
        "registration_endpoint",
        registration_endpoint.map(Value::String),
    );
    set_field(
        &mut fields,
        "scopes_supported",
        scopes_supported.map(strings),
    );
    set_field(
        &mut fields,
        "response_types_supported",
        Some(strings(response_types)),
    );
    set_field(
        &mut fields,
        "grant_types_supported",
        grant_types_supported.map(strings),
    );
    set_field(
        &mut fields,
        "token_endpoint_auth_methods_supported",
        token_endpoint_auth_methods_supported.map(strings),
    );
    set_field(
        &mut fields,
        "code_challenge_methods_supported",
        code_challenge_methods_supported.map(strings),
    );
    set_field(
        &mut fields,
        "client_id_metadata_document_supported",
        client_id_metadata_document_supported.map(Value::Bool),
    );
    set_field(
        &mut fields,
        "authorization_response_iss_parameter_supported",
        authorization_response_iss_parameter_supported.map(Value::Bool),
    );
    Ok(AuthorizationServerMetadata::from_fields(compact(fields)))
}

/// `parseOAuthTokens(value)`。
///
/// `expires_in` 的 `Number()` 转换与有限性检查在 `access_token` 之前完成（TS 里
/// `const expires = ...` 先于 `compact({...})` 求值），所以 `{access_token:"a", expires_in:"x"}`
/// 报 `Invalid expires_in`。
pub fn parse_oauth_tokens(value: &Value) -> Result<OAuthTokens, OAuthFailure> {
    let input = object(value, "OAuth token response")?;
    // 注意：本函数**不**展开输入（`compact({access_token, …})` 没有 `...input`），所以未知字段
    // 会被丢弃、键序固定为字面量顺序 —— 与 `parseProtectedResourceMetadata` 等相反。
    let mut fields = Map::new();
    // 先算 expires：TS 里 `const expires = ...` 位于对象字面量之前，因此
    // `Invalid expires_in` 的优先级高于下面所有必填字段。`absent` 恰好覆盖 TS 的
    // `undefined`/`null`/`""` 三种缺省——注意这里**不能**套用 `Number(null) === 0` 的直觉。
    let expires = match input.get("expires_in") {
        Some(item) if !absent(Some(item)) => Some(js_number(item)),
        _ => None,
    };
    if let Some(expires) = expires
        && !expires.is_finite()
    {
        return Err(OAuthFailure::error("Invalid expires_in"));
    }
    let access_token = required_string(input.get("access_token"), "access_token")?;
    let token_type = required_string(input.get("token_type"), "token_type")?;
    let scope = optional_string(input.get("scope"), "scope")?;
    let refresh_token = optional_string(input.get("refresh_token"), "refresh_token")?;
    let id_token = optional_string(input.get("id_token"), "id_token")?;
    set_field(
        &mut fields,
        "access_token",
        Some(Value::String(access_token)),
    );
    set_field(&mut fields, "token_type", Some(Value::String(token_type)));
    set_field(&mut fields, "expires_in", expires.map(js_number_value));
    set_field(&mut fields, "scope", scope.map(Value::String));
    set_field(
        &mut fields,
        "refresh_token",
        refresh_token.map(Value::String),
    );
    set_field(&mut fields, "id_token", id_token.map(Value::String));
    Ok(OAuthTokens::from_fields(compact(fields)))
}

/// `parseClientInformation(value)`。
///
/// 先展开输入（客户端元数据字段保留），然后校验 `client_id`（必填）、`client_secret`
/// （可选）、两个时间戳（`typeof === "number"`，否则省略）、`redirect_uris`
/// （可选数组，缺省为 `[]`）。
pub fn parse_client_information(value: &Value) -> Result<OAuthClientInformationFull, OAuthFailure> {
    let input = object(value, "OAuth client registration response")?;
    let mut fields = js_ordered(input);
    // 与 `parseOAuthTokens` 不同：这里先展开输入（`{...input}`），客户端元数据与未知字段
    // 全部保留；下面写回已知字段时，已存在的键原位覆盖、缺失的键追加到末尾。
    let client_id = required_string(input.get("client_id"), "client_id")?;
    let client_secret = optional_string(input.get("client_secret"), "client_secret")?;
    // `typeof value === "number"`：只有 JSON 数字保留（包括 0 与负数）；数字字符串、
    // null、布尔都被删除（不是报错）。
    let client_id_issued_at = input
        .get("client_id_issued_at")
        .filter(|item| item.is_number())
        .map(|item| js_number_value(item.as_f64().unwrap_or(f64::NAN)));
    let client_secret_expires_at = input
        .get("client_secret_expires_at")
        .filter(|item| item.is_number())
        .map(|item| js_number_value(item.as_f64().unwrap_or(f64::NAN)));
    // 缺省或 null → `[]`；`""` 不是缺省，会报 `Invalid redirect_uris`。写回的是新数组：
    // 键已存在时原位替换（值可能从 null 变成 `[]`），不存在时追加到末尾。
    let redirect_uris =
        optional_strings(input.get("redirect_uris"), "redirect_uris")?.unwrap_or_default();
    set_field(&mut fields, "client_id", Some(Value::String(client_id)));
    set_field(
        &mut fields,
        "client_secret",
        client_secret.map(Value::String),
    );
    set_field(&mut fields, "client_id_issued_at", client_id_issued_at);
    set_field(
        &mut fields,
        "client_secret_expires_at",
        client_secret_expires_at,
    );
    set_field(
        &mut fields,
        "redirect_uris",
        Some(Value::Array(
            redirect_uris.into_iter().map(Value::String).collect(),
        )),
    );
    Ok(OAuthClientInformationFull::from_fields(compact(fields)))
}
