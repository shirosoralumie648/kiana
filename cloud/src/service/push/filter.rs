use super::*;
use crate::domain::valid_alias;
use wasm_bindgen::JsValue;

#[derive(Clone)]
pub(super) struct Prefs {
    pub(super) approval: bool,
    pub(super) accepted: bool,
    pub(super) review: bool,
    pub(super) projects: Vec<String>,
    pub(super) quiet_start: Option<i64>,
    pub(super) quiet_end: Option<i64>,
    pub(super) quiet_offset: i64,
    pub(super) urgent_exempt: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            approval: true,
            accepted: true,
            review: true,
            projects: Vec::new(),
            quiet_start: None,
            quiet_end: None,
            quiet_offset: 0,
            urgent_exempt: true,
        }
    }
}

impl Prefs {
    pub(super) fn allows_project(&self, project: &str) -> bool {
        self.projects.is_empty() || self.projects.iter().any(|item| item == project)
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Filters {
    approval: Option<bool>,
    accepted: Option<bool>,
    review: Option<bool>,
    projects: Option<Vec<String>>,
    quiet_enabled: Option<bool>,
    quiet_start: Option<i64>,
    quiet_end: Option<i64>,
    quiet_offset: Option<i64>,
    urgent_exempt: Option<bool>,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            approval: None,
            accepted: None,
            review: None,
            projects: None,
            quiet_enabled: None,
            quiet_start: None,
            quiet_end: None,
            quiet_offset: None,
            urgent_exempt: None,
        }
    }
}

#[derive(Deserialize)]
struct Row {
    approval: i64,
    accepted: i64,
    review: i64,
    projects: String,
    quiet_start: Option<i64>,
    quiet_end: Option<i64>,
    quiet_offset: i64,
    urgent_exempt: i64,
}

pub(super) async fn load(db: &D1Database, desk: &str) -> Api<Prefs> {
    let row: Option<Row> = one(
        db,
        "SELECT approval,accepted,review,projects,quiet_start,quiet_end,quiet_offset,urgent_exempt
        FROM pm_push_preference WHERE desk=?",
        &[desk.into()],
    )
    .await?;
    let Some(row) = row else {
        return Ok(Prefs::default());
    };
    let projects = serde_json::from_str::<Value>(&row.projects)
        .ok()
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .into_iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .filter(|item| valid_alias(item))
                .collect()
        })
        .unwrap_or_default();
    let (quiet_start, quiet_end) = match (row.quiet_start, row.quiet_end) {
        (Some(start), Some(end))
            if (0..1440).contains(&start) && (0..1440).contains(&end) && start != end =>
        {
            (Some(start), Some(end))
        }
        _ => (None, None),
    };
    Ok(Prefs {
        approval: row.approval != 0,
        accepted: row.accepted != 0,
        review: row.review != 0,
        projects,
        quiet_start,
        quiet_end,
        quiet_offset: row.quiet_offset.clamp(-840, 840),
        urgent_exempt: row.urgent_exempt != 0,
    })
}

fn apply(mut prefs: Prefs, filters: Filters) -> Api<Prefs> {
    if let Some(value) = filters.approval {
        prefs.approval = value;
    }
    if let Some(value) = filters.accepted {
        prefs.accepted = value;
    }
    if let Some(value) = filters.review {
        prefs.review = value;
    }
    if let Some(value) = filters.urgent_exempt {
        prefs.urgent_exempt = value;
    }
    if let Some(value) = filters.quiet_offset {
        if !(-840..=840).contains(&value) {
            return Err(INVALID);
        }
        prefs.quiet_offset = value;
    }
    if let Some(projects) = filters.projects {
        if projects.len() > 50 {
            return Err(INVALID);
        }
        let mut clean = Vec::new();
        for project in projects {
            if !valid_alias(&project) {
                return Err(INVALID);
            }
            if !clean.contains(&project) {
                clean.push(project);
            }
        }
        prefs.projects = clean;
    }
    if let Some(start) = filters.quiet_start {
        if !(0..1440).contains(&start) {
            return Err(INVALID);
        }
        prefs.quiet_start = Some(start);
    }
    if let Some(end) = filters.quiet_end {
        if !(0..1440).contains(&end) {
            return Err(INVALID);
        }
        prefs.quiet_end = Some(end);
    }
    if filters.quiet_enabled == Some(false) {
        prefs.quiet_start = None;
        prefs.quiet_end = None;
    }
    if filters.quiet_enabled == Some(true)
        && (prefs.quiet_start.is_none() || prefs.quiet_end.is_none())
    {
        return Err(INVALID);
    }
    if prefs.quiet_start.is_some() != prefs.quiet_end.is_some()
        || (prefs.quiet_start == prefs.quiet_end && prefs.quiet_start.is_some())
    {
        return Err(INVALID);
    }
    Ok(prefs)
}

fn optional_number(value: Option<i64>) -> JsValue {
    value.map_or(JsValue::NULL, |number| JsValue::from_f64(number as f64))
}

fn flag(value: bool) -> JsValue {
    JsValue::from_f64(if value { 1.0 } else { 0.0 })
}

pub(super) async fn save(
    db: &D1Database,
    desk: &str,
    account: &str,
    filters: Filters,
) -> Api<Prefs> {
    let prefs = apply(load(db, desk).await?, filters)?;
    let projects = kiana_json::stringify_native(&json!(prefs.projects));
    run(
        db,
        "INSERT INTO pm_push_preference(desk,account_id,approval,accepted,review,projects,
            quiet_start,quiet_end,quiet_offset,urgent_exempt,updated_at)
        VALUES (?,?,?,?,?,?,?,?,?,?,?)
        ON CONFLICT(desk) DO UPDATE SET account_id=excluded.account_id,
            approval=excluded.approval,accepted=excluded.accepted,review=excluded.review,
            projects=excluded.projects,quiet_start=excluded.quiet_start,
            quiet_end=excluded.quiet_end,quiet_offset=excluded.quiet_offset,
            urgent_exempt=excluded.urgent_exempt,updated_at=excluded.updated_at",
        &[
            desk.into(),
            account.into(),
            flag(prefs.approval),
            flag(prefs.accepted),
            flag(prefs.review),
            projects.into(),
            optional_number(prefs.quiet_start),
            optional_number(prefs.quiet_end),
            JsValue::from_f64(prefs.quiet_offset as f64),
            flag(prefs.urgent_exempt),
            ms(now()),
        ],
    )
    .await?;
    Ok(prefs)
}

pub(super) fn quiet_until(at: u64, prefs: &Prefs) -> Option<u64> {
    let start = prefs.quiet_start?;
    let end = prefs.quiet_end?;
    let minute = ((at / 60_000) as i64 + prefs.quiet_offset).rem_euclid(1440);
    if (start < end && (start..end).contains(&minute))
        || (start > end && (minute >= start || minute < end))
    {
        Some(at - at % 60_000 + (end - minute).rem_euclid(1440) as u64 * 60_000)
    } else {
        None
    }
}

pub(super) fn status_json(prefs: &Prefs) -> Value {
    json!({
        "approval": prefs.approval,
        "accepted": prefs.accepted,
        "review": prefs.review,
        "projects": prefs.projects,
        "quietEnabled": prefs.quiet_start.is_some(),
        "quietStart": prefs.quiet_start,
        "quietEnd": prefs.quiet_end,
        "quietOffset": prefs.quiet_offset,
        "urgentExempt": prefs.urgent_exempt,
    })
}
