//! 子进程环境的默认继承策略。

/// 默认透传的环境变量名（Unix 大小写敏感，Windows 大小写不敏感）。
pub const DEFAULT_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "SHELL",
    "LANG",
    "USER",
    "LOGNAME",
    "TERM",
    "COLORTERM",
    "NO_COLOR",
    "TZ",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "TMPDIR",
    "TMP",
    "TEMP",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "COMMONPROGRAMFILES",
    "COMMONPROGRAMFILES(X86)",
    "COMMONPROGRAMW6432",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "APPDATA",
    "USERNAME",
    "OS",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "CARGO_HTTP_CAINFO",
];

/// 名字是否命中默认敏感模式：`*_KEY` / `*_TOKEN` / `*_SECRET` / `*_PASSWORD` /
/// `*_CREDENTIAL*`。
///
/// 比较前统一转大写，因此 `openai_api_key` 也会被剥离。这些变量即便匹配了白名单
/// （理论上不会，白名单里没有敏感名）也不继承，显式配置的 `env` 是唯一覆盖方式。
pub fn is_sensitive_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "KEY" | "TOKEN" | "SECRET" | "PASSWORD" | "CREDENTIAL" | "CREDENTIALS"
    ) || upper.starts_with("KIANA_MCP_")
        || upper.contains("_KEY")
        || upper.contains("_TOKEN")
        || upper.contains("_SECRET")
        || upper.contains("_PASSWORD")
        || upper.contains("_CREDENTIAL")
}

/// 名字是否属于默认白名单（`LC_*` 按前缀、其余精确匹配）。
pub fn is_default_allowed_env_name(name: &str) -> bool {
    DEFAULT_ENV_ALLOWLIST
        .iter()
        .any(|allowed| env_names_match(allowed, name))
        || name
            .get(..3)
            .is_some_and(|prefix| env_names_match(prefix, "LC_"))
}

fn env_names_match(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

/// 子进程环境变量白名单策略。
///
/// 默认行为（字段全空）只继承 [`DEFAULT_ENV_ALLOWLIST`] 与 `LC_*`，并剥离所有敏感名。
/// `extra_allow` 用于显式放行额外变量（例如某个服务器需要的 `GITHUB_HOST`）。
/// 会话设置与服务器配置都可以显式覆盖继承环境（包括敏感变量）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StdioEnvPolicy {
    /// 额外放行的环境变量名，按平台规则比较。
    pub extra_allow: Vec<String>,
}

impl StdioEnvPolicy {
    /// 判断一个继承变量是否允许。
    pub fn allows(&self, name: &str) -> bool {
        is_default_allowed_env_name(name)
            || self
                .extra_allow
                .iter()
                .any(|extra| env_names_match(extra, name))
    }
}

/// 按白名单计算子进程环境：继承变量按 [`StdioEnvPolicy`] 过滤，然后写入显式 `env` 覆盖。
///
/// 顺序保证：先过滤父进程环境，再插入 explicit，因此 explicit 中的敏感变量会保留。
/// 父进程变量名必须是合法 UTF-8（Node 的 `{...process.env}` 同样看不到非法 UTF-8 名字）。
pub fn sanitized_env<'a>(
    parent: impl IntoIterator<Item = (String, String)>,
    explicit: impl IntoIterator<Item = (&'a String, &'a String)>,
    policy: &StdioEnvPolicy,
) -> Vec<(String, String)> {
    let explicit: Vec<_> = explicit.into_iter().collect();
    let inherited = parent.into_iter().filter(|(key, _)| {
        policy.allows(key)
            && !is_sensitive_env_name(key)
            && !explicit.iter().any(|(name, _)| env_names_match(name, key))
    });
    inherited
        .chain(
            explicit
                .iter()
                .map(|(key, value)| ((*key).clone(), (*value).clone())),
        )
        .collect()
}

/// 读取父进程环境。忽略非 UTF-8 名称，以 lossy UTF-8 解码值。
pub fn process_env() -> impl Iterator<Item = (String, String)> {
    std::env::vars_os().filter_map(|(key, value)| {
        let key = key.into_string().ok()?;
        Some((key, value.to_string_lossy().into_owned()))
    })
}
