//! Event profile selection and compatibility names for stream initialization.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::InitializeResponse;
use crate::ProtocolError;

/// Recommended stream verbosity negotiated at initialization.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventProfile {
    /// Include all events except requested opt-outs.
    #[default]
    Full,
    /// Skip message snapshots and model deltas while retaining tool and permission events.
    Compact,
    /// Emit only initialization, control frames, and turn results.
    ResultOnly,
}

impl EventProfile {
    pub(super) fn from_request_body(
        body: &Map<String, Value>,
    ) -> Result<Option<Self>, ProtocolError> {
        Option::<Self>::deserialize(body.get("event_profile").unwrap_or(&Value::Null)).map_err(
            |_| ProtocolError::UnexpectedFieldValue {
                field: "request.event_profile".into(),
                expected: "\"full\", \"compact\", \"result_only\", or null",
            },
        )
    }
}

impl InitializeResponse {
    /// Apply the negotiated preset and explicit opt-outs to a top-level frame type.
    /// Initialization, control, and results always pass so the client can make progress.
    pub fn includes_event(&self, event_type: &str) -> bool {
        if matches!(
            event_type,
            "system_init"
                | "result"
                | "control_request"
                | "control_response"
                | "control_cancel_request"
        ) {
            return true;
        }
        if self.opt_out_events.iter().any(|event| event == event_type) {
            return false;
        }
        match self.event_profile.unwrap_or_default() {
            EventProfile::Full => true,
            EventProfile::Compact => !matches!(
                event_type,
                "message_start" | "message_update" | "message_end"
            ),
            EventProfile::ResultOnly => false,
        }
    }
}
