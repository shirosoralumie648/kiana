//! Manifest import and CSV/JSON parsing for read-only document batches.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::subagent::result::sha256_hex;

use super::BatchError;
use super::store::BatchStore;

/// Concurrency and spend limits for one batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchLimits {
    pub concurrency: usize,
    #[serde(default)]
    pub max_cost_usd: Option<f64>,
    #[serde(default)]
    pub max_tokens: Option<u64>,
}

impl Default for BatchLimits {
    fn default() -> Self {
        Self {
            concurrency: 4,
            max_cost_usd: None,
            max_tokens: None,
        }
    }
}

impl BatchLimits {
    /// Rejects invalid concurrency and negative or non-finite spend limits.
    pub fn validate(&self) -> Result<(), String> {
        if self.concurrency == 0 || self.concurrency > 32 {
            return Err("concurrency must be between 1 and 32".into());
        }
        if let Some(cost) = self.max_cost_usd
            && (!cost.is_finite() || cost < 0.0)
        {
            return Err("max cost must be a finite non-negative number".into());
        }
        Ok(())
    }
}

/// One stable manifest row with resolved source path and input versions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchRow {
    pub index: usize,
    pub id: String,
    pub source: String,
    pub source_path: String,
    pub task: String,
    pub source_version: String,
    pub task_version: String,
    pub input_version: String,
    #[serde(default)]
    pub missing: bool,
    #[serde(default)]
    pub removed: bool,
}

/// Versioned persisted batch definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchSpec {
    pub format_version: u32,
    pub batch_id: String,
    pub manifest_path: String,
    pub rows: Vec<BatchRow>,
    pub limits: BatchLimits,
}

pub(super) struct ManifestEntry {
    pub id: String,
    pub source: String,
    pub source_path: String,
    pub task: String,
    pub source_version: String,
    pub task_version: String,
    pub input_version: String,
    pub missing: bool,
}

struct RawRow {
    id: String,
    source: String,
    task: String,
}

/// Imports a manifest, persists the spec, and returns it for previewing.
pub fn import_manifest(
    store: &BatchStore,
    manifest_path: &Path,
    limits: BatchLimits,
) -> Result<BatchSpec, BatchError> {
    limits.validate().map_err(BatchError::Manifest)?;
    let (manifest, entries) = resolve_manifest(manifest_path)?;
    let rows = entries
        .into_iter()
        .enumerate()
        .map(|(offset, entry)| BatchRow {
            index: offset + 1,
            id: entry.id,
            source: entry.source,
            source_path: entry.source_path,
            task: entry.task,
            source_version: entry.source_version,
            task_version: entry.task_version,
            input_version: entry.input_version,
            missing: entry.missing,
            removed: false,
        })
        .collect();
    let spec = BatchSpec {
        format_version: 1,
        batch_id: format!("batch-{}", uuid::Uuid::new_v4()),
        manifest_path: manifest,
        rows,
        limits,
    };
    store.save_spec(&spec)?;
    Ok(spec)
}

/// Reads a manifest, validates ids, hashes sources/tasks, and marks missing files.
pub(super) fn resolve_manifest(
    manifest_path: &Path,
) -> Result<(String, Vec<ManifestEntry>), BatchError> {
    let canonical = manifest_path.canonicalize().map_err(|error| {
        BatchError::Manifest(format!(
            "cannot read manifest {}: {error}",
            manifest_path.display()
        ))
    })?;
    let text = std::fs::read_to_string(&canonical).map_err(|error| {
        BatchError::Manifest(format!(
            "cannot read manifest {}: {error}",
            canonical.display()
        ))
    })?;
    let raw = parse_manifest(&canonical, &text).map_err(BatchError::Manifest)?;
    let base = canonical.parent().unwrap_or_else(|| Path::new("."));
    let mut seen = BTreeSet::new();
    let mut entries = Vec::with_capacity(raw.len());
    for row in raw {
        if !seen.insert(row.id.clone()) {
            return Err(BatchError::Manifest(format!(
                "duplicate id in manifest: {}",
                row.id
            )));
        }
        let requested = Path::new(&row.source);
        let source_path = if requested.is_absolute() {
            requested.to_path_buf()
        } else {
            base.join(requested)
        };
        let (resolved, bytes) = match std::fs::read(&source_path) {
            Ok(bytes) => (
                source_path.canonicalize().unwrap_or(source_path.clone()),
                Some(bytes),
            ),
            Err(_) => (source_path.clone(), None),
        };
        let missing = bytes.is_none();
        let source_version = bytes
            .as_deref()
            .map_or_else(|| "missing".to_string(), sha256_hex);
        let task_version = sha256_hex(row.task.as_bytes());
        let input_version = sha256_hex(format!("{source_version}:{task_version}").as_bytes());
        entries.push(ManifestEntry {
            id: row.id,
            source: row.source,
            source_path: resolved.to_string_lossy().into_owned(),
            task: row.task,
            source_version,
            task_version,
            input_version,
            missing,
        });
    }
    Ok((canonical.to_string_lossy().into_owned(), entries))
}

fn parse_manifest(path: &Path, text: &str) -> Result<Vec<RawRow>, String> {
    let text = kiana_json::strip_utf8_bom(text);
    let trimmed = text.trim_start();
    let is_json = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        || trimmed.starts_with('[')
        || trimmed.starts_with('{');
    if is_json {
        parse_json_rows(text)
    } else {
        parse_csv_rows(text)
    }
}

fn parse_csv_rows(text: &str) -> Result<Vec<RawRow>, String> {
    let records = parse_csv_records(text)?;
    let header = records
        .first()
        .ok_or_else(|| "manifest is empty".to_string())?;
    let columns = header
        .iter()
        .map(|column| column.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();
    let id_col = column(&columns, "id")?;
    let source_col = column(&columns, "source")?;
    let task_col = column(&columns, "task")?;
    if records.len() <= 1 {
        return Err("manifest is empty".into());
    }
    let mut rows = Vec::new();
    for (offset, record) in records.iter().enumerate().skip(1) {
        let id = record.get(id_col).map_or("", |value| value.trim());
        let source = record.get(source_col).map_or("", |value| value.trim());
        let task = record.get(task_col).map_or("", |value| value.trim());
        if id.is_empty() || source.is_empty() || task.is_empty() {
            return Err(format!(
                "manifest row {} is missing id, source, or task",
                offset
            ));
        }
        rows.push(RawRow {
            id: id.to_string(),
            source: source.to_string(),
            task: task.to_string(),
        });
    }
    if rows.is_empty() {
        return Err("manifest is empty".into());
    }
    Ok(rows)
}

fn column(columns: &[String], name: &str) -> Result<usize, String> {
    columns
        .iter()
        .position(|column| column == name)
        .ok_or_else(|| format!("manifest header must include {name}"))
}

fn parse_json_rows(text: &str) -> Result<Vec<RawRow>, String> {
    let value = kiana_json::parse_native(text)
        .map_err(|error| format!("invalid manifest JSON: {error}"))?;
    let items = match &value {
        Value::Array(items) => items.clone(),
        Value::Object(map) => map
            .get("rows")
            .or_else(|| map.get("items"))
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| "manifest JSON must be an array or contain rows".to_string())?,
        _ => return Err("manifest JSON must be an array or contain rows".into()),
    };
    if items.is_empty() {
        return Err("manifest is empty".into());
    }
    let mut rows = Vec::new();
    for (offset, item) in items.iter().enumerate() {
        let object = item
            .as_object()
            .ok_or_else(|| format!("manifest row {} must be an object", offset + 1))?;
        let (id, source, task) = (
            json_field(object, "id"),
            json_field(object, "source"),
            json_field(object, "task"),
        );
        if id.is_empty() || source.is_empty() || task.is_empty() {
            return Err(format!(
                "manifest row {} is missing id, source, or task",
                offset + 1
            ));
        }
        rows.push(RawRow {
            id: id.to_string(),
            source: source.to_string(),
            task: task.to_string(),
        });
    }
    Ok(rows)
}

fn json_field<'a>(object: &'a serde_json::Map<String, Value>, name: &str) -> &'a str {
    object
        .get(name)
        .and_then(Value::as_str)
        .map_or("", |value| value.trim())
}

/// Parses CSV records including BOM, quoted fields, commas, and CRLF/LF newlines.
pub(super) fn parse_csv_records(text: &str) -> Result<Vec<Vec<String>>, String> {
    let text = kiana_json::strip_utf8_bom(text);
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() => in_quotes = true,
            ',' => record.push(std::mem::take(&mut field)),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
            }
            '\n' => {
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
            }
            _ => field.push(ch),
        }
    }
    if in_quotes {
        return Err("unterminated quoted CSV field".into());
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    records.retain(|record| !(record.len() == 1 && record[0].trim().is_empty()));
    Ok(records)
}
