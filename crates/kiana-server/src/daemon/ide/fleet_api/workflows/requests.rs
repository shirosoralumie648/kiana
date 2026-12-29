//! Workflow control request payloads.

use super::*;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunRequest {
    pub(super) expected_run_id: Option<String>,
    pub(super) expected_graph_revision: Option<u64>,
    pub(super) expected_pause_id: Option<String>,
    #[serde(default)]
    pub(super) action: RunAction,
    pub(super) inputs: Option<Value>,
    pub(super) output: Option<Value>,
    pub(super) work: Option<WorkStart>,
    pub(super) target: Option<WorkWorkflowTarget>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RunAction {
    #[default]
    Start,
    Pause,
    Resume,
    ApproveGate,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplayRequest {
    pub(super) expected_run_id: Option<String>,
    pub(super) expected_graph_revision: Option<u64>,
    pub(super) node_id: String,
    pub(super) expected_pause_id: Option<String>,
    pub(super) continue_downstream: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResumeRequest {
    pub(super) expected_pause_id: Option<String>,
}
