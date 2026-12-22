//! Startup and on-demand version checks, package comparisons, and the native HTTP identity.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::management_http::{FetchError, FetchRetryOptions, fetch_with_retry_with_proxy};
use crate::updates::{self, VersionCheckPolicy};

/// `DEFAULT_VERSION_CHECK_TIMEOUT_MS`。
///
/// 10 秒是**总预算**（一次调用内的所有重试共享），同时约束请求与响应体读取；
/// [`VersionCheckOptions::timeout_ms`] 为 `None` 时使用它。
const DEFAULT_VERSION_CHECK_TIMEOUT_MS: u64 = 10_000;

/// 测试用的 URL 覆盖（`setLatestVersionUrlForTests`；TS 用 `vi.stubGlobal("fetch")`）。
///
/// 进程级状态：`Some` 时优先于 `KIANA_API_BASE_URL` 派生的 URL。测试必须串行修改
/// （`tests/version_check.rs` 用全局锁），否则会互相看到对方的覆盖值。中毒的锁用
/// `into_inner` 取回，避免一个测试 panic 后其余测试全部失败。
static LATEST_VERSION_URL_OVERRIDE: Mutex<Option<String>> = Mutex::new(None);

/// 仅供测试：覆盖版本检查端点（`None` 恢复由 `KIANA_API_BASE_URL` 派生）。
///
/// TS 的测试替换全局 `fetch`；Rust 侧没有全局 fetch，改为覆盖 URL 以指向 wiremock。
#[doc(hidden)]
pub fn set_latest_version_url_for_tests(url: Option<String>) {
    let mut guard = LATEST_VERSION_URL_OVERRIDE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = url;
}

/// 版本检查端点：测试覆盖优先，否则是 `KIANA_API_BASE_URL/api/latest-version`。
///
/// 每次调用都重新读取覆盖与环境变量，不做缓存，因此测试可以在同一进程内切换端点。
/// 返回 `None` 表示两者都未配置：调用方把它当作“没有可用信息”，而不是错误。
fn latest_version_url() -> Option<String> {
    LATEST_VERSION_URL_OVERRIDE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .filter(|url| !url.trim().is_empty())
        .or_else(|| {
            let base = crate::config::get_api_base_url().filter(|base| !base.is_empty())?;
            Some(format!("{base}/api/latest-version"))
        })
}

/// 是否配置了版本检查端点（测试覆盖或 `KIANA_API_BASE_URL`）。
pub fn is_version_check_configured() -> bool {
    latest_version_url().is_some()
}

/// `getLatestKianaRelease` 的返回值（TS: `version-check.ts#LatestKianaRelease`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatestKianaRelease {
    /// 最新版本（trim 后）。
    pub version: String,
    /// 新包名（可选；非空字符串才出现）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_name: Option<String>,
    /// 升级说明（可选；非空字符串才出现）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `getLatestKianaRelease` 的选项（TS: `{ timeoutMs?, retry? }`）。
///
/// 两者都是可选字段：`timeout_ms = None` 用 10 秒总预算，`Some(0)` 表示**不设本函数的
/// 总预算**；请求仍走共享 client，它自带的 10s 连接超时与 `read_timeout`（默认 300s）
/// 不受 `Some(0)` 影响。`retry = Some(true)` 才开启 2 次额外尝试（自动检查用默认值，
/// 即不重试）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionCheckOptions {
    /// 总预算（毫秒）；缺省 10_000。
    /// `Some(0)` 表示不设预算（与 `fetch_with_retry` 的 `timeout_ms = 0` 语义一致）。
    pub timeout_ms: Option<u64>,
    /// `true` 时 `maxRetries = 2`，否则 `0`。
    pub retry: Option<bool>,
}

/// `formatVersionCheckError(error)`：把 `error.cause` 里的 errno 细节拼到根消息后面。
///
/// - cause 链上有 `code` 字符串 → `{root} ({code1}, {code2})`（去重、保持顺序）；
/// - 否则第一个有非空 message 的 cause → `{root} (cause: {message})`；
/// - 否则 `{root}`。
///
/// 非 `Transport` 变体（`Timeout`/`Aborted`）没有 cause，直接返回其 `Display`
/// （测试断言 `The operation was aborted due to timeout` 等文案）。
///
/// `reqwest` 错误链的 `code` 由 [`FetchError::from_reqwest`](crate::management_http::FetchError)
/// 从最深的 `std::io::Error` 反推（`ECONNREFUSED`/`ENOTFOUND`/`ETIMEDOUT` 等），因此连接被拒
/// 会格式化出 `fetch failed (ECONNREFUSED)`（稳定错误文案，改动需同步测试）。
pub fn format_version_check_error(error: &FetchError) -> String {
    let root_message = error.to_string();
    let causes: &[crate::management_http::FetchErrorCause] = match error {
        FetchError::Transport {
            cause: Some(cause), ..
        } => cause,
        _ => &[],
    };

    let mut codes: Vec<&str> = Vec::new();
    for cause in causes {
        if let Some(code) = &cause.code
            && !codes.contains(&code.as_str())
        {
            codes.push(code);
        }
    }
    if !codes.is_empty() {
        if let Some(proxy_detail) = causes.iter().find_map(|cause| {
            cause
                .message
                .find(" via proxy ")
                .map(|index| &cause.message[index..])
        }) {
            return format!("{root_message} ({}){proxy_detail}", codes.join(", "));
        }
        return format!("{root_message} ({})", codes.join(", "));
    }

    if let Some(message) = causes
        .iter()
        .map(|cause| cause.message.as_str())
        .find(|message| !message.is_empty())
    {
        return format!("{root_message} (cause: {message})");
    }

    root_message
}

/// node-semver 的 `MAX_LENGTH`（`SemVer` 构造函数在正则匹配前检查 `version.length`）。
const MAX_PACKAGE_VERSION_LENGTH: usize = 256;

/// node-semver 的 `Number.MAX_SAFE_INTEGER`（数字段与 prerelease 数值化的阈值）。
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// `comparePackageVersions(left, right)`：两边都是合法 semver 时返回 -1/0/1，否则 `None`。
///
/// 用 `semver` crate 复刻 node-semver 的 `valid()`：先 `trim()`，长度不超过
/// `MAX_PACKAGE_VERSION_LENGTH`（`valid()` 对超长输入返回 `null`），再接受**单个小写前导
/// `v`**（`valid("v1.2.3") === "1.2.3"`，`"=1.2.3"` 与 `"V1.2.3"` 无效）。
///
/// 比较规则同样复刻 node-semver 的 `compare`：数字段精确比较；prerelease 的数字标识符按
/// JS `Number`（f64）比较，因此大于 2^53 的标识符会丢精度（`9007199254740993` 与
/// `9007199254740992` 相等），与 `semver` crate 的精确比较不同；build metadata 忽略。
///
/// 这里保留包版本检查的 Node 兼容规则。CHANGELOG 条目比较使用 SemVer 预发布优先级。
pub fn compare_package_versions(left_version: &str, right_version: &str) -> Option<i32> {
    let left = parse_valid_package_version(left_version)?;
    let right = parse_valid_package_version(right_version)?;
    Some(node_semver_compare(&left, &right))
}

fn parse_valid_package_version(version: &str) -> Option<semver::Version> {
    let trimmed = kiana_json::js_trim(version);
    // `version.length > MAX_LENGTH`（JS 的 UTF-16 长度）在正则匹配前抛出 → `valid()` 为 null。
    if trimmed.encode_utf16().count() > MAX_PACKAGE_VERSION_LENGTH {
        return None;
    }
    let trimmed = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let parsed = semver::Version::parse(trimmed).ok()?;
    // node-semver 拒绝大于 `Number.MAX_SAFE_INTEGER` 的数字段（`+m[1] > MAX_SAFE_INTEGER`
    // 时抛错）；`semver` crate 用 u64，能表示到 u64::MAX，需要显式收窄。
    if parsed.major > MAX_SAFE_INTEGER
        || parsed.minor > MAX_SAFE_INTEGER
        || parsed.patch > MAX_SAFE_INTEGER
    {
        return None;
    }
    Some(parsed)
}

/// node-semver `SemVer#compare`：`compareMain || comparePre`（忽略 build）。
fn node_semver_compare(left: &semver::Version, right: &semver::Version) -> i32 {
    let main = left
        .major
        .cmp(&right.major)
        .then_with(|| left.minor.cmp(&right.minor))
        .then_with(|| left.patch.cmp(&right.patch));
    let ordering = match main {
        std::cmp::Ordering::Equal => compare_prerelease(left.pre.as_str(), right.pre.as_str()),
        main => main,
    };
    match ordering {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// node-semver `SemVer#comparePre`：无 prerelease 的版本更大；逐段比较，
/// 短的一方更小（`a === b` 时继续）。
fn compare_prerelease(left: &str, right: &str) -> std::cmp::Ordering {
    if left.is_empty() && right.is_empty() {
        return std::cmp::Ordering::Equal;
    }
    if left.is_empty() {
        return std::cmp::Ordering::Greater;
    }
    if right.is_empty() {
        return std::cmp::Ordering::Less;
    }
    let mut left_identifiers = left.split('.');
    let mut right_identifiers = right.split('.');
    loop {
        match (left_identifiers.next(), right_identifiers.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(left), Some(right)) => {
                if left == right {
                    continue;
                }
                return compare_identifiers(left, right);
            }
        }
    }
}

/// node-semver `compareIdentifiers`：数字标识符数值比较（`+a` → f64，丢失 2^53 以上精度），
/// 数字标识符小于字母数字标识符，其余按字符串（ASCII）比较。
fn compare_identifiers(left: &str, right: &str) -> std::cmp::Ordering {
    let left_numeric = is_numeric_identifier(left);
    let right_numeric = is_numeric_identifier(right);
    if left_numeric && right_numeric {
        // `+a === +b ? 0 : +a < +b ? -1 : 1`；f64 溢出与 JS 一样是 Infinity。
        let left_number = left.parse::<f64>().unwrap_or(f64::NAN);
        let right_number = right.parse::<f64>().unwrap_or(f64::NAN);
        if left_number == right_number {
            std::cmp::Ordering::Equal
        } else if left_number < right_number {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    } else if left_numeric {
        std::cmp::Ordering::Less
    } else if right_numeric {
        std::cmp::Ordering::Greater
    } else {
        left.cmp(right)
    }
}

/// `/^[0-9]+$/`。
fn is_numeric_identifier(identifier: &str) -> bool {
    !identifier.is_empty() && identifier.bytes().all(|byte| byte.is_ascii_digit())
}

/// `isNewerPackageVersion(candidate, current)`：可比较时用 semver，否则退回 trim 后字符串不等。
///
/// 退避分支的后果：任一侧不是合法 semver 时，只要两边 trim 后文本不同就返回 `true`
/// （例如 `current = "dev"`），这不是大小比较而是“文本有差异”；调用方需要严格判断时
/// 应先用 [`compare_package_versions`] 检查合法性。
pub fn is_newer_package_version(candidate_version: &str, current_version: &str) -> bool {
    match compare_package_versions(candidate_version, current_version) {
        Some(comparison) => comparison > 0,
        None => kiana_json::js_trim(candidate_version) != kiana_json::js_trim(current_version),
    }
}

/// `getLatestKianaRelease(currentVersion, options)`。
///
/// 返回 `Ok(None)` 表示“没有可用信息”（离线、`!response.ok`、JSON 缺字段）；
/// 传输失败（`fetch failed`）、响应体读取失败（`terminated`）与 JSON 解析失败
/// （`JSON.parse` 的 V8 `SyntaxError` 文案，经 [`kiana_json::js_parse::parse`]）返回 `Err`
/// （TS 抛错）。
///
/// **与规划稿公开面的差异**：规划稿把返回类型写成 `Option<LatestKianaRelease>`；为保留 TS 的
/// 抛错语义（`docs/wiki/reference/spec/ca-cli.md` 的自更新流程要求 `catch` 后调用
/// [`format_version_check_error`]），这里返回 `Result<Option<…>, FetchError>`。
///
/// `current_version` 只用于构造 `User-Agent`，不参与“是否有新版本”的判断；调用方
/// （如 `kiana-coding-agent` 的自更新）自行用 [`is_newer_package_version`] 比较。
pub async fn get_latest_kiana_release(
    current_version: &str,
    options: &VersionCheckOptions,
) -> Result<Option<LatestKianaRelease>, FetchError> {
    if crate::config::is_offline_mode_enabled() {
        tracing::info!(
            "{}",
            crate::config::format_offline_blocked_message("the version check")
        );
        return Ok(None);
    }

    let Some(url) = latest_version_url() else {
        return Ok(None);
    };
    let derived = crate::config::get_api_url("api/latest-version").as_deref() == Some(url.as_str());
    if derived
        && crate::cloud_capabilities::discover()
            .await
            .is_some_and(|manifest| !manifest.version_check)
    {
        return Ok(None);
    }
    fetch_latest_kiana_release(&url, current_version, options).await
}

async fn fetch_latest_kiana_release(
    url: &str,
    current_version: &str,
    options: &VersionCheckOptions,
) -> Result<Option<LatestKianaRelease>, FetchError> {
    let user_agent = get_kiana_user_agent(current_version);
    let (client, proxy) = crate::http_dispatcher::try_shared_http_client_with_proxy()?;
    let request = {
        let client = Arc::clone(&client);
        move || {
            client
                .get(url)
                .header("User-Agent", user_agent.clone())
                .header("accept", "application/json")
        }
    };
    let timeout_ms = options
        .timeout_ms
        .unwrap_or(DEFAULT_VERSION_CHECK_TIMEOUT_MS);
    let deadline = if timeout_ms > 0 {
        tokio::time::Instant::now().checked_add(Duration::from_millis(timeout_ms))
    } else {
        None
    };
    let response = fetch_with_retry_with_proxy(
        request,
        FetchRetryOptions {
            max_retries: Some(if options.retry.unwrap_or(false) { 2 } else { 0 }),
            timeout_ms: Some(timeout_ms),
            ..FetchRetryOptions::default()
        },
        Some(&proxy),
    )
    .await?;

    if !response.status().is_success() {
        return Ok(None);
    }

    let body = match deadline {
        Some(deadline) => match tokio::time::timeout_at(deadline, response.text()).await {
            Ok(Ok(body)) => body,
            Ok(Err(error)) if error.is_timeout() => return Err(FetchError::Timeout),
            Ok(Err(error)) => return Err(crate::management_http::terminated_error(&error)),
            Err(_) => return Err(FetchError::Timeout),
        },
        None => response.text().await.map_err(|error| {
            if error.is_timeout() {
                FetchError::Timeout
            } else {
                crate::management_http::terminated_error(&error)
            }
        })?,
    };

    let data: serde_json::Value = kiana_json::js_parse::parse(&body)
        .map_err(|error| FetchError::transport(error.message, None))?;
    if data.is_null() {
        return Err(FetchError::transport(
            "Version check endpoint returned invalid JSON (expected an object with a 'version' string)",
            None,
        ));
    }

    let Some(version) = data.get("version").and_then(|value| value.as_str()) else {
        return Ok(None);
    };
    let version = kiana_json::js_trim(version);
    if version.is_empty() {
        return Ok(None);
    }

    Ok(Some(LatestKianaRelease {
        version: version.to_string(),
        package_name: trimmed_nonempty_string(data.get("packageName")),
        note: trimmed_nonempty_string(data.get("note")),
    }))
}

fn trimmed_nonempty_string(value: Option<&serde_json::Value>) -> Option<String> {
    let text = value?.as_str()?;
    let trimmed = kiana_json::js_trim(text);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// `getLatestKianaVersion(currentVersion, options)`：只取版本字符串。
pub async fn get_latest_kiana_version(
    current_version: &str,
    options: &VersionCheckOptions,
) -> Result<Option<String>, FetchError> {
    Ok(get_latest_kiana_release(current_version, options)
        .await?
        .map(|release| release.version))
}

/// Check for a newer release at startup, using the version cache when fresh.
pub async fn check_for_new_kiana_version(current_version: &str) -> Option<LatestKianaRelease> {
    let agent_dir = crate::config::get_agent_dir();
    let offline = std::env::var_os("KIANA_OFFLINE");
    let skip = std::env::var("KIANA_SKIP_VERSION_CHECK").ok();
    let url = latest_version_url();
    let policy = VersionCheckPolicy {
        offline: crate::config::offline_override_enabled(),
        offline_env: offline.as_deref(),
        skip_env: skip.as_deref(),
        is_source_build: updates::is_source_build(),
        api_base_url: url.as_deref(),
        check_enabled: updates::settings_check_enabled(&agent_dir),
    };
    updates::check_version(&agent_dir, updates::now_ms(), &policy, || async {
        let Some(url) = url.as_deref() else {
            return Ok(None);
        };
        fetch_latest_kiana_release(url, current_version, &VersionCheckOptions::default()).await
    })
    .await
    .ok()
    .flatten()
    .filter(|release| is_newer_package_version(&release.version, current_version))
}

/// 原生 Rust 客户端 `User-Agent`：`kiana/<version> (<os>; rust; <arch>)`。
///
/// `version` 原样嵌入，不做校验也不补 `v` 前缀。
pub fn get_kiana_user_agent(version: &str) -> String {
    format!(
        "kiana/{version} ({}; rust; {})",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}
