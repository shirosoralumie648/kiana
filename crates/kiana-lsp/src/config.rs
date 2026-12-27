//! Configuration for stdio language servers.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// Default time allowed for the language-server initialization handshake.
pub const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
/// Default time allowed for a language-server request.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Default deadline for graceful language-server shutdown.
pub const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
/// Default number of restart attempts allowed for a failed server.
pub const DEFAULT_MAX_RESTARTS: u8 = 3;

/// Executable, workspace matching, and lifecycle settings for one language server.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspServerConfig {
    /// Executable name or path. Named built-in overrides can inherit the discovered executable.
    #[serde(default)]
    pub command: String,
    /// 设为 true 时跳过这个服务器，不启动也不参与文件匹配。
    #[serde(default)]
    pub disabled: bool,
    /// 启动语言服务器时附加的命令行参数。
    #[serde(default)]
    pub args: Vec<String>,
    /// 启动语言服务器时附加的环境变量，覆盖进程环境。宿主会移除注入类变量与私钥模式变量，拒绝可能注入代码的键，非法键值记 warn 后跳过。
    #[serde(default)]
    pub env: IndexMap<String, String>,
    /// File extensions or exact basenames, such as `Dockerfile` and `Cargo.toml`.
    #[serde(default, alias = "file_extensions")]
    pub file_extensions: Vec<String>,
    /// Language ID overrides keyed by extension or exact basename.
    #[serde(default)]
    pub extension_to_language: IndexMap<String, String>,
    /// 判定工作区根目录的标记文件名（如 Cargo.toml）。
    #[serde(default, alias = "root_markers")]
    pub root_markers: Vec<String>,
    /// initialize 请求里传给服务器的 initializationOptions。
    #[serde(default, alias = "initialization_options")]
    pub initialization_options: Option<Value>,
    /// 通过 `workspace/didChangeConfiguration` 下发的配置值（载荷为 `{"settings": ...}`），并作为 `workspace/configuration` 请求的返回值。
    #[serde(default)]
    pub settings: Option<Value>,
    /// 服务器崩溃后最多重启几次。
    #[serde(default = "max_restarts", alias = "max_restarts")]
    pub max_restarts: u8,
    /// 初始化握手允许等待的最长时间，超时即启动失败。
    #[serde(
        default = "startup_timeout",
        alias = "startup_timeout",
        deserialize_with = "milliseconds"
    )]
    pub startup_timeout: Duration,
    /// 单个请求允许等待的最长时间，超时即报错。
    #[serde(
        default = "request_timeout",
        alias = "request_timeout",
        deserialize_with = "milliseconds"
    )]
    pub request_timeout: Duration,
    /// 优雅关闭时等待服务器退出的最长时间。
    #[serde(
        default = "shutdown_timeout",
        alias = "shutdown_timeout",
        deserialize_with = "milliseconds"
    )]
    pub shutdown_timeout: Duration,
}

impl LspServerConfig {
    /// Creates a configuration for the given command with the default timeouts and limits.
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            disabled: false,
            args: Vec::new(),
            env: IndexMap::new(),
            file_extensions: Vec::new(),
            extension_to_language: IndexMap::new(),
            root_markers: Vec::new(),
            initialization_options: None,
            settings: None,
            max_restarts: DEFAULT_MAX_RESTARTS,
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
        }
    }

    /// Fills missing file selectors for a named built-in and reports whether the name is built in.
    pub fn inherit_file_selectors(&mut self, name: &str) -> bool {
        let Some(extensions) = crate::discovery::extensions_for_name(name) else {
            return false;
        };
        if self.file_extensions.is_empty() && self.extension_to_language.is_empty() {
            self.file_extensions = extensions.iter().map(ToString::to_string).collect();
        }
        true
    }

    /// Checks whether the server's configured file selectors accept this path.
    pub fn supports_path(&self, path: &Path) -> bool {
        if self.disabled {
            return false;
        }
        self.file_extensions
            .iter()
            .chain(self.extension_to_language.keys())
            .any(|candidate| matches_file_type(candidate, path))
    }

    /// Looks for the closest project marker above a file, stopping at the workspace root.
    /// Relative file paths are interpreted within the workspace.
    pub async fn resolve_project_root(&self, path: &Path, workspace_root: &Path) -> PathBuf {
        if self.root_markers.is_empty() {
            return workspace_root.to_owned();
        }
        let path = workspace_root.join(path);
        let Some(parent) = path.parent() else {
            return workspace_root.to_owned();
        };
        let (Ok(boundary), Ok(parent)) = tokio::join!(
            tokio::fs::canonicalize(workspace_root),
            tokio::fs::canonicalize(parent)
        ) else {
            return workspace_root.to_owned();
        };
        for directory in parent.ancestors() {
            let Ok(relative) = directory.strip_prefix(&boundary) else {
                break;
            };
            for marker in &self.root_markers {
                let marker = Path::new(marker);
                if !marker.as_os_str().is_empty()
                    && marker
                        .components()
                        .all(|component| matches!(component, Component::Normal(_)))
                    && tokio::fs::symlink_metadata(directory.join(marker))
                        .await
                        .is_ok()
                {
                    return workspace_root.join(relative);
                }
            }
        }
        workspace_root.to_owned()
    }

    /// Resolves the LSP language identifier for a document path.
    pub fn language_id(&self, path: &Path) -> String {
        let name = path.file_name().and_then(|name| name.to_str());
        let extension = path.extension().and_then(|extension| extension.to_str());
        if let Some((_, language)) = name
            .and_then(|name| {
                self.extension_to_language
                    .iter()
                    .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            })
            .or_else(|| {
                let extension = extension?;
                self.extension_to_language
                    .iter()
                    .find(|(candidate, _)| matches_extension(candidate, extension))
            })
        {
            return language.clone();
        }
        if let Some(language) = name.and_then(language_for_filename) {
            return language.to_owned();
        }
        let Some(extension) = extension else {
            return "plaintext".to_owned();
        };
        let extension = extension.to_ascii_lowercase();
        match extension.as_str() {
            "rs" => "rust",
            "py" | "pyi" | "pyw" => "python",
            "js" | "mjs" | "cjs" => "javascript",
            "jsx" => "javascriptreact",
            "ts" | "mts" | "cts" => "typescript",
            "tsx" => "typescriptreact",
            "cc" | "cpp" | "cxx" | "c++" | "h" | "hh" | "hpp" | "hxx" | "h++" | "cppm" | "ixx"
            | "inl" | "ipp" | "tpp" => "cpp",
            "m" => "objective-c",
            "mm" => "objective-cpp",
            "cu" | "cuh" => "cuda-cpp",
            "cs" | "csx" => "csharp",
            "fs" | "fsi" | "fsx" => "fsharp",
            "kt" | "kts" => "kotlin",
            "rb" | "rake" | "gemspec" => "ruby",
            "phtml" => "php",
            "sh" | "bash" | "zsh" | "ksh" => "shellscript",
            "md" | "markdown" => "markdown",
            "yaml" | "yml" => "yaml",
            "tf" | "tfvars" => "terraform",
            "ex" | "exs" => "elixir",
            "hs" | "lhs" => "haskell",
            "ml" | "mli" => "ocaml",
            "htm" | "html" => "html",
            "ps1" | "psm1" | "psd1" => "powershell",
            "txt" => "plaintext",
            "toml" => "toml",
            "sql" => "sql",
            _ => &extension,
        }
        .to_owned()
    }
}

/// Configured and discovered language servers available to a workspace.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(transparent)]
pub struct LspConfig {
    /// 按服务器名索引的配置表；名字就是顶层 JSON 的键。
    pub servers: IndexMap<String, LspServerConfig>,
}

/// Controls whether language-server discovery may select project-local installations.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryPolicy {
    /// Also search approved workspace installations where Unix permissions can be checked.
    TrustedWorkspace,
    /// Search the system PATH for a workspace whose local executables are not trusted.
    #[default]
    SystemOnly,
}

impl LspConfig {
    /// Finds built-in servers on the system PATH.
    pub async fn discover(workspace_root: &Path) -> Self {
        Self::discover_with_policy(workspace_root, DiscoveryPolicy::default()).await
    }

    /// Discovers installed servers from workspace files and the supplied discovery policy.
    pub async fn discover_with_policy(workspace_root: &Path, policy: DiscoveryPolicy) -> Self {
        crate::discovery::discover(workspace_root, policy).await
    }

    /// Reads a caller-selected config file. Server names are the top-level JSON keys.
    pub async fn load(path: &Path) -> Result<Self, LspConfigError> {
        let bytes = tokio::fs::read(path)
            .await
            .map_err(|source| LspConfigError::Read {
                path: path.to_owned(),
                source,
            })?;
        Self::from_json(&bytes)
    }

    /// Timeout fields in the JSON config are positive integers in milliseconds.
    pub fn from_json(bytes: &[u8]) -> Result<Self, LspConfigError> {
        let mut config: Self = serde_json::from_slice(bytes)?;
        for (name, server) in &mut config.servers {
            let builtin = server.inherit_file_selectors(name);
            if server.disabled {
                continue;
            }
            if !builtin && server.command.trim().is_empty() {
                return Err(LspConfigError::EmptyCommand { name: name.clone() });
            }
            if server.file_extensions.is_empty() && server.extension_to_language.is_empty() {
                return Err(LspConfigError::MissingFileExtensions { name: name.clone() });
            }
        }
        Ok(config)
    }

    /// The first enabled explicit command matching the extension or basename wins.
    pub fn server_for_file(&self, path: &Path) -> Option<(&str, &LspServerConfig)> {
        self.servers_for_file(path).next()
    }

    /// Lists matching enabled explicit commands in configuration order.
    pub fn servers_for_file<'config, 'path>(
        &'config self,
        path: &'path Path,
    ) -> impl Iterator<Item = (&'config str, &'config LspServerConfig)> + use<'config, 'path> {
        self.servers
            .iter()
            .filter(move |(_, server)| {
                !server.command.trim().is_empty() && server.supports_path(path)
            })
            .map(|(name, server)| (name.as_str(), server))
    }
}

/// A language-server configuration could not be loaded or decoded.
#[derive(Debug, thiserror::Error)]
pub enum LspConfigError {
    /// 配置文件读取失败。
    #[error("cannot read LSP config {}: {source}", .path.display())]
    Read {
        /// 读取失败的 LSP 配置文件路径。
        path: PathBuf,
        /// 读取配置文件时的 I/O 错误，说明是权限还是文件不存在。
        source: std::io::Error,
    },
    /// 配置文件不是合法的 JSON 或字段形状不对。
    #[error("invalid LSP config JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// 服务器没有可用的 command。
    #[error("LSP server {name} has an empty command")]
    EmptyCommand {
        /// 命令为空的那个 LSP 服务器名，便于到配置里定位。
        name: String,
    },
    /// 服务器没有声明 fileExtensions 或 extensionToLanguage，无法匹配文件。
    #[error(
        "LSP server {name} needs fileExtensions (for example, [\"rs\"]) or extensionToLanguage"
    )]
    MissingFileExtensions {
        /// 缺少 fileExtensions 或 extensionToLanguage 的 LSP 服务器名。
        name: String,
    },
}

pub(crate) fn matches_file_type(candidate: &str, path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| candidate.eq_ignore_ascii_case(name))
        || path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| matches_extension(candidate, extension))
}

fn matches_extension(candidate: &str, extension: &str) -> bool {
    candidate
        .strip_prefix('.')
        .unwrap_or(candidate)
        .eq_ignore_ascii_case(extension)
}

fn language_for_filename(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "dockerfile" | "containerfile" => "dockerfile",
        "makefile" | "gnumakefile" => "makefile",
        "cargo.toml" => "toml",
        "cmakelists.txt" => "cmake",
        "gemfile" | "rakefile" => "ruby",
        ".bashrc" | ".bash_profile" | ".profile" | ".zshrc" | ".zprofile" => "shellscript",
        _ => return None,
    })
}

fn milliseconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let value = u64::deserialize(deserializer)?;
    if value == 0 {
        return Err(serde::de::Error::custom("timeout must be positive"));
    }
    Ok(Duration::from_millis(value))
}

fn startup_timeout() -> Duration {
    DEFAULT_STARTUP_TIMEOUT
}

fn request_timeout() -> Duration {
    DEFAULT_REQUEST_TIMEOUT
}

fn shutdown_timeout() -> Duration {
    DEFAULT_SHUTDOWN_TIMEOUT
}

fn max_restarts() -> u8 {
    DEFAULT_MAX_RESTARTS
}

#[cfg(test)]
mod tests;
