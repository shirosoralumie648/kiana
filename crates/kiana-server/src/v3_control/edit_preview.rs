//! Lossless previews for multiline edits in the local approval broker.
//! Ordinary control-plane text strips all control characters. Only a
//! round-trippable JSON representation may be offered for these edits.
use kiana_session_core::work_protocol::sanitize::{sanitize_display, sanitize_text};
use serde_json::Value;

pub(crate) fn encode(tool: &str, builtin: bool, args: &Value) -> Option<String> {
    if !builtin || !matches!(tool, "write" | "edit") {
        return None;
    }
    let encoded = kiana_json::stringify_native(args);
    if encoded.len() > 65_536 || sanitize_text(&encoded, &[]) != encoded {
        return None;
    }
    // Compare both normalizations to catch credentials at line boundaries
    // and those split across lines. Never normalize a key, path or command.
    for separator in [" ", ""] {
        let mut check = args.clone();
        let obj = check.as_object_mut()?;
        if tool == "write" {
            normalize(obj.get_mut("content")?, separator)?;
        } else {
            for edit in obj.get_mut("edits")?.as_array_mut()? {
                for key in ["oldText", "newText"] {
                    if let Some(text) = edit.get_mut(key) {
                        normalize(text, separator)?;
                    }
                }
            }
        }
        let mut sanitized = check.clone();
        sanitize_display(&mut sanitized, &[]);
        if sanitized != check || &check == args {
            return None;
        }
    }
    Some(encoded)
}

fn normalize(value: &mut Value, separator: &str) -> Option<()> {
    *value = Value::String(value.as_str()?.replace(['\n', '\r', '\t'], separator));
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn multiline_changes_round_trip_without_weakening_other_controls() {
        let args = json!({"path":"x", "content":"a\n\tb\r\n\\n"});
        let encoded = encode("write", true, &args).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&encoded).unwrap(), args);
        assert!(encode("write", false, &args).is_none());
        assert!(encode("bash", true, &args).is_none());
        let edit = json!({"path":"x", "edits":[{"oldText":"x\n","newText":"y\n"}]});
        assert!(encode("edit", true, &edit).is_some());
        for hidden in [
            json!({"path":"x", "content":"a\n", "secret":"x"}),
            json!({"path":"x", "content":"a\n\u{202e}"}),
            json!({"path":"x", "content":"a\n\u{1b}[31m"}),
            json!({"path":"x\n", "content":"a\n"}),
            json!({"path":"x", "content":"\n".repeat(33_000)}),
        ] {
            assert!(encode("write", true, &hidden).is_none());
        }
    }
}
