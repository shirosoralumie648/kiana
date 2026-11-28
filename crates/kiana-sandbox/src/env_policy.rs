//! 子进程环境的默认继承策略。

/// 默认透传的环境变量名（Unix 大小写敏感；代理变量同时列大小写两种写法）。
pub const DEFAULT_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "SHELL",
    "LANG",
    "TMPDIR",
    "TMP",
    "TEMP",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
];

/// 名字是否命中默认敏感模式：`*_KEY` / `*_TOKEN` / `*_SECRET` / `*_PASSWORD` /
/// `*_CREDENTIAL*`。
///
/// 比较前统一转大写，因此 `openai_api_key` 也会被剥离。这些变量即便匹配了白名单
/// （理论上不会，白名单里没有敏感名）也不继承，显式配置的 `env` 是唯一覆盖方式。
pub fn is_sensitive_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.contains("_KEY")
        || upper.contains("_TOKEN")
        || upper.contains("_SECRET")
        || upper.contains("_PASSWORD")
        || upper.contains("_CREDENTIAL")
}

/// 名字是否属于默认白名单（`LC_*` 按前缀、其余精确匹配）。
pub fn is_default_allowed_env_name(name: &str) -> bool {
    DEFAULT_ENV_ALLOWLIST.contains(&name) || name.starts_with("LC_")
}

/// 子进程环境变量白名单策略。
///
/// 默认行为（字段全空）只继承 [`DEFAULT_ENV_ALLOWLIST`] 与 `LC_*`，并剥离所有敏感名。
/// `extra_allow` 用于显式放行额外变量（例如某个服务器需要的 `GITHUB_HOST`）。
/// 会话设置与服务器配置都可以显式覆盖继承环境（包括敏感变量）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StdioEnvPolicy {
    /// 额外放行的环境变量名（精确匹配）。
    pub extra_allow: Vec<String>,
}

impl StdioEnvPolicy {
    /// 判断一个继承变量是否允许。
    pub fn allows(&self, name: &str) -> bool {
        is_default_allowed_env_name(name) || self.extra_allow.iter().any(|extra| extra == name)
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
            && !explicit.iter().any(|(name, _)| *name == key)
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
