//! An identity such as "ed" can occur by chance in both "passed" and a UUID.
//! Keep only structural values at their receipt schema positions. Secrets
//! and unsafe display text have already been removed before this pass.
use super::{Value, replace_identity_terms};

pub(super) fn scrub(value: &mut Value, terms: &[String]) {
    visit(value, terms, "", "");
}

fn visit(value: &mut Value, terms: &[String], section: &str, field: &str) {
    match value {
        Value::String(text) if !structural(section, field, text) => {
            *text = replace_identity_terms(text, terms);
        }
        Value::Array(items) => {
            for item in items {
                visit(item, terms, section, field);
            }
        }
        Value::Object(object) => {
            for (key, item) in object {
                visit(item, terms, field, key);
            }
        }
        _ => {}
    }
}

fn structural(section: &str, field: &str, text: &str) -> bool {
    match (section, field) {
        ("", "runId") => generated_id(text, false),
        ("attempts", "runId") => text
            .strip_prefix("run-")
            .is_some_and(|id| generated_id(id, false)),
        ("tickets", "id" | "after")
        | ("attempts" | "acceptance" | "selection", "ticketId")
        | ("events", "affectedTickets") => generated_id(text, true),
        ("attempts" | "totals", "usageStatus") => {
            matches!(text, "unknown" | "incomplete" | "complete")
        }
        ("acceptance", "verdict") => matches!(text, "passed" | "failed" | "unverified"),
        ("attempts", "terminal") => matches!(text, "accepted" | "needs_review" | "failed"),
        ("attempts", "stopReason") => matches!(
            text,
            "token_capped"
                | "turn_capped"
                | "cost_capped"
                | "time_capped"
                | "loop_capped"
                | "model_length_capped"
                | "permission_denied"
                | "approval_expired"
                | "error"
        ),
        ("acceptance", "family") => matches!(
            text,
            "file_exists"
                | "file_non_empty"
                | "file_json_valid"
                | "file_json_exact"
                | "file_csv_columns"
                | "file_written"
                | "tests_passed"
                | "run_answered"
                | "undecidable"
        ),
        _ => false,
    }
}

fn generated_id(id: &str, ticket: bool) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|uuid| {
        let bytes = uuid.as_bytes();
        let version = bytes[6] >> 4;
        uuid.to_string() == id && bytes[8] >> 6 == 2 && (version == 4 || ticket && version == 7)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_identity_is_scrubbed_in_prose_but_not_in_structural_values() {
        let id = "ed123456-1234-4567-8123-123456789abc";
        let mut payload = serde_json::json!({
            "runId": id,
            "goal": id,
            "tickets":[{"id":id,"after":[id],"objective":"passed"}],
            "attempts":[{"runId":format!("run-{id}"),"ticketId":id,"terminal":"accepted","model":"ed"}],
            "acceptance":[{"ticketId":id,"verdict":"passed","family":"tests_passed","detail":"passed"}],
            "totals":{"usageStatus":"incomplete"}
        });
        scrub(&mut payload, &["ed".into(), "in".into()]);
        assert_eq!(payload["runId"], id);
        assert_ne!(payload["goal"], id);
        assert_eq!(payload["tickets"][0]["id"], id);
        assert_eq!(payload["tickets"][0]["after"][0], id);
        assert_eq!(payload["tickets"][0]["objective"], "pass[user]");
        assert_eq!(payload["attempts"][0]["runId"], format!("run-{id}"));
        assert_eq!(payload["attempts"][0]["terminal"], "accepted");
        assert_eq!(payload["attempts"][0]["model"], "[user]");
        assert_eq!(payload["acceptance"][0]["verdict"], "passed");
        assert_eq!(payload["acceptance"][0]["detail"], "pass[user]");
        assert_eq!(payload["totals"]["usageStatus"], "incomplete");
        let mut arbitrary = serde_json::json!({"runId":"ed-local","tickets":[{"id":"ed"}]});
        scrub(&mut arbitrary, &["ed".into()]);
        assert_eq!(arbitrary["runId"], "[user]-local");
        assert_eq!(arbitrary["tickets"][0]["id"], "[user]");
    }
}
