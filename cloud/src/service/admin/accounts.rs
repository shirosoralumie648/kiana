use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    account_id: String,
    revision: u64,
    disabled: bool,
    daily_limit: Option<u32>,
}

pub(super) async fn list(db: &D1Database) -> Api {
    let accounts: Vec<Value> = stmt(db, "SELECT a.id,a.github_id AS githubId,a.created_at AS createdAt,
        coalesce(c.disabled,0) AS disabled,c.daily_limit AS dailyLimit,
        (SELECT max(event_id) FROM admin_account_audit h WHERE h.account_id=a.id) AS revision,
        (SELECT max(started_ms) FROM model_requests r WHERE r.account_id=a.id) AS lastModelActivity,
        (SELECT count(*) FROM model_requests r WHERE r.account_id=a.id AND admitted=1) AS requests,
        (SELECT sum(cost_micros) FROM model_requests r WHERE r.account_id=a.id AND admitted=1) AS costMicros
        FROM accounts a LEFT JOIN admin_account_controls c ON c.account_id=a.id
        ORDER BY requests DESC,a.id LIMIT 100", &[])?.all().await?.results()?;
    let models: Vec<Value> = stmt(
        db,
        "SELECT model,count(*) AS requests,sum(cost_micros) AS costMicros
        FROM model_requests WHERE admitted=1 GROUP BY model ORDER BY requests DESC,model LIMIT 128",
        &[],
    )?
    .all()
    .await?
    .results()?;
    json(json!({"accounts":accounts,"models":models}))
}

pub(super) async fn save(req: &mut Request, env: &Env, db: &D1Database, user: &Principal) -> Api {
    let change: Change = body(req, 2048).await?;
    if change.account_id == user.account_id && change.disabled
        || uuid::Uuid::parse_str(&change.account_id).is_err()
        || change
            .daily_limit
            .is_some_and(|value| !(1..=1_000_000).contains(&value))
    {
        return Err(INVALID);
    }
    let mut live = Vec::new();
    if change.disabled {
        live = stmt(db, "SELECT id AS value, 'device' AS kind FROM devices WHERE account_id=?1 AND revoked_at IS NULL
            UNION ALL SELECT digest,'browser' FROM browser_sessions WHERE account_id=?1",
            &[change.account_id.as_str().into()])?.all().await?.results::<Value>()?;
    }
    let after = json!({"disabled":change.disabled,"dailyLimit":change.daily_limit});
    let recorded = run(db, "INSERT INTO admin_account_audit(actor,at,account_id,before_value,after_value)
        SELECT ?1,?2,?3,json_object('disabled',coalesce(c.disabled,0),'dailyLimit',c.daily_limit),?4
        FROM accounts a LEFT JOIN admin_account_controls c ON c.account_id=a.id
        WHERE a.id=?3 AND coalesce((SELECT max(event_id) FROM admin_account_audit WHERE account_id=?3),0)=?5",
        &[user.account_id.as_str().into(),ms(now()),change.account_id.as_str().into(),
          kiana_json::stringify_native(&after).into(),ms(change.revision)]).await?;
    if recorded == 0 {
        return Err(Fault(409, "admin_revision_conflict"));
    }
    if change.disabled {
        let target = Principal {
            account_id: change.account_id,
            device_id: None,
            expires_at: now(),
            persistent: 1,
        };
        for row in live {
            if let Some(value) = row["value"].as_str() {
                let result = if row["kind"] == "device" {
                    super::super::relay::internal(env, &target, &format!("/revoke/{value}"), None)
                        .await
                } else {
                    super::super::relay::internal(env, &target, "/pm/logout", Some(value.into()))
                        .await
                };
                if result.is_err() {
                    worker::console_warn!("account disable could not notify a relay");
                }
            }
        }
    }
    json(json!({"ok":true}))
}

pub(super) async fn audit(req: &Request, env: &Env, db: &D1Database) -> Api {
    let url = req.url()?;
    let kind = query(&url, "kind").unwrap_or_else(|| "all".into());
    if !matches!(kind.as_str(), "all" | "config" | "accounts") {
        return Err(INVALID);
    }
    let before = query(&url, "before")
        .map(|value| value.parse::<u64>().map_err(|_| INVALID))
        .transpose()?
        .unwrap_or_else(|| now().saturating_add(1));
    let mut rows: Vec<Value> = stmt(db, "SELECT * FROM (
      SELECT actor,at,operation,'config' AS kind,revision AS recordId,
          NULL AS target,(SELECT prior.value FROM admin_revisions prior WHERE prior.revision=r.revision-1) AS beforeValue,
          value AS afterValue FROM admin_revisions r WHERE ?1 IN('config','all')
      UNION ALL
      SELECT actor,at,'edit','accounts',event_id,account_id,before_value,after_value
          FROM admin_account_audit WHERE ?1 IN('accounts','all'))
      WHERE at<?2 ORDER BY at DESC,kind,recordId DESC LIMIT 100",
      &[kind.into(),ms(before)])?.all().await?.results()?;
    for row in &mut rows {
        if row["kind"] != "config" {
            continue;
        }
        for field in ["beforeValue", "afterValue"] {
            let Some(text) = row[field].as_str().map(str::to_owned) else {
                continue;
            };
            let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            settings::redact_config(&mut value, env);
            row[field] = Value::String(kiana_json::stringify_native(&value));
        }
    }
    json(json!({"events":rows}))
}
