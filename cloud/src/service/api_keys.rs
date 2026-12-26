//! Dedicated script credentials never establish a device or browser session.
//! Admission re-checks the grant and its caps in the request insertion statement.
use super::{
    auth::{self, Principal},
    console_data,
    db::{ms, one, stmt},
    http::*,
};
use crate::domain::{digest, nonce, safe_label, valid_id};
use serde::Deserialize;
use serde_json::{Value, json};
use wasm_bindgen::JsValue;
use worker::{D1Database, Env, Method, Request};

const PREFIX: &str = "kiana_sk_v1_";
const DAY: u64 = 86_400_000;
const MAX_OVERLAP: u64 = 7 * DAY;
const CONFLICT: Fault = Fault(409, "api_key_conflict");

#[derive(Deserialize)]
pub(super) struct Grant {
    pub id: String,
    pub account: String,
    pub usage_read: i32,
    pub allow_web_search: i32,
}

/// Inspect all supported SDK headers before public pairing or cookie fallback.
/// Ambiguous credentials never let the cookie supply broader permissions.
pub(super) async fn lookup(req: &Request, db: &D1Database) -> Api<Option<Grant>> {
    let headers = req.headers();
    let auth = headers.get("Authorization")?;
    let anthropic = headers.get("x-api-key")?;
    let google = headers.get("x-goog-api-key")?;
    let supplied = [auth.as_deref(), anthropic.as_deref(), google.as_deref()];
    if !supplied.iter().flatten().any(|v| v.contains(PREFIX)) {
        return Ok(None);
    }
    if supplied.iter().flatten().count() != 1 {
        return Err(UNAUTHORIZED);
    }
    let raw = match auth.as_deref() {
        Some(auth) => auth.strip_prefix("Bearer ").ok_or(UNAUTHORIZED)?,
        None => anthropic
            .as_deref()
            .or(google.as_deref())
            .ok_or(UNAUTHORIZED)?,
    };
    if !raw.starts_with(PREFIX) || raw.len() != PREFIX.len() + 43 {
        return Err(UNAUTHORIZED);
    }
    let grant = one::<Grant>(db,
        "SELECT id,account_id AS account,usage_read,allow_web_search FROM account_api_keys k
        WHERE token_digest=?1 AND disabled_at IS NULL AND expires_at>?2
        AND NOT EXISTS(SELECT 1 FROM admin_account_controls WHERE account_id=k.account_id AND disabled=1)
        AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=k.account_id AND started_at IS NOT NULL)",
        &[digest(raw).into(),ms(now())]).await?.ok_or(UNAUTHORIZED)?;
    Ok(Some(grant))
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Change {
    Create {
        name: String,
        expires_at: u64,
        daily_limit: Option<u32>,
        #[serde(default)]
        models: Vec<String>,
        #[serde(default)]
        usage_read: bool,
        #[serde(default)]
        allow_web_search: bool,
    },
    Rotate {
        id: String,
        overlap_ms: u64,
        expires_at: Option<u64>,
    },
    Disable {
        id: String,
    },
    Delete {
        id: String,
    },
}

pub(super) async fn manage(
    req: &mut Request,
    db: &D1Database,
    env: &Env,
    user: &Principal,
    origin: &str,
) -> Api {
    console_data::authorize(req, user, origin)?;
    let account = user.account_id.as_str();
    if req.headers().get("X-Kiana-Account")?.as_deref() != Some(account) {
        return Err(DENIED);
    }
    if req.method() == Method::Get {
        return list(db, account).await;
    }
    if req.method() != Method::Post {
        return Err(NOT_FOUND);
    }
    auth::require_recent(req, db, user).await?;
    let at = now();
    let change = body::<Change>(req, 8192).await?;
    let valid_expiry = |v| v > at && v <= at + 366 * DAY;
    let id = uuid::Uuid::new_v4().to_string();
    let raw = format!("{PREFIX}{}", nonce());
    let mut args = vec![
        account.into(),
        id.as_str().into(),
        digest(&raw).into(),
        raw[..PREFIX.len() + 6].into(),
        ms(at),
    ];
    let sql = match change {
        Change::Create {
            name,
            expires_at,
            daily_limit,
            mut models,
            usage_read,
            allow_web_search,
        } => {
            if !safe_label(&name, 64)
                || name.contains(PREFIX)
                || !valid_expiry(expires_at)
                || daily_limit == Some(0)
                || models.len() > 64
            {
                return Err(INVALID);
            }
            models.sort();
            models.dedup();
            if !models.is_empty() {
                let catalog = super::admin::active_models(db, env, origin).await?;
                if models
                    .iter()
                    .any(|m| !catalog.iter().any(|row| &row.id == m))
                {
                    return Err(INVALID);
                }
            }
            args.extend([
                name.into(),
                ms(expires_at),
                daily_limit.map_or(JsValue::NULL, Into::into),
                kiana_json::stringify_native(&json!(models)).into(),
                u32::from(usage_read).into(),
                u32::from(allow_web_search).into(),
            ]);
            "INSERT INTO account_api_keys(account_id,id,token_digest,prefix,created_at,name,expires_at,daily_limit,models,usage_read,allow_web_search)
             SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11
             WHERE (SELECT count(*) FROM account_api_keys WHERE account_id=?1)<100
             AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=?1 AND started_at IS NOT NULL)
             AND NOT EXISTS(SELECT 1 FROM admin_account_controls WHERE account_id=?1 AND disabled=1)
             RETURNING id"
        }
        Change::Rotate {
            id: old,
            overlap_ms,
            expires_at,
        } => {
            if !valid_id(&old)
                || overlap_ms > MAX_OVERLAP
                || expires_at.is_some_and(|v| !valid_expiry(v) || v <= at + overlap_ms)
            {
                return Err(INVALID);
            }
            args.extend([
                old.into(),
                ms(at + overlap_ms),
                expires_at.map_or(JsValue::NULL, ms),
            ]);
            "INSERT INTO account_api_keys(account_id,id,token_digest,prefix,created_at,name,expires_at,daily_limit,models,usage_read,allow_web_search,predecessor,previous_until)
             SELECT account_id,?2,?3,?4,?5,name,coalesce(?8,expires_at),daily_limit,models,usage_read,allow_web_search,id,?7
             FROM account_api_keys WHERE account_id=?1 AND id=?6 AND successor IS NULL AND disabled_at IS NULL AND expires_at>?5
             AND (SELECT count(*) FROM account_api_keys WHERE account_id=?1)<100
             AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=?1 AND started_at IS NOT NULL)
             AND NOT EXISTS(SELECT 1 FROM admin_account_controls WHERE account_id=?1 AND disabled=1)
             RETURNING id"
        }
        Change::Disable { ref id } | Change::Delete { ref id } => {
            if !valid_id(id) {
                return Err(INVALID);
            }
            let mut params = vec![account.into(), id.as_str().into()];
            let query = if matches!(change, Change::Disable { .. }) {
                params.push(ms(at));
                "UPDATE account_api_keys SET disabled_at=coalesce(disabled_at,?3) WHERE account_id=?1 AND id=?2 RETURNING id"
            } else {
                "DELETE FROM account_api_keys WHERE account_id=?1 AND id=?2 RETURNING id"
            };
            one::<Value>(db, query, &params).await?.ok_or(NOT_FOUND)?;
            return json(json!({"id":id}));
        }
    };
    one::<Value>(db, sql, &args).await?.ok_or(CONFLICT)?;
    json(json!({"id":id,"key":raw}))
}

async fn list(db: &D1Database, account: &str) -> Api {
    let at = now();
    let month = crate::quota_clock::calendar(at).ok_or(INVALID)?[1].0;
    let mut keys = stmt(
        db,
        "SELECT k.id,k.name,k.prefix,k.models,k.created_at AS createdAt,k.expires_at AS expiresAt,
            k.disabled_at AS disabledAt,k.last_used_at AS lastUsedAt,k.daily_limit AS dailyLimit,
            k.usage_read AS usageRead,k.allow_web_search AS allowWebSearch,k.predecessor,k.successor,
            count(r.id) AS month,coalesce(sum(r.started_ms>=?3),0) AS today
         FROM account_api_keys k LEFT JOIN model_requests r ON r.account_id=k.account_id
            AND r.api_key_id=k.id AND r.admitted=1 AND r.started_ms>=?2
         WHERE k.account_id=?1 GROUP BY k.id ORDER BY k.created_at DESC,k.id LIMIT 100",
        &[account.into(), ms(month), ms(at / DAY * DAY)],
    )?
    .all()
    .await?
    .results::<Value>()?;
    for key in &mut keys {
        key["models"] = serde_json::from_str(key["models"].as_str().ok_or(INVALID)?)?;
    }
    json(json!({"keys":keys,"now":at}))
}
