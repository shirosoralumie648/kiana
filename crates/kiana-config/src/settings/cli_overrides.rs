//! Build a single configuration layer from CLI inputs in argv order.

use std::cmp::Ordering;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::map::Entry;
use serde_json::{Map, Value};
use thiserror::Error;

use super::layers::{ConfigLayer, ConfigLayerSource, merge_cli_overlay};

/// One segment of a dotted `--config` path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathSegment {
    Key(String),
    Index(usize),
}

/// A parsed `--config key=value` assignment.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigAssignment {
    pub path: Vec<PathSegment>,
    pub value: Value,
}

/// The flags contributing to the CLI configuration layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliConfigSource {
    Settings { raw: String },
    ConfigJson { raw: String },
    Config { raw: String },
}

/// A configuration input captured at its position in argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliConfigInput {
    pub source: CliConfigSource,
}

impl CliConfigInput {
    /// Whether this input consumes standard input.
    pub fn reads_stdin(&self) -> bool {
        matches!(&self.source, CliConfigSource::Settings { raw } if raw == "-")
    }
}

impl From<CliConfigSource> for CliConfigInput {
    fn from(source: CliConfigSource) -> Self {
        Self { source }
    }
}

#[derive(Debug, Error)]
pub enum CliConfigError {
    #[error("invalid --config: {0}")]
    InvalidAssignment(&'static str),
    #[error("invalid --config-json: invalid JSON")]
    InvalidConfigJson,
    #[error("--config-json must be a JSON object")]
    ConfigJsonNotObject,
    #[error("Invalid JSON provided to --settings")]
    InvalidSettingsJson,
    #[error("--settings must be a JSON object")]
    SettingsNotObject,
    #[error("Settings file not found: {0}")]
    SettingsFileNotFound(PathBuf),
    #[error("Cannot read settings file {path}: {source}")]
    SettingsFileRead { path: PathBuf, source: io::Error },
    #[error("Cannot read --settings from stdin: {0}")]
    SettingsStdinRead(#[source] io::Error),
}

/// Parse a path and a JSON literal, falling back to a string. `:=` forces a string.
pub fn parse_config_assignment(raw: &str) -> Result<ConfigAssignment, CliConfigError> {
    // Only split on the first '=' so values are free to contain it.
    let mut parts = raw.splitn(2, '=');
    let key = parts.next().unwrap_or_default().trim();
    let value = parts
        .next()
        .ok_or(CliConfigError::InvalidAssignment("missing '='"))?
        .trim();
    let path = parse_path(key.strip_suffix(':').unwrap_or(key).trim())?;
    let string_value = || Value::String(value.trim_matches(['"', '\'']).to_string());
    let value = if key.ends_with(':') {
        string_value()
    } else {
        kiana_json::parse(value).unwrap_or_else(|_| string_value())
    };
    Ok(ConfigAssignment { path, value })
}

fn parse_path(path: &str) -> Result<Vec<PathSegment>, CliConfigError> {
    let mut segments = Vec::new();
    for member in path.split('.') {
        let (key, mut suffix) = member.split_at(member.find('[').unwrap_or(member.len()));
        if key.trim().is_empty() || key.contains(']') {
            return Err(CliConfigError::InvalidAssignment(
                "invalid or empty path key",
            ));
        }
        segments.push(PathSegment::Key(key.to_string()));
        while !suffix.is_empty() {
            let (index, tail) = suffix
                .strip_prefix('[')
                .and_then(|rest| rest.split_once(']'))
                .ok_or(CliConfigError::InvalidAssignment("invalid array subscript"))?;
            if index.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(CliConfigError::InvalidAssignment("invalid array index"));
            }
            let index = index
                .parse()
                .map_err(|_| CliConfigError::InvalidAssignment("array index is too large"))?;
            segments.push(PathSegment::Index(index));
            suffix = tail;
        }
    }
    Ok(segments)
}

/// Apply an assignment to the current CLI layer. Failed assignments leave it unchanged.
pub fn apply_assignment(
    root: &mut Value,
    assignment: ConfigAssignment,
) -> Result<(), CliConfigError> {
    let ConfigAssignment { path, value } = assignment;
    if !matches!(path.first(), Some(PathSegment::Key(_))) {
        return Err(CliConfigError::InvalidAssignment(
            "path must start with an object key",
        ));
    }

    let mut current = root;
    let mut segments = path.into_iter();
    while let Some(segment) = segments.next() {
        match segment {
            PathSegment::Key(key) => {
                let object = current
                    .as_object_mut()
                    .ok_or(CliConfigError::InvalidAssignment(
                        "path traverses a non-object value",
                    ))?;
                match object.entry(key) {
                    Entry::Occupied(entry) => current = entry.into_mut(),
                    Entry::Vacant(entry) => {
                        entry.insert(build_subtree(segments, value)?);
                        return Ok(());
                    }
                }
            }
            PathSegment::Index(index) => {
                let items = current
                    .as_array_mut()
                    .ok_or(CliConfigError::InvalidAssignment(
                        "path traverses a non-array value",
                    ))?;
                match index.cmp(&items.len()) {
                    Ordering::Less => current = &mut items[index],
                    Ordering::Equal => {
                        items.push(build_subtree(segments, value)?);
                        return Ok(());
                    }
                    Ordering::Greater => return Err(array_hole()),
                }
            }
        }
    }
    *current = value;
    Ok(())
}

fn array_hole() -> CliConfigError {
    CliConfigError::InvalidAssignment("array index would create a hole")
}

fn build_subtree(
    segments: impl DoubleEndedIterator<Item = PathSegment>,
    mut value: Value,
) -> Result<Value, CliConfigError> {
    for segment in segments.rev() {
        value = match segment {
            PathSegment::Key(key) => Value::Object(Map::from_iter([(key, value)])),
            PathSegment::Index(0) => Value::Array(vec![value]),
            PathSegment::Index(_) => return Err(array_hole()),
        };
    }
    Ok(value)
}

/// Build one `CliFlag` layer. Each array subscript addresses only that layer.
pub fn build_cli_layer(
    inputs: &[CliConfigInput],
    cwd: &Path,
    mut stdin_reader: impl Read,
) -> Result<ConfigLayer, CliConfigError> {
    let mut value = Value::Object(Map::new());
    let mut stdin_settings = None;
    for input in inputs {
        let overlay = match &input.source {
            CliConfigSource::Settings { .. } if input.reads_stdin() => {
                // Read the stream once, and apply it at each occurrence in argv.
                let settings = match &mut stdin_settings {
                    Some(settings) => settings,
                    empty => {
                        let mut content = String::new();
                        stdin_reader.read_to_string(&mut content).map_err(|error| {
                            match error.kind() {
                                io::ErrorKind::InvalidData => CliConfigError::InvalidSettingsJson,
                                _ => CliConfigError::SettingsStdinRead(error),
                            }
                        })?;
                        empty.insert(parse_settings_object(&content)?)
                    }
                };
                merge_cli_overlay(&mut value, settings);
                continue;
            }
            CliConfigSource::Settings { raw } => load_settings(raw, cwd)?,
            CliConfigSource::ConfigJson { raw } => parse_object(
                raw,
                CliConfigError::InvalidConfigJson,
                CliConfigError::ConfigJsonNotObject,
            )?,
            CliConfigSource::Config { raw } => {
                apply_assignment(&mut value, parse_config_assignment(raw)?)?;
                continue;
            }
        };
        merge_cli_overlay(&mut value, &overlay);
    }
    Ok(ConfigLayer::new(ConfigLayerSource::CliFlag, value))
}

fn load_settings(raw: &str, cwd: &Path) -> Result<Value, CliConfigError> {
    let trimmed = kiana_json::js_trim(raw);
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        return parse_settings_object(trimmed);
    }

    let path = cwd.join(raw);
    match fs::read_to_string(&path) {
        Ok(content) => parse_settings_object(&content),
        // Keep existing paths usable and report JSON errors for inline-looking typos.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if trimmed.starts_with('{') || (trimmed.starts_with('[') && trimmed.ends_with(']')) {
                parse_settings_object(trimmed)
            } else {
                Err(CliConfigError::SettingsFileNotFound(path))
            }
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            Err(CliConfigError::InvalidSettingsJson)
        }
        Err(source) => Err(CliConfigError::SettingsFileRead { path, source }),
    }
}

fn parse_settings_object(raw: &str) -> Result<Value, CliConfigError> {
    parse_object(
        raw,
        CliConfigError::InvalidSettingsJson,
        CliConfigError::SettingsNotObject,
    )
}

fn parse_object(
    raw: &str,
    invalid_json: CliConfigError,
    not_object: CliConfigError,
) -> Result<Value, CliConfigError> {
    let value = kiana_json::parse(raw).map_err(|_| invalid_json)?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(not_object)
    }
}
