//! 按 SigV4 规范化请求并生成签名。发送时的主机名、请求体与签名时使用的值必须一致。

// ---------------------------------------------------------------------------
// SigV4 / 凭据
// ---------------------------------------------------------------------------

/// SigV4 签名输入。
///
/// 包含 canonical request 需要的全部信息。`path` 与 `query` 必须已经按 SigV4 规则
/// 编码（本文件的调用方用 `AWS_URI_ENCODE_SET` 处理 modelId 与表单参数）。
pub struct SigV4Request<'a> {
    /// HTTP 方法（大写，如 `"POST"`）。
    pub method: &'a str,
    /// 已百分号编码的路径（以 `/` 开头）。
    pub path: &'a str,
    /// 已排序的 query（`a=b&c=d`），可为空。
    pub query: &'a str,
    /// 待签名的头；名字大小写不敏感（内部统一转小写），应包含真实 `host`。
    pub headers: &'a [(String, String)],
    /// 原始请求体字节，用于 payload 的 SHA-256。
    pub body: &'a [u8],
    /// 签名 scope 里的 region（如 `us-east-1`）。
    pub region: &'a str,
    /// 签名 scope 里的服务名：Bedrock 用 `"bedrock"`，STS 用 `"sts"`。
    pub service: &'a str,
    /// AWS access key id。
    pub access_key_id: &'a str,
    /// AWS secret access key（只参与派生签名密钥）。
    pub secret_access_key: &'a str,
    /// 临时凭据的会话令牌；有值时附加 `x-amz-security-token` 并纳入签名。
    pub session_token: Option<&'a str>,
    /// `YYYYMMDDTHHMMSSZ`。
    pub amz_date: &'a str,
}

fn hex_sha256(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    use hmac::{KeyInit as _, Mac as _};
    let mut mac =
        hmac::Hmac::<sha2::Sha256>::new_from_slice(key).expect("hmac accepts any key size");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// 计算 SigV4 `Authorization` 头的值（同时返回需要加入请求的 `x-amz-date`/安全令牌头）。
///
/// 返回 `(authorization, headers_to_send)`。`headers_to_send` 是调用方应实际发送的
/// 完整头：名字已转小写、补上 `x-amz-date`（有会话令牌时还有
/// `x-amz-security-token`）、同名头保序去重（保留最后一次设置）。`authorization`
/// 不在其中，需要调用方自己追加到请求头。
///
/// 步骤（对应 AWS SigV4 规范）：
///
/// 1. 规范化头：按名字排序，排除不参与签名的头（`authorization`、`connection`、
///    `expect`、`user-agent`、`x-amzn-trace-id`、`transfer-encoding`、
///    `content-length`），头值去首尾空白并把连续空白折叠为单个空格。
/// 2. 拼 canonical request：method/path/query/canonical headers/signed headers/
///    payload 的 SHA-256。
/// 3. 拼 string-to-sign：算法名、`amz_date`、credential scope、canonical request 的
///    SHA-256。
/// 4. 以 `AWS4<secret>` 为初始 key，依次对 date/region/service/`aws4_request` 求
///    HMAC-SHA256，再对 string-to-sign 求最终签名。
///
/// 约束：`amz_date` 必须是 `YYYYMMDDTHHMMSSZ`（UTC），函数只取前 8 位作为日期戳；
/// 调用方应提供真实 `host` 头（含端口）。缺失时这里会补一个空 host 参与签名，服务端
/// 校验通常不会通过。
pub fn sign_sigv4(request: &SigV4Request<'_>) -> (String, Vec<(String, String)>) {
    let mut headers: Vec<(String, String)> = request
        .headers
        .iter()
        .map(|(name, value)| (name.to_lowercase(), value.clone()))
        .collect();
    headers.push(("x-amz-date".into(), request.amz_date.to_string()));
    if let Some(token) = request.session_token {
        headers.push(("x-amz-security-token".into(), token.to_string()));
    }
    // host 缺失时补空串占位：直接调用本函数的测试/嵌入方必须自己提供真实 host。
    if host_of_headers(&headers).is_none() {
        headers.push(("host".into(), String::new()));
    }

    // 签名头：按名字排序；排除不参与签名的头。
    let excluded = [
        "authorization",
        "connection",
        "expect",
        "user-agent",
        "x-amzn-trace-id",
        "transfer-encoding",
        "content-length",
    ];
    let mut unique = indexmap::IndexMap::new();
    for (name, value) in headers {
        unique.shift_remove(&name);
        unique.insert(name, value);
    }
    let headers: Vec<_> = unique.into_iter().collect();
    let mut signed: Vec<(String, String)> = headers
        .iter()
        .filter(|(name, _)| !excluded.contains(&name.as_str()))
        .cloned()
        .collect();
    signed.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, value) in signed.iter_mut() {
        *value = normalize_sigv4_header_value(value);
    }

    let canonical_headers: String = signed
        .iter()
        .map(|(name, value)| format!("{name}:{value}\n"))
        .collect();
    let signed_headers: String = signed
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let payload_hash = hex_sha256(request.body);
    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        request.method,
        request.path,
        request.query,
        canonical_headers,
        signed_headers,
        payload_hash
    );
    let canonical_request_hash = hex_sha256(canonical_request.as_bytes());

    let date_stamp = &request.amz_date[..8.min(request.amz_date.len())];
    let credential_scope = format!(
        "{date_stamp}/{}/{}/aws4_request",
        request.region, request.service
    );
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{}\n{}",
        request.amz_date, credential_scope, canonical_request_hash
    );

    // AWS4 派生密钥：secret -> date -> region -> service -> aws4_request，逐层 HMAC。
    let mut key = format!("AWS4{}", request.secret_access_key).into_bytes();
    key = hmac_sha256(&key, date_stamp.as_bytes());
    key = hmac_sha256(&key, request.region.as_bytes());
    key = hmac_sha256(&key, request.service.as_bytes());
    key = hmac_sha256(&key, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&key, string_to_sign.as_bytes()));

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
        request.access_key_id, credential_scope, signed_headers, signature
    );

    // 发送头与签名头分开：host 可能由 HTTP 客户端改写，authorization 由调用方追加。
    let send_headers: Vec<(String, String)> = headers
        .into_iter()
        .filter(|(name, _)| {
            name != "host"
                || !request
                    .headers
                    .iter()
                    .any(|(n, _)| n.eq_ignore_ascii_case("host"))
        })
        .collect();
    (authorization, send_headers)
}

fn host_of_headers(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.clone())
}

/// SigV4 规范化头值：去首尾空白、连续空白折叠为单个空格。
fn normalize_sigv4_header_value(value: &str) -> String {
    let mut result = String::new();
    let mut in_space = false;
    for ch in value.trim().chars() {
        if ch == ' ' || ch == '\t' {
            if !in_space {
                result.push(' ');
                in_space = true;
            }
        } else {
            result.push(ch);
            in_space = false;
        }
    }
    result
}

/// `YYYYMMDDTHHMMSSZ`（UTC）。
///
/// 用系统时钟生成 SigV4 的 `x-amz-date`。每次重试都会重新生成（见
/// `build_http_request`），避免沿用已经过期的时间戳。
pub fn amz_date_now() -> String {
    use chrono::Utc;
    Utc::now().format("%Y%m%dT%H%M%SZ").to_string()
}

/// SigV4 的 URI 编码集合：保留 unreserved（`A-Za-z0-9-._~`）。
pub(super) const AWS_URI_ENCODE_SET: &percent_encoding::AsciiSet =
    &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
