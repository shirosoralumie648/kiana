use serde_json::{Map, Value};

use crate::hooks::error::HookConfigError;
use crate::hooks::event::HookEvent;

use super::INVALID_CONFIG;

pub(super) fn unknown_event(name: &str) -> HookConfigError {
    let names = HookEvent::ALL.map(HookEvent::as_str);
    let suggestion = match name.to_ascii_lowercase().as_str() {
        "beforetool" => Some("PreToolUse"),
        "aftertool" => Some("PostToolUse"),
        _ => nearest_name(name, names.into_iter()),
    };
    let correction = correction(suggestion);
    HookConfigError::new(
        field_path("hooks", name),
        INVALID_CONFIG,
        format!(
            "Unknown hook event {name:?}.{correction} Use a supported event name ({}).",
            names.join(", ")
        ),
    )
}

pub(super) fn unknown_handler_type(kind: &str, path: String) -> HookConfigError {
    let types = ["command", "http", "prompt"];
    let correction = correction(nearest_name(kind, types.into_iter()));
    HookConfigError::new(
        path,
        INVALID_CONFIG,
        format!(
            "Unknown hook type {kind:?}.{correction} Set `type` to \"command\", \"http\", or \"prompt\"."
        ),
    )
}

pub(super) fn validate_fields(
    object: &Map<String, Value>,
    base_path: &str,
    context: &str,
    fields: impl Iterator<Item = &'static str> + Clone,
) -> Result<(), HookConfigError> {
    let Some(field) = object
        .keys()
        .find(|key| !fields.clone().any(|field| field == key.as_str()))
    else {
        return Ok(());
    };
    let fix = if let Some(suggestion) = nearest_name(field, fields.clone()) {
        format!("Did you mean {suggestion:?}? Rename the field to {suggestion:?} or remove it.")
    } else {
        let accepted = fields.collect::<Vec<_>>().join(", ");
        format!("Remove it or use a supported field ({accepted}).")
    };
    Err(HookConfigError::new(
        field_path(base_path, field),
        "hook_config_unknown_field",
        format!("Unknown field {field:?} in {context}. {fix}"),
    ))
}

fn field_path(parent: &str, field: &str) -> String {
    if !field.is_empty()
        && field
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        format!("{parent}.{field}")
    } else {
        format!("{parent}[{field:?}]")
    }
}

fn correction(suggestion: Option<&str>) -> String {
    suggestion
        .map(|name| format!(" Did you mean {name:?}?"))
        .unwrap_or_default()
}

fn nearest_name<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    const MAX_DISTANCE: usize = 2;

    let name: Vec<_> = name.chars().map(|ch| ch.to_ascii_lowercase()).collect();
    candidates
        .filter(|candidate| name.len().abs_diff(candidate.chars().count()) <= MAX_DISTANCE)
        .map(|candidate| (edit_distance(&name, candidate), candidate))
        .filter(|(distance, _)| *distance <= MAX_DISTANCE)
        .min()
        .map(|(_, candidate)| candidate)
}

fn edit_distance(name: &[char], candidate: &str) -> usize {
    let mut row: Vec<_> = (0..=name.len()).collect();
    for (index, character) in candidate.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = index + 1;
        for (column, name_character) in name.iter().enumerate() {
            let above = row[column + 1];
            let substitution = usize::from(*name_character != character.to_ascii_lowercase());
            row[column + 1] = (row[column] + 1)
                .min(above + 1)
                .min(diagonal + substitution);
            diagonal = above;
        }
    }
    row[name.len()]
}
