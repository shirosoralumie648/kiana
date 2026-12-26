//! Work-scoped journal of advisory deltas. The immutable ledger is rendered
//! independently and never round-trips through model-generated Markdown.

use super::*;
use crate::work_context::escape_xml;
use crate::work_d0::Digest;
use crate::work_ops::work_evidence_id;
use crate::work_pm_v2::notes::{
    MAX_WORKBENCH_TOKENS, SubtaskState, WorkbenchNotes, ZoneBBudget, ZoneBItem,
};
use kiana_ai::utils::estimate::estimate_text_tokens;
use serde::Serialize;

const ENTRY: &str = "kiana.pm.workbench.v1";
const MAX_ITEMS: usize = 48;
const MAX_ID: usize = 48;

pub(super) fn schema() -> Value {
    json!({"type":"object","properties":{
        "op":{"type":"string","enum":["upsert_item","deprecate_item","link_pointer","refute_item"],"description":"Operation to apply: upsert_item, deprecate_item, link_pointer, or refute_item."},
        "id":{"type":"string","description":"Stable identifier of 1–48 ASCII letters, digits, dot, underscore or dash."},
        "kind":{"type":"string","enum":["subtask","hypothesis"],"description":"Item kind: subtask for planned work, or hypothesis for an assumption to test. Required for upsert_item."},
        "summary":{"type":"string","description":"Single line, up to 512 characters. No observations or commands granting permissions."},
        "state":{"type":"string","enum":["pending","running","blocked","completed"],"description":"Optional status for an upserted subtask: pending, running, blocked, or completed."},
        "falsification":{"type":"string","description":"Required for a hypothesis. What would rule it out?"},
        "refute_on_failure":{"type":"string","description":"Optional. Exact frozen tests_passed command, without the prefix."},
        "receipt_id":{"type":"string","description":"Current receipt for link_pointer or verifier refutation."}
    },"required":["op","id"],"additionalProperties":false})
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    owner: String,
    uid: String,
    edit: Edit,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    UpsertItem {
        id: String,
        kind: Kind,
        summary: String,
        state: Option<State>,
        falsification: Option<String>,
        refute_on_failure: Option<String>,
    },
    DeprecateItem {
        id: String,
    },
    LinkPointer {
        id: String,
        receipt_id: String,
    },
    RefuteItem {
        id: String,
        receipt_id: String,
    },
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Subtask,
    Hypothesis,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Pending,
    Running,
    Blocked,
    Completed,
}

fn valid_id(id: &str) -> bool {
    (1..=MAX_ID).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn note(text: &str) -> Result<String, String> {
    if text.trim().is_empty()
        || text.chars().count() > 512
        || text.chars().any(char::is_control)
        || text.contains(['<', '>', '[', ']', '\u{2028}', '\u{2029}'])
    {
        return Err("Use a single plain-text line of 1–512 characters without markup.".into());
    }
    Ok(kiana_core::redact::redact(text.trim(), &[]))
}

impl Edit {
    fn id(&self) -> &str {
        match self {
            Self::UpsertItem { id, .. }
            | Self::DeprecateItem { id }
            | Self::LinkPointer { id, .. }
            | Self::RefuteItem { id, .. } => id,
        }
    }

    fn check(&self) -> Option<&str> {
        if let Self::UpsertItem {
            kind: Kind::Hypothesis,
            refute_on_failure,
            ..
        } = self
        {
            return refute_on_failure.as_deref();
        }
        None
    }

    fn item(&self) -> Result<ZoneBItem, String> {
        match self {
            Self::UpsertItem {
                kind: Kind::Subtask,
                summary,
                state,
                falsification: None,
                refute_on_failure: None,
                ..
            } => Ok(ZoneBItem::Subtask {
                summary: note(summary)?,
                state: match state.unwrap_or(State::Pending) {
                    State::Pending => SubtaskState::Pending,
                    State::Running => SubtaskState::Running,
                    State::Blocked => SubtaskState::Blocked,
                    State::Completed => SubtaskState::Completed,
                },
            }),
            Self::UpsertItem {
                kind: Kind::Hypothesis,
                summary,
                state: None,
                falsification: Some(test),
                ..
            } => Ok(ZoneBItem::Finding {
                summary: note(summary)?,
                falsification: note(test)?,
            }),
            _ => Err(
                "Use state only for subtasks. A hypothesis requires a falsification condition."
                    .into(),
            ),
        }
    }
}

fn zone_a(header: &WorkHeader) -> String {
    let contract = match header.tip_run() {
        Some(run) => crate::work_context::work_context_attachment_with_header(run, Some(header)),
        None => crate::work_context::work_header_attachment(header),
    };
    let mut text = format!(
        "## Zone A · Work #{} · {} · revision {}\n{contract}\n",
        header.work_id.0,
        header.state.as_str(),
        header.revision
    );
    if let Some(run) = header.tip_run()
        && let Some(result) = run.terminal_result()
    {
        text.push_str(&format!("run_id: {}\n", escape_xml(&run.run_id.0)));
        text.push_str("Receipt index (verify before use)\n");
        for item in result
            .evidence
            .iter()
            .rev()
            .filter(|item| item.host_builtin == Some(true) && item.signed_receipt.is_some())
            .take(12)
        {
            text.push_str(&format!(
                "- {} · {} · {}\n",
                escape_xml(&item.tool),
                escape_xml(&item.status),
                work_evidence_id(&run.run_id.0, item.seq)
            ));
        }
    }
    text
}

struct Board {
    ledger: String,
    notes: WorkbenchNotes,
}

impl Board {
    fn render(&self) -> String {
        format!("{}{}", self.ledger, self.notes.render_zone_b())
    }
}

impl Core {
    /// Journal entries never cross a fork, a session boundary, or two Works
    /// that happen to have the same display number. Tombstones shadow old rows.
    fn edits(&self, header: &WorkHeader) -> Vec<Edit> {
        self.with_session(|manager| {
            let mut seen = HashSet::new();
            let mut edits = Vec::new();
            for entry in crate::work_context::work_branch_rev(manager) {
                let SessionEntry::Custom(custom) = entry else {
                    continue;
                };
                if custom.custom_type != ENTRY {
                    continue;
                }
                let Some(data) = custom.data.as_ref() else {
                    continue;
                };
                if data["uid"] != header.work_uid || data["owner"] != manager.get_session_id() {
                    continue;
                }
                let Ok(entry) = serde_json::from_value::<Entry>(data.clone()) else {
                    continue;
                };
                if !valid_id(entry.edit.id()) || !seen.insert(entry.edit.id().to_owned()) {
                    continue;
                }
                if !matches!(entry.edit, Edit::DeprecateItem { .. }) {
                    edits.push(entry.edit);
                }
                if edits.len() == MAX_ITEMS {
                    break;
                }
            }
            edits.reverse();
            edits
        })
    }

    fn board(&self, header: &WorkHeader, edits: &[Edit]) -> Board {
        let mut ledger = zone_a(header);
        if let Some(report) =
            self.with_session(|manager| crate::work_context::project_report(manager, header))
        {
            ledger.push('\n');
            ledger.push_str(&report.render());
            ledger.push('\n');
        }
        let mut budget = ZoneBBudget::default();
        let available = MAX_WORKBENCH_TOKENS.saturating_sub(estimate_text_tokens(&ledger));
        budget.max_tokens = budget.max_tokens.min(available);
        let mut notes = WorkbenchNotes::new(budget);
        let facts = if edits
            .iter()
            .any(|edit| matches!(edit, Edit::LinkPointer { .. }))
        {
            self.facts(header, None)
        } else {
            Default::default()
        };
        for edit in edits {
            let id = edit.id();
            match edit {
                Edit::UpsertItem { .. } => {
                    if let Ok(item) = edit.item() {
                        notes.upsert_item(id, item);
                    }
                }
                Edit::LinkPointer { receipt_id, .. } => {
                    let observation = facts.observations.get(receipt_id);
                    notes.upsert_item(
                        id,
                        ZoneBItem::Observation {
                            summary: observation
                                .cloned()
                                .unwrap_or_else(|| "unavailable".to_string()),
                            receipt: Digest(receipt_id.clone()),
                        },
                    );
                    if observation.is_none() {
                        notes.evict_stale(id);
                    }
                }
                Edit::RefuteItem { receipt_id, .. } => {
                    notes.mark_refuted(id, Digest(receipt_id.clone()));
                }
                Edit::DeprecateItem { .. } => {}
            }
        }
        Board { ledger, notes }
    }

    fn append_edit(&self, header: &WorkHeader, edit: Edit) -> Result<(), String> {
        let owner = &header.owner_conversation_id;
        let data = serde_json::to_value(Entry {
            owner: owner.clone(),
            uid: header.work_uid.clone(),
            edit,
        })
        .map_err(|error| error.to_string())?;
        self.append_work_control(owner, ENTRY, data)
    }

    pub(super) fn edit_workbench(
        &self,
        header: &WorkHeader,
        args: Value,
    ) -> Result<String, String> {
        let edit: Edit = serde_json::from_value(args).map_err(|error| error.to_string())?;
        let id = edit.id().to_owned();
        if !valid_id(&id) {
            return Err(
                "Use 1–48 ASCII letters, digits, dots, underscores or dashes as the id.".into(),
            );
        }
        let mut edits = self.edits(header);
        let prior = edits.iter().find(|other| other.id() == id);
        match &edit {
            Edit::UpsertItem { .. } => {
                edit.item()?;
                if let Some(command) = edit.check()
                    && !header
                        .acceptance_criteria
                        .contains(&format!("tests_passed:{command}"))
                {
                    return Err(
                        "refute_on_failure must match a frozen test command exactly.".into(),
                    );
                }
            }
            Edit::DeprecateItem { .. } => {
                if prior.is_none() {
                    return Err("No such workbench item.".into());
                }
            }
            Edit::LinkPointer { receipt_id, .. } => {
                if !self
                    .facts(header, None)
                    .observations
                    .contains_key(receipt_id)
                {
                    return Err(
                        "Only a current verified receipt can support an observation.".into(),
                    );
                }
            }
            Edit::RefuteItem { receipt_id, .. } => {
                let command = prior
                    .and_then(Edit::check)
                    .ok_or("Expected a testable hypothesis.")?;
                let facts = self.facts(header, None);
                if !facts.refuted_by(header, command, receipt_id) {
                    return Err(
                        "No independent rejection matches this hypothesis and receipt.".into(),
                    );
                }
            }
        }
        if matches!(edit, Edit::UpsertItem { .. } | Edit::LinkPointer { .. }) {
            edits.retain(|other| other.id() != id);
            edits.push(edit.clone());
            if !self.board(header, &edits).notes.contains(&id) {
                return Err("Item is stale or exceeds the workbench budget.".into());
            }
        }
        self.append_edit(header, edit)?;
        Ok(format!(
            "Updated workbench item {id}. The Work contract is unchanged."
        ))
    }

    pub(in crate::agent_session) fn board_attachment(&self, header: &WorkHeader) -> String {
        let board = self.board(header, &self.edits(header));
        format!(
            "<pm-workbench source=\"user_data\">\n{}</pm-workbench>",
            board.render()
        )
    }
}

impl AgentSession {
    /// Snapshot for human readers. The UID accompanies its Markdown so delayed
    /// responses can never be presented as the notes of a different Work.
    pub async fn pm_workbench(&self) -> Result<(String, String), String> {
        if !self.core.is_pm() {
            return Err("Select a Work first.".into());
        }
        let scope = self.core.inspection_scope();
        let header = self.core.focused_header(&scope).await?;
        if self.core.inspection_scope() != scope {
            return Err("Work focus changed.".into());
        }
        let board = self.core.board(&header, &self.core.edits(&header));
        let text = board
            .render()
            .lines()
            .filter(|line| !line.starts_with("<work-context ") && *line != "</work-context>")
            .map(crate::panel_commands::sanitize_status_text)
            .collect::<Vec<_>>()
            .join("\n");
        Ok((header.work_uid, text))
    }

    pub(crate) fn validate_workbench_refs(
        &self,
        header: &WorkHeader,
        brief: &str,
    ) -> Result<(), String> {
        if !brief.contains("[[") {
            return Ok(());
        }
        let notes = self.core.board(header, &self.core.edits(header)).notes;
        for start in brief.split("[[").skip(1) {
            if let Some((id, _)) = start.split_once("]]")
                && valid_id(id)
                && !notes.contains(id)
            {
                return Err(format!(
                    "Workbench item [[{id}]] is missing, stale or refuted. Recheck before delegating."
                ));
            }
        }
        Ok(())
    }

    /// Called only after the verifier's rejection was durably committed. A
    /// later successful run must not resurrect a falsified hypothesis.
    pub(crate) fn retire_verified_hypotheses(
        &self,
        header: &WorkHeader,
        run: Option<&str>,
        revision: Option<&str>,
    ) {
        if run.is_none()
            || header.tip_run().map(|tip| tip.run_id.0.as_str()) != run
            || revision.is_none()
        {
            return;
        }
        let edits = self.core.edits(header);
        if !edits.iter().any(|edit| edit.check().is_some()) {
            return;
        }
        let facts = self.core.facts(header, None);
        if facts.revision.as_deref() != revision {
            return;
        }
        for edit in edits {
            let Some(receipt) = edit.check().and_then(|command| facts.failures.get(command)) else {
                continue;
            };
            let retire = Edit::RefuteItem {
                id: edit.id().to_owned(),
                receipt_id: receipt.clone(),
            };
            if let Err(error) = self.core.append_edit(header, retire) {
                self.record_continuity_diagnostic(format!(
                    "Could not retire workbench hypothesis: {error}"
                ));
            }
        }
    }
}
