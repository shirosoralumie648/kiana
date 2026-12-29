//! Optional admission quotas. All windows are evaluated by a single D1 insert.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use worker::{D1Database, Env, Request};

use super::db::{ms, one, run};
use super::http::*;

const HOUR: u64 = 3_600_000;
const MAX_QUOTA: u64 = 1_000_000_000_000;
const CONFIG_ERROR: Fault = Fault(503, "quota_configuration_unavailable");

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Unit {
    Requests,
    CostMicros,
}

impl Unit {
    fn name(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            Self::CostMicros => "cost_micros",
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ceilings {
    five_hour: Option<u64>,
    weekly: Option<u64>,
    monthly: Option<u64>,
}

#[derive(Clone, Copy)]
enum CeilingUpdate {
    Missing,
    Present(Option<u64>),
}

impl Default for CeilingUpdate {
    fn default() -> Self {
        Self::Missing
    }
}

impl CeilingUpdate {
    fn value(self) -> Option<u64> {
        match self {
            Self::Missing => None,
            Self::Present(value) => value,
        }
    }

    fn present(self) -> bool {
        matches!(self, Self::Present(_))
    }
}

fn deserialize_ceiling_update<'de, D>(deserializer: D) -> Result<CeilingUpdate, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<u64>::deserialize(deserializer).map(CeilingUpdate::Present)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CeilingPatch {
    expected_account_id: String,
    expected_unit: Unit,
    #[serde(default, deserialize_with = "deserialize_ceiling_update")]
    five_hour: CeilingUpdate,
    #[serde(default, deserialize_with = "deserialize_ceiling_update")]
    weekly: CeilingUpdate,
    #[serde(default, deserialize_with = "deserialize_ceiling_update")]
    monthly: CeilingUpdate,
}

impl CeilingPatch {
    fn values(&self) -> [CeilingUpdate; 3] {
        [self.five_hour, self.weekly, self.monthly]
    }
}

impl Ceilings {
    fn values(&self) -> [Option<u64>; 3] {
        [self.five_hour, self.weekly, self.monthly]
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    unit: Unit,
    five_hour: Option<u64>,
    weekly: Option<u64>,
    monthly: Option<u64>,
}

impl Config {
    fn ceilings(&self) -> Ceilings {
        Ceilings {
            five_hour: self.five_hour,
            weekly: self.weekly,
            monthly: self.monthly,
        }
    }
}

fn config(env: &Env) -> Api<Option<Config>> {
    let Some(raw) = value(env, "MODEL_QUOTA_WINDOWS") else {
        return Ok(None);
    };
    let settings: Config = serde_json::from_str(&raw).map_err(|_| CONFIG_ERROR)?;
    if settings
        .ceilings()
        .values()
        .into_iter()
        .flatten()
        .any(|limit| !(1..=MAX_QUOTA).contains(&limit))
    {
        return Err(CONFIG_ERROR);
    }
    Ok(Some(settings))
}

#[derive(Clone, Copy)]
pub(super) struct Window {
    pub name: &'static str,
    pub start: u64,
    pub end: u64,
    pub limit: Option<u64>,
}

pub(super) struct Admission {
    unit: Unit,
    pub windows: [Window; 3],
    hard_limits: [Option<u64>; 3],
}

impl Admission {
    pub fn cost_based(&self) -> bool {
        self.unit == Unit::CostMicros
    }
}

async fn limits(db: &D1Database, account: &str, settings: &Config) -> Api<[Option<u64>; 3]> {
    let soft: Option<Ceilings> = one(
        db,
        "SELECT five_hour AS fiveHour,weekly,monthly FROM model_quota_soft
        WHERE account_id=? AND unit=?",
        &[account.into(), settings.unit.name().into()],
    )
    .await?;
    let soft = soft.unwrap_or_default().values();
    Ok(std::array::from_fn(|index| {
        settings.ceilings().values()[index]
            .map(|hard| soft[index].map_or(hard, |soft| soft.min(hard)))
    }))
}

pub(super) async fn windows(
    db: &D1Database,
    env: &Env,
    account: &str,
    at: u64,
    start: bool,
) -> Api<Option<Admission>> {
    let Some(settings) = config(env)? else {
        return Ok(None);
    };
    let limits = limits(db, account, &settings).await?;
    let anchor: Option<u64> = if limits[0].is_none() {
        None
    } else if start {
        let row: Option<Value> = one(db,"INSERT INTO model_quota_window(account_id,starts_at) VALUES (?,?)
            ON CONFLICT(account_id) DO UPDATE SET starts_at=CASE WHEN starts_at+?<=excluded.starts_at
                THEN excluded.starts_at ELSE starts_at END RETURNING starts_at",
            &[account.into(),ms(at),ms(5*HOUR)]).await?;
        row.and_then(|row| row["starts_at"].as_u64())
    } else {
        let row: Option<Value> = one(
            db,
            "SELECT starts_at FROM model_quota_window WHERE account_id=? AND starts_at+?>?",
            &[account.into(), ms(5 * HOUR), ms(at)],
        )
        .await?;
        row.and_then(|row| row["starts_at"].as_u64())
    };
    let [(week, next_week), (month, next_month)] =
        crate::quota_clock::calendar(at).ok_or(CONFIG_ERROR)?;
    Ok(Some(Admission {
        unit: settings.unit,
        hard_limits: settings.ceilings().values(),
        windows: [
            Window {
                name: "five_hour",
                start: anchor.unwrap_or(at),
                end: anchor.map_or(0, |start| start + 5 * HOUR),
                limit: limits[0],
            },
            Window {
                name: "weekly",
                start: week,
                end: next_week,
                limit: limits[1],
            },
            Window {
                name: "monthly",
                start: month,
                end: next_month,
                limit: limits[2],
            },
        ],
    }))
}

pub(super) async fn status(db: &D1Database, env: &Env, account: &str) -> Api {
    let at = now();
    let Some(policy) = windows(db, env, account, at, false).await? else {
        return json(json!({"accountId":account,"unit":null,"windows":[],"timezone":"UTC"}));
    };
    let used = balances(db, account, &policy).await?;
    let windows = policy
        .windows
        .iter()
        .zip(used)
        .zip(policy.hard_limits)
        .filter_map(|((window, used), hard)| {
            let limit = window.limit?;
            Some(
                json!({"window":window.name,"startAt":(window.end>0).then_some(window.start),
            "resetAt":(window.end>0).then_some(window.end),"limit":limit,"hardLimit":hard,
            "used":used,"remaining":limit.saturating_sub(used)}),
            )
        })
        .collect::<Vec<_>>();
    json(json!({"accountId":account,"unit":policy.unit,"windows":windows,"timezone":"UTC"}))
}

async fn balances(db: &D1Database, account: &str, policy: &Admission) -> Api<[u64; 3]> {
    let [a, b, c] = policy.windows;
    let row: Value = one(
        db,
        "SELECT
        coalesce(sum(CASE WHEN started_ms>=?2 AND started_ms<?3 THEN CASE WHEN ?8 THEN
            coalesce(cost_micros,quota_reserved_micros,0) ELSE 1 END ELSE 0 END),0) AS a,
        coalesce(sum(CASE WHEN started_ms>=?4 AND started_ms<?5 THEN CASE WHEN ?8 THEN
            coalesce(cost_micros,quota_reserved_micros,0) ELSE 1 END ELSE 0 END),0) AS b,
        coalesce(sum(CASE WHEN started_ms>=?6 AND started_ms<?7 THEN CASE WHEN ?8 THEN
            coalesce(cost_micros,quota_reserved_micros,0) ELSE 1 END ELSE 0 END),0) AS c
        FROM model_requests WHERE account_id=?1 AND admitted=1 AND started_ms>=min(?2,?4,?6)",
        &[
            account.into(),
            ms(a.start),
            ms(a.end),
            ms(b.start),
            ms(b.end),
            ms(c.start),
            ms(c.end),
            u32::from(policy.cost_based()).into(),
        ],
    )
    .await?
    .ok_or(CONFIG_ERROR)?;
    Ok(["a", "b", "c"].map(|name| row[name].as_u64().unwrap_or_default()))
}

/// Recheck a deferred quota warning against current limits and balances.
/// No new window or notice record is created by this read-only check.
pub(super) async fn alert_still_active(
    db: &D1Database,
    env: &Env,
    account: &str,
    at: u64,
) -> Api<bool> {
    let Some(policy) = windows(db, env, account, at, false).await? else {
        return Ok(false);
    };
    let used = balances(db, account, &policy).await?;
    Ok(policy.windows.iter().zip(used).any(|(window, used)| {
        window.end > at
            && window
                .limit
                .is_some_and(|limit| used.saturating_mul(100) >= limit.saturating_mul(75))
    }))
}

pub(super) async fn notice(
    db: &D1Database,
    account: &str,
    policy: &Admission,
) -> Api<Option<String>> {
    let mut notices = Vec::new();
    for (window, used) in policy
        .windows
        .iter()
        .zip(balances(db, account, policy).await?)
    {
        let Some(limit) = window.limit else { continue };
        if window.end == 0 {
            continue;
        }
        for percent in [75_u32, 90] {
            if used.saturating_mul(100) < limit.saturating_mul(u64::from(percent)) {
                continue;
            }
            let inserted = one::<Value>(db,
                "INSERT OR IGNORE INTO model_quota_notices(account_id,window,started_ms,percent) VALUES (?,?,?,?) RETURNING percent",
                &[account.into(),window.name.into(),ms(window.start),percent.into()],
            ).await?;
            if inserted.is_some() {
                notices.push(format!("{}-{percent}", window.name));
            }
        }
    }
    Ok((!notices.is_empty()).then(|| notices.join(",")))
}

pub(super) async fn update_soft(
    req: &mut Request,
    db: &D1Database,
    env: &Env,
    account: &str,
) -> Api {
    let settings = config(env)?.ok_or(NOT_FOUND)?;
    let limits: Ceilings = body(req, 1024).await?;
    if limits
        .values()
        .into_iter()
        .zip(settings.ceilings().values())
        .any(|(soft, hard)| {
            soft.is_some_and(|soft| soft == 0 || hard.is_none_or(|hard| soft > hard))
        })
    {
        return Err(INVALID);
    }
    let number = |n: Option<u64>| n.map_or(wasm_bindgen::JsValue::NULL, ms);
    run(
        db,
        "INSERT INTO model_quota_soft VALUES(?,?,?,?,?)
        ON CONFLICT(account_id) DO UPDATE SET unit=excluded.unit,five_hour=excluded.five_hour,
        weekly=excluded.weekly,monthly=excluded.monthly",
        &[
            account.into(),
            settings.unit.name().into(),
            number(limits.five_hour),
            number(limits.weekly),
            number(limits.monthly),
        ],
    )
    .await?;
    status(db, env, account).await
}

pub(super) async fn patch_soft(
    req: &mut Request,
    db: &D1Database,
    env: &Env,
    account: &str,
) -> Api {
    let settings = config(env)?.ok_or(NOT_FOUND)?;
    let update: CeilingPatch = body(req, 1024).await?;
    if update.expected_account_id != account || update.expected_unit != settings.unit {
        return Err(Fault(409, "quota_context_changed"));
    }
    if update
        .values()
        .into_iter()
        .zip(settings.ceilings().values())
        .any(|(soft, hard)| {
            soft.value()
                .is_some_and(|soft| soft == 0 || hard.is_none_or(|hard| soft > hard))
        })
    {
        return Err(INVALID);
    }
    let number = |field: CeilingUpdate| field.value().map_or(wasm_bindgen::JsValue::NULL, ms);
    let present = |field: CeilingUpdate| ms(if field.present() { 1 } else { 0 });
    run(
        db,
        "INSERT INTO model_quota_soft VALUES(?,?,?,?,?)
        ON CONFLICT(account_id) DO UPDATE SET unit=excluded.unit,
        five_hour=CASE WHEN model_quota_soft.unit<>excluded.unit OR ? THEN excluded.five_hour ELSE model_quota_soft.five_hour END,
        weekly=CASE WHEN model_quota_soft.unit<>excluded.unit OR ? THEN excluded.weekly ELSE model_quota_soft.weekly END,
        monthly=CASE WHEN model_quota_soft.unit<>excluded.unit OR ? THEN excluded.monthly ELSE model_quota_soft.monthly END",
        &[
            account.into(),
            settings.unit.name().into(),
            number(update.five_hour),
            number(update.weekly),
            number(update.monthly),
            present(update.five_hour),
            present(update.weekly),
            present(update.monthly),
        ],
    )
    .await?;
    status(db, env, account).await
}
