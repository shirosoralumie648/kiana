//! 组装 Bedrock 的区域、凭据和请求头，分开处理运行时配置与实际签名所需的值。

use super::options::BedrockOptions;
use crate::types::{ClientIdentity, Model, ProviderEnv, UserAgentMode};
use crate::utils::identity::get_client_version;
use crate::utils::provider_env::get_provider_env_value;

// ---------------------------------------------------------------------------
// 客户端配置
// ---------------------------------------------------------------------------

/// `BedrockCredentials`。
///
/// SigV4 所需的静态凭据。`session_token` 存在时，签名会额外带上
/// `x-amz-security-token` 头（临时凭据的形态）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BedrockCredentials {
    /// AWS access key id，进签名 `Credential=<id>/...`。
    pub access_key_id: String,
    /// 原始 secret，只用于派生签名密钥，不会出现在请求里。
    pub secret_access_key: String,
    /// 会话令牌；临时凭据必须随请求发送。
    pub session_token: Option<String>,
}

/// `bedrockUserAgent(identity)` 的可观察形态。
///
/// TS 返回 `[["kiana", version]]` 这样的数组；Rust 只保留三种最终结果，由
/// `build_http_request` 拼成 `user-agent` 头。
#[derive(Debug, Clone, Default, PartialEq)]
pub enum BedrockUserAgent {
    /// 详细模式：`[["kiana", version]]`（version 可能为空）。
    #[default]
    Detailed,
    /// `"short"`：`[["kiana"]]`。
    Short,
    /// `{ custom }`。
    Custom(String),
}

/// `BedrockRuntimeClient` 构造参数的等价物。
///
/// 由 [`resolve_client_config`] 纯解析得到，随后被 `build_http_request` 与凭据链消费。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BedrockClientConfig {
    /// 共享配置 profile 名；`None` 表示 default/环境凭据。
    pub profile: Option<String>,
    /// User-Agent 形态。
    pub custom_user_agent: BedrockUserAgent,
    /// 最终 region；`None` 表示留给 profile/隐式配置，`build_http_request` 仍解析不到
    /// 时会以 `"Region is missing"` 失败。
    pub region: Option<String>,
    /// 显式端点（只有端点策略要求时才设置）；`None` 表示按 region 拼标准端点。
    pub endpoint: Option<String>,
    /// 静态凭据；`None` 表示运行时走完整凭据链。
    pub credentials: Option<BedrockCredentials>,
    /// bearer token；`Some` 时不签名，直接发 `Authorization: Bearer <token>`。
    pub token: Option<String>,
    /// bearer 模式下固定为 `["httpBearerAuth"]`；保留该字段以对齐 SDK 配置形状。
    pub auth_scheme_preference: Option<Vec<String>>,
}

/// `bedrockUserAgent(identity)`。
///
/// 映射三种形态：`Custom` 原样使用，short 模式 → `"kiana"`，其余（含未设置）→
/// `"kiana/<version>"`。version 由 [`get_client_version`] 从 identity 取。
pub fn bedrock_user_agent(identity: Option<&ClientIdentity>) -> BedrockUserAgent {
    let mode = identity.and_then(|identity| identity.user_agent.as_ref());
    match mode {
        Some(UserAgentMode::Custom { custom }) => BedrockUserAgent::Custom(custom.clone()),
        Some(mode) if mode.is_short() => BedrockUserAgent::Short,
        _ => BedrockUserAgent::Detailed,
    }
}

/// `user agent` 的详细版本（`getClientVersion(identity)`）。
pub(super) fn bedrock_user_agent_version(identity: Option<&ClientIdentity>) -> String {
    get_client_version(identity)
}

/// `resolveClientConfig(model, options)`：构造 `BedrockRuntimeClient` 的配置。
///
/// 纯解析函数（不做 IO），把选项、scoped env、进程/沙箱 env 与 model 元数据合并成
/// [`BedrockClientConfig`]。优先级：
///
/// 1. profile：`options.profile` → scoped env 的 `AWS_PROFILE` → 进程/沙箱 env 的
///    `AWS_PROFILE`。前两步同时记作 `options_profile`，用于压制 env 里的静态 AK/SK
///    （显式 profile 优先于环境密钥）。
/// 2. region：ARN 内嵌 > 显式配置（option / `AWS_REGION` / `AWS_DEFAULT_REGION`）>
///    标准端点的 region（仅当端点被显式钉住）> `us-east-1`。若存在 ambient
///    `AWS_PROFILE`（这里只查进程/沙箱 env，不查 scoped env），则留 `None`，交给
///    profile 或 SDK 默认链决定。
/// 3. endpoint：仅当 [`should_use_explicit_bedrock_endpoint`] 为真时才用
///    `model.base_url`；否则按 region 拼标准端点，避免模型目录里的 `us-east-1`
///    覆盖调用方的 `AWS_REGION`。
/// 4. 鉴权：`AWS_BEDROCK_SKIP_AUTH=1` 时用 dummy 静态凭据（请求仍会用假密钥签名，
///    供本地/测试端点使用，不走真实凭据链）；否则 bearer token（`options.bearer_token`
///    → `base.api_key` → `AWS_BEARER_TOKEN_BEDROCK`）存在时用 Bearer 并把
///    `auth_scheme_preference` 固定为 `["httpBearerAuth"]`；再否则，没有显式 profile
///    时把 env 的 AK/SK/会话令牌当静态凭据，有显式 profile 时交给运行时凭据链。
pub fn resolve_client_config(model: &Model, options: &BedrockOptions) -> BedrockClientConfig {
    // profile：显式 option > scoped env（这两步构成 options_profile，用于压制 env 的
    // AK/SK）> 进程/沙箱 env。
    let options_profile = options
        .profile
        .clone()
        .or_else(|| {
            options
                .base
                .env
                .as_ref()
                .and_then(|env| env.get("AWS_PROFILE").cloned())
        })
        .filter(|profile| !profile.is_empty());
    let profile = options_profile
        .clone()
        .or_else(|| get_provider_env_value("AWS_PROFILE", options.base.env.as_ref()));
    let configured_region = get_configured_bedrock_region(options);
    let has_ambient_configured_profile =
        crate::utils::provider_env::allows_process_env(options.base.env.as_ref())
            && get_provider_env_value("AWS_PROFILE", None).is_some();
    let endpoint_region = get_standard_bedrock_endpoint_region(&model.base_url);
    let use_explicit_endpoint = should_use_explicit_bedrock_endpoint(
        &model.base_url,
        configured_region.as_deref(),
        has_ambient_configured_profile,
    );

    let skip_auth = get_provider_env_value("AWS_BEDROCK_SKIP_AUTH", options.base.env.as_ref())
        .as_deref()
        == Some("1");
    // bearer token 优先级：显式 -> 通用 apiKey -> 环境变量；空串视为未设置。
    let non_empty = |value: Option<String>| value.filter(|token| !token.is_empty());
    let bearer_token = non_empty(options.bearer_token.clone())
        .or_else(|| non_empty(options.base.api_key.clone()))
        .or_else(|| {
            non_empty(get_provider_env_value(
                "AWS_BEARER_TOKEN_BEDROCK",
                options.base.env.as_ref(),
            ))
        });
    let use_bearer_token = bearer_token.is_some() && !skip_auth;

    // Region 解析：ARN 内嵌 > 显式 option > env > endpoint（仅显式端点）> us-east-1。
    // 存在 ambient AWS_PROFILE 时保持 None，让共享配置里的 region 生效。
    let region = match arn_region(&model.id) {
        Some(region) => Some(region),
        None => match configured_region {
            Some(region) => Some(region),
            None => match (endpoint_region.clone(), use_explicit_endpoint) {
                (Some(region), true) => Some(region),
                _ => {
                    if !has_ambient_configured_profile {
                        Some("us-east-1".to_string())
                    } else {
                        None
                    }
                }
            },
        },
    };

    // skipAuth：用 dummy 密钥满足签名代码路径，但不触碰真实凭据链。
    // 否则只有“没有显式 profile”时才把 env 的 AK/SK 当静态凭据（profile 优先）。
    let credentials = if skip_auth {
        Some(BedrockCredentials {
            access_key_id: "dummy-access-key".into(),
            secret_access_key: "dummy-secret-key".into(),
            session_token: None,
        })
    } else {
        let env_credentials = get_configured_bedrock_credentials(options.base.env.as_ref());
        if env_credentials.is_some() && options_profile.is_none() {
            env_credentials
        } else {
            None
        }
    };

    BedrockClientConfig {
        profile,
        custom_user_agent: bedrock_user_agent(options.base.identity.as_ref()),
        region,
        endpoint: if use_explicit_endpoint {
            Some(model.base_url.clone())
        } else {
            None
        },
        credentials,
        token: if use_bearer_token { bearer_token } else { None },
        auth_scheme_preference: if use_bearer_token {
            Some(vec!["httpBearerAuth".into()])
        } else {
            None
        },
    }
}

/// `getConfiguredBedrockRegion(options)`。
///
/// 只读显式配置，不解析共享配置文件：`options.region`（非空）→ `AWS_REGION` →
/// `AWS_DEFAULT_REGION`。空串按“未设置”处理（scoped env 会覆盖进程环境）。
pub fn get_configured_bedrock_region(options: &BedrockOptions) -> Option<String> {
    options
        .region
        .clone()
        .filter(|region| !region.is_empty())
        .or_else(|| get_provider_env_value("AWS_REGION", options.base.env.as_ref()))
        .or_else(|| get_provider_env_value("AWS_DEFAULT_REGION", options.base.env.as_ref()))
}

/// `getConfiguredBedrockCredentials(env)`。
///
/// 从 env 直接取静态凭据：`AWS_ACCESS_KEY_ID` 与 `AWS_SECRET_ACCESS_KEY` 必须**同时**
/// 存在，缺任一返回 `None`；`AWS_SESSION_TOKEN` 可选。不读共享配置文件。
pub fn get_configured_bedrock_credentials(env: Option<&ProviderEnv>) -> Option<BedrockCredentials> {
    let access_key_id = get_provider_env_value("AWS_ACCESS_KEY_ID", env)?;
    let secret_access_key = get_provider_env_value("AWS_SECRET_ACCESS_KEY", env)?;
    Some(BedrockCredentials {
        access_key_id,
        secret_access_key,
        session_token: get_provider_env_value("AWS_SESSION_TOKEN", env),
    })
}

/// `arn:aws(-[a-z0-9-]+)?:bedrock:([a-z0-9-]+):` 的区域。
///
/// 手写解析而非正则：跳过 `arn:aws` 后可选的分区后缀（如 `-us-gov`），要求紧跟
/// `:bedrock:`，再取下一个 `:` 前的段；只有非空且全为小写字母/数字/`-` 才接受。
/// 这是跨分区 ARN（`aws`、`aws-us-gov`、`aws-cn`）能正确取 region 的原因。
fn arn_region(model_id: &str) -> Option<String> {
    let rest = model_id.strip_prefix("arn:aws")?;
    let rest = if let Some(rest) = rest.strip_prefix('-') {
        let end = rest.find(':')?;
        &rest[end..]
    } else {
        rest
    };
    let rest = rest.strip_prefix(":bedrock:")?;
    let end = rest.find(':')?;
    let region = &rest[..end];
    if !region.is_empty()
        && region
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        Some(region.to_string())
    } else {
        None
    }
}

/// `getStandardBedrockEndpointRegion(baseUrl)`。
///
/// 只识别标准 AWS 端点的主机名：
/// `bedrock-runtime[-fips].<region>.amazonaws.com[.cn]`（大小写不敏感），返回其中的
/// region。自定义端点、缺主机名或非法 URL 都返回 `None`——调用方据此判断是否需要
/// 显式使用这个端点。
pub fn get_standard_bedrock_endpoint_region(base_url: &str) -> Option<String> {
    if base_url.is_empty() {
        return None;
    }
    let url = url::Url::parse(base_url).ok()?;
    let hostname = url.host_str()?.to_lowercase();
    static PATTERN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^bedrock-runtime(?:-fips)?\.([a-z0-9-]+)\.amazonaws\.com(?:\.cn)?$")
            .expect("valid regex")
    });
    PATTERN
        .captures(&hostname)
        .and_then(|captures| captures.get(1))
        .map(|region| region.as_str().to_string())
}

/// `shouldUseExplicitBedrockEndpoint(baseUrl, configuredRegion, hasAmbientConfiguredProfile)`。
///
/// 自定义端点（非标准 AWS 域名）必须显式使用；标准端点只有在“没有显式 region 且没有
/// ambient profile”时才钉住。这样调用方设置 `AWS_REGION` 或 `AWS_PROFILE` 后，端点
/// 由 region 重新拼出，而不是被模型目录里的 `us-east-1` 端点覆盖。
pub fn should_use_explicit_bedrock_endpoint(
    base_url: &str,
    configured_region: Option<&str>,
    has_ambient_configured_profile: bool,
) -> bool {
    if get_standard_bedrock_endpoint_region(base_url).is_none() {
        return true;
    }
    configured_region.is_none() && !has_ambient_configured_profile
}
