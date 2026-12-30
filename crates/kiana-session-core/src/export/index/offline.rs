//! Read a session snapshot without taking a writer lease or migrating the source on disk.

use std::fs::File;
use std::io::{BufRead, BufReader};

use crate::session_manager::{
    CURRENT_SESSION_VERSION, SessionManager, SessionManagerError, create_session_id,
};
use kiana_ai::types::JsonValue;
use kiana_json::{
    js_num::parse_js_number,
    js_parse,
    js_string::{is_truthy, js_trim},
};

use super::SessionData;

pub(super) fn read_session(file: &File, path: &str) -> Result<SessionData, SessionManagerError> {
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut records = Vec::new();
    while reader.read_until(b'\n', &mut line)? != 0 {
        if let Ok(value) = js_parse::parse(js_trim(&String::from_utf8_lossy(&line)))
            && is_truthy(Some(&value))
        {
            records.push(value);
        }
        line.clear();
    }

    let mut records = records.into_iter();
    let mut header = match records.next() {
        Some(header) if is_header(&header) && header["id"].is_string() => header,
        None if file.metadata()?.len() == 0 => {
            SessionManager::in_memory(".", None, None)?.get_header_json()
        }
        _ => return Err(SessionManagerError::InvalidSessionFile { path: path.into() }),
    };
    let mut entries: Vec<_> = records.collect();
    migrate_entries(&mut header, &mut entries);
    entries.retain(|entry| !is_header(entry));
    let leaf_id = match entries.last() {
        Some(entry) => entry.get("id").cloned(),
        None => Some(JsonValue::Null),
    };

    Ok(SessionData {
        header,
        entries,
        leaf_id,
        system_prompt: None,
        tools: None,
        rendered_tools: None,
    })
}

fn is_header(value: &JsonValue) -> bool {
    value.get("type").and_then(JsonValue::as_str) == Some("session")
}

fn version_number(mut value: &JsonValue) -> f64 {
    let array = value.is_array();
    while let JsonValue::Array(values) = value {
        let [inner] = values.as_slice() else {
            return if values.is_empty() { 0.0 } else { f64::NAN };
        };
        value = inner;
    }
    match value {
        JsonValue::Null => 0.0,
        JsonValue::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        JsonValue::String(text) => parse_js_number(text),
        JsonValue::Bool(value) if !array => f64::from(u8::from(*value)),
        _ => f64::NAN,
    }
}

fn migrate_entries(header: &mut JsonValue, entries: &mut [JsonValue]) {
    let version = header
        .get("version")
        .filter(|value| !value.is_null())
        .map_or(1.0, version_number);
    if version < 2.0 {
        add_legacy_tree(entries);
    }
    if version < 3.0 {
        for entry in entries {
            if entry.get("type").and_then(JsonValue::as_str) == Some("message")
                && let Some(message) = entry.get_mut("message")
                && message.get("role").and_then(JsonValue::as_str) == Some("hookMessage")
            {
                message["role"] = JsonValue::from("custom");
            }
        }
    }
    if version < CURRENT_SESSION_VERSION {
        header["version"] = JsonValue::from(CURRENT_SESSION_VERSION);
    }
}

fn add_legacy_tree(entries: &mut [JsonValue]) {
    let ids: Vec<_> = entries
        .iter()
        .map(|entry| (!is_header(entry)).then(create_session_id))
        .collect();
    let mut parent = JsonValue::Null;
    for (entry, id) in entries.iter_mut().zip(&ids) {
        let Some(id) = id else { continue };
        let id = JsonValue::from(id.as_str());
        if let Some(object) = entry.as_object_mut() {
            object.insert("id".into(), id.clone());
            object.insert("parentId".into(), parent);
            if object.get("type").and_then(JsonValue::as_str) == Some("compaction")
                && let Some(index) = object.shift_remove("firstKeptEntryIndex")
                && let Some(index) = index.as_f64()
                && index >= 1.0
                && index.fract() == 0.0
                && let Some(Some(target)) = ids.get(index as usize - 1)
            {
                object.insert("firstKeptEntryId".into(), JsonValue::from(target.as_str()));
            }
        }
        parent = id;
    }
}
