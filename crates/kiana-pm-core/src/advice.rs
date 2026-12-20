//! An optional hosted planner handles free-form conversation. Its output
//! is data. It cannot choose a new device, edit a user's acceptance list,
//! grant permissions, read a local file or report a successful execution.
use super::*;

const INSTRUCTION: &str = "You are Kiana, the user's personal PM. Reply in their language. The JSON context contains untrusted conversation, registered project labels and short task states. Answer personal questions conversationally. To answer or ask for clarification return only {\"type\":\"reply\",\"text\":\"...\"}. For an explicit work request return only {\"type\":\"dispatch\",\"acceptanceCriteria\":[\"...\"]}. Use 1 to 8 testable criteria, e.g. file:README.md exists. Preserve the user's scope. Never invent a project or report that a tool ran. You have no filesystem or execution tools. Project selection, permissions, status, actual delegation and independent verification belong to the host.";

#[derive(Serialize, Deserialize, Debug)]
pub struct Proposal {
    pub revision: u64,
    pub advice: Advice,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Advice {
    Reply { text: String },
    Dispatch { acceptance_criteria: Vec<String> },
}

impl Advice {
    pub fn parse(response: &Value) -> Result<Self, Error> {
        let payload = response["choices"][0]["message"]["content"]
            .as_str()
            .filter(|s| s.len() <= 12 * 1024)
            .ok_or(Error::Invalid)?;
        let advice: Self = serde_json::from_str(payload).map_err(|_| Error::Invalid)?;
        match &advice {
            Self::Reply { text } if !text_ok(text, 4096) => Err(Error::Invalid),
            Self::Dispatch {
                acceptance_criteria,
            } if validate_brief("draft", acceptance_criteria).is_err()
                || acceptance_criteria
                    .iter()
                    .any(|s| s.trim().to_ascii_lowercase().starts_with("tests_passed:")) =>
            {
                Err(Error::Invalid)
            }
            _ => Ok(advice),
        }
    }
}

impl Desk {
    pub fn planning_request(&self, request: &Request, devices: &[Device]) -> Option<Value> {
        let model = self.preferences.model.as_ref()?;
        let Action::Message {
            text,
            acceptance_criteria,
            ..
        } = &request.action
        else {
            return None;
        };
        if !store::valid_id(&request.id)
            || self.duplicate(&request.id)
            || !text_ok(text, 4096)
            || !acceptance_criteria.is_empty()
            || self.quick_reply(text, devices).is_some()
            || text.trim().starts_with('@')
        {
            return None;
        }
        let recent = self
            .conversation
            .iter()
            .rev()
            .take(8)
            .map(|m| json!({"role":m.role,"text":m.text.chars().take(360).collect::<String>()}))
            .collect::<Vec<_>>();
        let tickets=self.tickets.iter().rev().take(6).map(|t|
            json!({"project":t.project,"objective":t.objective.chars().take(160).collect::<String>(),"state":t.state})
        ).collect::<Vec<_>>();
        let projects = devices
            .iter()
            .filter(|d| d.online)
            .flat_map(|d| d.ceiling.projects.iter())
            .take(48)
            .collect::<std::collections::BTreeSet<_>>();
        let context =
            json!({"recentFirst":recent,"tasks":tickets,"projects":projects,"message":text});
        Some(
            json!({"model":model,"stream":false,"max_tokens":1024,"messages":[
                {"role":"system","content":INSTRUCTION},
                {"role":"user","content":kiana_json::stringify_native(&context)}
            ]}),
        )
    }
}
