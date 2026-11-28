//! Configuration for explicitly selected stdio language servers.

use std::path::{Path, PathBuf};
use std::time::Duration;

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};

pub const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
pub const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspServerConfig {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: IndexMap<String, String>,
    #[serde(default, alias = "file_extensions")]
    pub file_extensions: Vec<String>,
    #[serde(default)]
    pub extension_to_language: IndexMap<String, String>,
    #[serde(
        default = "startup_timeout",
        alias = "startup_timeout",
        deserialize_with = "milliseconds"
    )]
    pub startup_timeout: Duration,
    #[serde(
        default = "request_timeout",
        alias = "request_timeout",
        deserialize_with = "milliseconds"
    )]
    pub request_timeout: Duration,
    #[serde(
        default = "shutdown_timeout",
        alias = "shutdown_timeout",
        deserialize_with = "milliseconds"
    )]
    pub shutdown_timeout: Duration,
}

impl LspServerConfig {
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            args: Vec::new(),
            env: IndexMap::new(),
            file_extensions: Vec::new(),
            extension_to_language: IndexMap::new(),
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
        }
    }

    pub fn supports_path(&self, path: &Path) -> bool {
        let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
            return false;
        };
        self.file_extensions
            .iter()
            .chain(self.extension_to_language.keys())
            .any(|candidate| matches_extension(candidate, extension))
    }

    pub fn language_id(&self, path: &Path) -> String {
        let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
            return "plaintext".to_owned();
        };
        if let Some((_, language)) = self
            .extension_to_language
            .iter()
            .find(|(candidate, _)| matches_extension(candidate, extension))
        {
            return language.clone();
        }
        let extension = extension.to_ascii_lowercase();
        match extension.as_str() {
            "rs" => "rust",
            "py" | "pyi" => "python",
            "js" | "mjs" | "cjs" => "javascript",
            "jsx" => "javascriptreact",
            "ts" | "mts" | "cts" => "typescript",
            "tsx" => "typescriptreact",
            "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => "cpp",
            "cs" => "csharp",
            "rb" => "ruby",
            "sh" | "bash" => "shellscript",
            "md" => "markdown",
            "yml" => "yaml",
            _ => &extension,
        }
        .to_owned()
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(transparent)]
pub struct LspConfig {
    pub servers: IndexMap<String, LspServerConfig>,
}

impl LspConfig {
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
        let config: Self = serde_json::from_slice(bytes)?;
        for (name, server) in &config.servers {
            if server.command.trim().is_empty() {
                return Err(LspConfigError::EmptyCommand { name: name.clone() });
            }
        }
        Ok(config)
    }

    /// The first configured server matching the extension wins.
    pub fn server_for_file(&self, path: &Path) -> Option<(&str, &LspServerConfig)> {
        self.servers
            .iter()
            .find(|(_, server)| server.supports_path(path))
            .map(|(name, server)| (name.as_str(), server))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LspConfigError {
    #[error("cannot read LSP config {}: {source}", .path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid LSP config JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("LSP server {name} has an empty command")]
    EmptyCommand { name: String },
}

fn matches_extension(candidate: &str, extension: &str) -> bool {
    candidate
        .strip_prefix('.')
        .unwrap_or(candidate)
        .eq_ignore_ascii_case(extension)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn loads_config_and_matches_extensions_in_order() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(".lsp.json");
        tokio::fs::write(
            &path,
            br#"{
                "first": { "command": "first-server", "fileExtensions": [".RS"],
                    "args": ["--stdio"], "env": {"MODE": "test"},
                    "requestTimeout": 100, "extensionToLanguage": {".h": "cpp"} },
                "second": { "command": "second-server", "fileExtensions": ["rs", "ts"] }
            }"#,
        )
        .await
        .unwrap();
        let config = LspConfig::load(&path).await.unwrap();
        let (name, first) = config.server_for_file(Path::new("src/main.Rs")).unwrap();
        assert_eq!(name, "first");
        assert_eq!(first.command, "first-server");
        assert_eq!(first.args, ["--stdio"]);
        assert_eq!(first.env["MODE"], "test");
        assert_eq!(first.request_timeout, Duration::from_millis(100));
        assert_eq!(first.startup_timeout, Duration::from_secs(10));
        assert_eq!(first.shutdown_timeout, Duration::from_secs(5));
        let (name, second) = config.server_for_file(Path::new("src/main.ts")).unwrap();
        assert_eq!(name, "second");
        assert_eq!(second.request_timeout, Duration::from_secs(15));
        assert_eq!(first.language_id(Path::new("src/main.H")), "cpp");
        assert!(config.server_for_file(Path::new("src/main.h")).is_some());
        assert!(config.server_for_file(Path::new("README")).is_none());
    }
}
