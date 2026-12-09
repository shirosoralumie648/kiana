//! Reads credential values solely for masking diagnostics output.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::path::Path;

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
        settings_paths: impl Iterator<Item = &'a Path>,
    ) -> Self {
        let mut credentials = Self::default();
        let paths = [
            agent_dir.join("auth.json"),
            agent_dir.join("mcp-auth.json"),
            agent_dir.join("models.json"),
        ];
        for path in paths
            .into_iter()
            .chain(settings_paths.map(Path::to_path_buf))
        {
            match read(&path) {
                Ok(Some(value)) => collect_values(&value, &mut credentials.values),
                Ok(None) => {}
                Err(_) => credentials.unavailable += 1,
            }
        }
        if credentials.values.len() > MAX_SECRETS {
            credentials.values.clear();
            credentials.unavailable += 1;
        }
        credentials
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
    let text = if path.file_name().is_some_and(|name| name == "models.json") {
        kiana_core::json::strip_json_comments(&text)
    } else {
        text
    };
    kiana_json::parse(&text)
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
                            for value in fields.values() {
                                collect_secret(value, found);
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

fn collect_secret(value: &Value, found: &mut BTreeSet<String>) {
    if let Some(text) = value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        found.insert(text.to_owned());
        collect_env(text.strip_prefix('$').unwrap_or(text), found);
        if let Some((scheme, token)) = text.split_once(' ')
            && ["Bearer", "Basic"]
                .iter()
                .any(|candidate| scheme.eq_ignore_ascii_case(candidate))
            && !token.trim().is_empty()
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
        && !value.is_empty()
    {
        found.insert(value.to_string_lossy().into_owned());
    }
}
