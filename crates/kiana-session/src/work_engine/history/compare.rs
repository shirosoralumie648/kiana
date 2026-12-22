//! Align explicit logical steps and compare a fixed list of non-private fields.
use super::*;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonField {
    Regions,
    FilterMode,
    ResultCount,
    CheckStatus,
}

impl ComparisonField {
    fn value(self, original: &Value) -> Option<Value> {
        let value = original.pointer(match self {
            Self::Regions => "/structuredContent/regions",
            Self::FilterMode => "/structuredContent/filterMode",
            Self::ResultCount => "/structuredContent/resultCount",
            Self::CheckStatus => "/structuredContent/checkStatus",
        })?;
        let allowed = |s: &str| {
            !s.is_empty()
                && s.len() <= 16
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        };
        match self {
            Self::Regions => {
                let items = value.as_array()?;
                if items.len() > 64 {
                    return None;
                }
                let items = items
                    .iter()
                    .map(|v| v.as_str().filter(|s| allowed(s)))
                    .collect::<Option<BTreeSet<_>>>()?;
                Some(serde_json::json!(items))
            }
            Self::FilterMode => value
                .as_str()
                .filter(|s| matches!(*s, "all" | "include" | "exclude"))
                .map(|s| serde_json::json!(s)),
            Self::ResultCount => value.as_u64().map(|n| serde_json::json!(n)),
            Self::CheckStatus => value
                .as_str()
                .filter(|s| matches!(*s, "pass" | "fail" | "unknown"))
                .map(|s| serde_json::json!(s)),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComparisonStep {
    pub id: String,
    pub parent: Option<String>,
    pub order: u32,
    pub field: ComparisonField,
    /// Retries in logical order. The last attempt is compared.
    pub before: Vec<HistoryLocation>,
    pub after: Vec<HistoryLocation>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComparisonRequest {
    pub before_run: String,
    pub after_run: String,
    /// Versions must be independently confirmed by the operator, not inferred
    /// from equal task text or output hashes.
    pub before_input_version: String,
    pub after_input_version: String,
    pub steps: Vec<ComparisonStep>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkComparison {
    state: &'static str,
    before_run: String,
    after_run: String,
    before_input_version: String,
    after_input_version: String,
    profile_changed: bool,
    rows: Vec<ComparedStep>,
    first_observed: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ComparedStep {
    id: String,
    parent: Option<String>,
    order: u32,
    field: ComparisonField,
    state: &'static str,
    before: Option<Value>,
    after: Option<Value>,
    before_sources: Vec<HistoryLocation>,
    after_sources: Vec<HistoryLocation>,
}

impl WorkEngine {
    /// Deterministic comparison of two terminal executions under the same owned Work.
    pub async fn compare_history(
        &self,
        uid: &WorkUid,
        request: &ComparisonRequest,
    ) -> Result<WorkComparison, WorkEngineError> {
        let header = self.history_header(uid).await?;
        compare(&header, request, self.session().artifact_store().as_deref())
    }
}

pub(super) fn compare(
    header: &WorkHeader,
    request: &ComparisonRequest,
    store: Option<&kiana_core::artifact_store::ArtifactStore>,
) -> Result<WorkComparison, WorkEngineError> {
    let invalid = || {
        WorkEngineError::Invalid(
            "Comparison requires two terminal Runs of one Work and unique, bounded logical steps."
                .into(),
        )
    };
    let before = header
        .runs
        .get(&request.before_run)
        .filter(|run| run.work_id == header.work_id && run.terminal_result().is_some())
        .ok_or_else(invalid)?;
    let after = header
        .runs
        .get(&request.after_run)
        .filter(|run| run.work_id == header.work_id && run.terminal_result().is_some())
        .ok_or_else(invalid)?;
    if request.before_run == request.after_run || request.steps.len() > 64 {
        return Err(invalid());
    }
    let mut result = WorkComparison {
        state: "comparable",
        before_run: request.before_run.clone(),
        after_run: request.after_run.clone(),
        before_input_version: request.before_input_version.clone(),
        after_input_version: request.after_input_version.clone(),
        profile_changed: before.request.profile != after.request.profile,
        rows: vec![],
        first_observed: vec![],
    };
    if request.before_input_version.trim().is_empty()
        || request.before_input_version.len() > 128
        || request.before_input_version != request.after_input_version
    {
        result.state = "input_versions_incomparable";
        return Ok(result);
    }
    let mut seen = BTreeSet::new();
    let ids: BTreeMap<_, _> = request
        .steps
        .iter()
        .map(|step| (&step.id, step.order))
        .collect();
    for step in &request.steps {
        let well_ordered = step
            .parent
            .as_ref()
            .is_none_or(|parent| ids.get(parent).is_some_and(|order| *order < step.order));
        if step.id.is_empty()
            || step.id.len() > 128
            || !well_ordered
            || !seen.insert(&step.id)
            || !valid_attempts(&step.before, &request.before_run)
            || !valid_attempts(&step.after, &request.after_run)
        {
            return Err(invalid());
        }
        let from = step
            .before
            .last()
            .and_then(|loc| evidence(header, loc))
            .and_then(|entry| entry_output(entry, store))
            .and_then(|value| step.field.value(&value));
        let to = step
            .after
            .last()
            .and_then(|loc| evidence(header, loc))
            .and_then(|entry| entry_output(entry, store))
            .and_then(|value| step.field.value(&value));
        let state = match (step.before.is_empty(), step.after.is_empty(), &from, &to) {
            (true, false, _, _) => "added",
            (false, true, _, _) => "removed",
            (_, _, Some(a), Some(b)) if a == b => "equal",
            (_, _, Some(_), Some(_)) => "different",
            _ => "field_unavailable",
        };
        result.rows.push(ComparedStep {
            id: step.id.clone(),
            parent: step.parent.clone(),
            order: step.order,
            field: step.field,
            state,
            before: from,
            after: to,
            before_sources: step.before.clone(),
            after_sources: step.after.clone(),
        });
    }
    result
        .rows
        .sort_by(|a, b| (a.order, &a.id).cmp(&(b.order, &b.id)));
    if let Some(order) = result
        .rows
        .iter()
        .find(|row| row.state == "different")
        .map(|row| row.order)
    {
        // Parallel siblings at this logical position are reported together.
        result.first_observed = result
            .rows
            .iter()
            .filter(|row| row.order == order && row.state == "different")
            .map(|row| row.id.clone())
            .collect();
    }
    Ok(result)
}

fn valid_attempts(locations: &[HistoryLocation], run: &str) -> bool {
    locations.len() <= 8
        && locations
            .iter()
            .all(|loc| loc.run_id == run && loc.sequence > 0)
        && locations
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
}
