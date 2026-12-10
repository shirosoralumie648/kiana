//! Reads credential values solely for masking diagnostics output.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

use kiana_config::resolve_config_value::get_config_value_env_var_names;
use kiana_core::redact::{has_credential_format, is_literal_secret};
use serde_json::Value;

use super::logs::open_regular;

const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SECRETS: usize = 512;

#[derive(Default)]
pub(super) struct Credentials {
    pub(super) values: BTreeSet<String>,
    pub(super) unavailable: usize,
}

impl Credentials {
    pub(super) fn collect<'a>(
        agent_dir: &Path,
        cwd: &Path,
        settings_paths: impl Iterator<Item = &'a Path>,
    ) -> Self {
        let mut credentials = Self::default();
        let paths = [
            agent_dir.join("auth.json"),
            agent_dir.join("mcp-auth.json"),
            agent_dir.join("models.json"),
            agent_dir.join("mcp.json"),
            cwd.join(".kiana/mcp.json"),
            cwd.join(".mcp.json"),
        ];
        for path in paths
            .into_iter()
            .chain(settings_paths.map(Path::to_path_buf))
        {
            credentials.collect_file(&path);
        }
        if credentials
            .collect_model_overlays(&agent_dir.join("models.d"))
            .is_err()
        {
            credentials.unavailable += 1;
        }
        if credentials.values.len() > MAX_SECRETS {
            credentials.values.clear();
            credentials.unavailable += 1;
        }
        credentials
    }

    fn collect_file(&mut self, path: &Path) {
        match read(path) {
            Ok(Some(value)) => collect_values(&value, &mut self.values),
            Ok(None) => {}
            Err(_) => self.unavailable += 1,
        }
    }

    fn collect_model_overlays(&mut self, directory: &Path) -> io::Result<()> {
        match fs::symlink_metadata(directory) {
            Ok(metadata) if metadata.is_dir() => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid models.d directory",
                ));
            }
        }
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "json") && !entry.file_type()?.is_dir() {
                self.collect_file(&path);
            }
        }
        Ok(())
    }
}

fn read(path: &Path) -> io::Result<Option<Value>> {
    let file = match open_regular(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "credential source exceeds limit",
        ));
    }
    let text = String::from_utf8_lossy(&bytes);
    if text.trim().is_empty() {
        return Ok(None);
    }
    let text = kiana_core::text::strip_bom(&text);
    kiana_json::parse(&text)
        .or_else(|_| kiana_json::parse(&kiana_core::json::strip_json_comments(&text)))
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "credential source is invalid"))
}

fn collect_values(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(object) => {
            if object.get("kind").and_then(Value::as_str) == Some("env")
                && let Some(var) = object.get("var").and_then(Value::as_str)
            {
                collect_env(var, found);
            }
            for (name, value) in object {
                let key = name.to_ascii_lowercase().replace(['_', '-'], "");
                match key.as_str() {
                    "env" | "headers" => {
                        if let Some(fields) = value.as_object() {
                            for (key, value) in fields {
                                if is_sensitive_key(key)
                                    || value.as_str().is_some_and(has_credential_format)
                                {
                                    collect_secret(value, found);
                                }
                            }
                        }
                    }
                    "key" | "apikey" | "access" | "accesstoken" | "refresh" | "refreshtoken"
                    | "token" | "bearer" | "bearertoken" | "secret" | "clientsecret"
                    | "password" | "passwd" | "authorization" | "proxyauthorization" | "cookie"
                    | "privatekey" | "sessiontoken" | "idtoken" => collect_secret(value, found),
                    _ => collect_values(value, found),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_values(item, found)),
        _ => {}
    }
}

fn is_sensitive_key(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "pass",
        "auth",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|part| name.contains(part))
}

fn collect_secret(value: &Value, found: &mut BTreeSet<String>) {
    if let Some(text) = value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        if is_literal_secret(text) {
            found.insert(text.to_owned());
        }
        collect_env(text.strip_prefix('$').unwrap_or(text), found);
        for name in get_config_value_env_var_names(text) {
            collect_env(&name, found);
        }
        if let Some((scheme, token)) = text.split_once(' ')
            && ["Bearer", "Basic"]
                .iter()
                .any(|candidate| scheme.eq_ignore_ascii_case(candidate))
            && is_literal_secret(token.trim())
        {
            found.insert(token.trim().to_owned());
        }
    } else if value.is_object() || value.is_array() {
        collect_values(value, found);
    }
}

fn collect_env(name: &str, found: &mut BTreeSet<String>) {
    if name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && let Some(value) = std::env::var_os(name)
    {
        let value = value.to_string_lossy();
        if is_literal_secret(&value) {
            found.insert(value.into_owned());
        }
    }
}
