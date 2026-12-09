use serde_json::Value;

use crate::hooks::error::HookConfigError;
use crate::hooks::event::HookEvent;
use crate::hooks::matcher::HookMatcher;

use super::diagnostics::validate_fields;
use super::handlers::parse_handler;
use super::{HookMatcherGroup, INVALID_CONFIG, INVALID_TYPE};

pub(super) fn parse_group_at(
    event: HookEvent,
    group_index: usize,
    value: &Value,
    errors: &mut Vec<HookConfigError>,
) -> Option<HookMatcherGroup> {
    let base_path = format!("hooks.{}.{}", event.as_str(), group_index);
    let Some(object) = value.as_object() else {
        errors.push(HookConfigError::new(
            base_path,
            INVALID_CONFIG,
            "This hook group must be an object. Use an object such as {\"hooks\": []}.",
        ));
        return None;
    };
    if let Err(error) = validate_fields(
        object,
        &base_path,
        "a matcher group",
        ["matcher", "hooks"].into_iter(),
    ) {
        errors.push(error);
        return None;
    }

    let matcher = match object.get("matcher") {
        None | Some(Value::Null) => None,
        Some(Value::String(pattern)) => {
            match HookMatcher::compile_for_event(Some(pattern), event) {
                Ok(matcher) => Some(matcher),
                Err(error) => {
                    let message = format!(
                        "Could not use this matcher. {error}. Fix the pattern or use a tool name such as \"bash\"."
                    );
                    errors.push(HookConfigError::new(
                        format!("{base_path}.matcher"),
                        INVALID_CONFIG,
                        message,
                    ));
                    return None;
                }
            }
        }
        Some(_) => {
            errors.push(HookConfigError::new(
                format!("{base_path}.matcher"),
                INVALID_TYPE,
                "`matcher` needs a string. Use a value such as \"bash\" or omit it to match every event of this kind.",
            ));
            return None;
        }
    };

    let Some(hooks_value) = object.get("hooks") else {
        errors.push(HookConfigError::new(
            format!("{base_path}.hooks"),
            INVALID_CONFIG,
            "This group is missing `hooks`. Add an array such as `\"hooks\": [{\"command\": \"echo ready\"}]`.",
        ));
        return None;
    };
    let Some(hooks_array) = hooks_value.as_array() else {
        errors.push(HookConfigError::new(
            format!("{base_path}.hooks"),
            INVALID_CONFIG,
            "This group's `hooks` field needs an array. Wrap each hook object in brackets, for example `[{\"command\": \"echo ready\"}]`.",
        ));
        return None;
    };

    let mut hooks = Vec::new();
    for (index, hook_value) in hooks_array.iter().enumerate() {
        match parse_handler(hook_value, event, &format!("{base_path}.hooks.{index}")) {
            Ok(handler) => hooks.push(handler),
            Err(error) => errors.push(error),
        }
    }

    if hooks.is_empty() {
        return None;
    }
    Some(HookMatcherGroup { matcher, hooks })
}
