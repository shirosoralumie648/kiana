use super::*;
use crate::catalog::Model;
use std::collections::BTreeMap;

const CONFLICT: Fault = Fault(409, "admin_revision_conflict");
const DEFAULT_SEARCH_MAX_USES: u32 = 5;
const MAX_SEARCH_USES: u32 = 100;
const CONFIG_BODY_BYTES: usize = 512 * 1024;
const MAX_HOSTED_MODELS: usize = 128;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    #[serde(default)]
    models: Option<Vec<String>>,
    #[serde(default)]
    daily_limit: Option<u32>,
    #[serde(default)]
    registration: Registration,
    #[serde(default)]
    allowlist: Vec<String>,
    #[serde(default)]
    web_search: WebSearch,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hosted_models: Vec<Model>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WebSearch {
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    max_uses: Option<u32>,
    #[serde(default)]
    models: BTreeMap<String, ModelSearch>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ModelSearch {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    max_uses: Option<u32>,
}

fn default_true() -> bool {
    true
}

impl WebSearch {
    fn limit_for(&self, model: &Model) -> Option<u32> {
        if !model.search_available() || self.disabled {
            return None;
        }
        if let Some(entry) = self.models.get(&model.id) {
            if !entry.enabled {
                return None;
            }
            return Some(
                entry
                    .max_uses
                    .or(self.max_uses)
                    .unwrap_or(DEFAULT_SEARCH_MAX_USES)
                    .clamp(1, MAX_SEARCH_USES),
            );
        }
        Some(
            self.max_uses
                .unwrap_or(DEFAULT_SEARCH_MAX_USES)
                .clamp(1, MAX_SEARCH_USES),
        )
    }
}

fn valid_web_search(config: &WebSearch, available: &[Model]) -> bool {
    if config
        .max_uses
        .is_some_and(|limit| !(1..=MAX_SEARCH_USES).contains(&limit))
    {
        return false;
    }
    config.models.iter().all(|(id, entry)| {
        if entry
            .max_uses
            .is_some_and(|limit| !(1..=MAX_SEARCH_USES).contains(&limit))
        {
            return false;
        }
        let Some(model) = available.iter().find(|model| &model.id == id) else {
            return false;
        };
        !entry.enabled || model.search_available()
    })
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Registration {
    #[default]
    Open,
    Allowlist,
    Closed,
}

async fn current(db: &D1Database) -> Api<(u64, Config)> {
    let row: Option<Value> = one(
        db,
        "SELECT revision,value FROM admin_revisions ORDER BY revision DESC LIMIT 1",
        &[],
    )
    .await?;
    match row {
        None => Ok((0, Config::default())),
        Some(row) => Ok((
            row["revision"].as_u64().ok_or(INVALID)?,
            serde_json::from_str(row["value"].as_str().ok_or(INVALID)?)?,
        )),
    }
}

pub(in crate::service) async fn active_models(
    db: &D1Database,
    env: &Env,
    origin: &str,
) -> Api<Vec<Model>> {
    let (_, config) = current(db).await?;
    let mut catalog = models::configured(env, origin, &config.hosted_models)?;
    if let Some(ids) = config.models {
        let mut result = Vec::new();
        for id in ids {
            if let Some(index) = catalog.iter().position(|model| model.id == id) {
                result.push(catalog.remove(index));
            }
        }
        return Ok(result);
    }
    Ok(catalog)
}

pub(in crate::service) async fn daily_limit(db: &D1Database, account: &str) -> Api<Option<u32>> {
    let row: Option<Value> = one(
        db,
        "SELECT daily_limit FROM admin_account_controls WHERE account_id=?",
        &[account.into()],
    )
    .await?;
    if let Some(limit) = row
        .and_then(|row| row["daily_limit"].as_u64())
        .and_then(|value| u32::try_from(value).ok())
    {
        return Ok(Some(limit));
    }
    Ok(current(db).await?.1.daily_limit)
}

/// 管理员按模型控制搜索上限；全局停用或该模型停用时返回 None。
pub(in crate::service) async fn web_search_limit(
    db: &D1Database,
    model: &Model,
) -> Api<Option<u32>> {
    let (_, config) = current(db).await?;
    Ok(config.web_search.limit_for(model))
}

pub(in crate::service) async fn admit_registration(db: &D1Database, github: &str) -> Api<bool> {
    let (_, config) = current(db).await?;
    Ok(match config.registration {
        Registration::Open => true,
        Registration::Closed => false,
        Registration::Allowlist => config.allowlist.iter().any(|id| id == github),
    })
}

fn redact_model(value: &mut Value, env: &Env) {
    if let Some(object) = value.as_object_mut() {
        let configured = object
            .get("secret")
            .and_then(Value::as_str)
            .is_some_and(|secret| env.secret(secret).is_ok());
        object.remove("endpoint");
        object.remove("secret");
        object.insert("keyConfigured".into(), json!(configured));
    }
}

/// 管理接口和审计里的托管模型都只留非敏感字段：删 endpoint 和 secret 名，加 keyConfigured。
pub(super) fn redact_config(value: &mut Value, env: &Env) {
    if let Some(hosted) = value.get_mut("hostedModels").and_then(Value::as_array_mut) {
        for item in hosted {
            redact_model(item, env);
        }
    }
}

fn admin_model(model: &Model, env: &Env) -> Value {
    let mut value = json!(model);
    redact_model(&mut value, env);
    value
}

fn admin_config(config: &Config, env: &Env) -> Value {
    let mut value = json!(config);
    if let Some(object) = value.as_object_mut() {
        let hosted = config
            .hosted_models
            .iter()
            .map(|model| admin_model(model, env))
            .collect::<Vec<_>>();
        object.insert("hostedModels".into(), json!(hosted));
    }
    value
}

pub(super) async fn read(db: &D1Database, env: &Env, origin: &str) -> Api {
    let (revision, config) = current(db).await?;
    let hosted: std::collections::BTreeSet<_> = config
        .hosted_models
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    let models = models::configured(env, origin, &config.hosted_models)?
        .into_iter()
        .map(|model| {
            json!({"id":model.id,"name":model.name,"api":model.api,
          "keyConfigured":env.secret(&model.secret).is_ok(),
          "webSearch":model.search_available(),"searchCostPer1000":model.search_price(),
          "hosted":hosted.contains(model.id.as_str())})
        })
        .collect::<Vec<_>>();
    json(json!({"revision":revision,"config":admin_config(&config, env),"availableModels":models}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    revision: u64,
    config: Option<Config>,
}

/// 管理响应不回显托管模型的 endpoint 和 secret 名；原样回传时按 id 补齐。
fn fill_hosted_credentials(raw: &mut Value, previous: &Config) {
    let Some(hosted) = raw
        .get_mut("config")
        .and_then(|config| config.get_mut("hostedModels"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for item in hosted {
        let Some(object) = item.as_object_mut() else {
            continue;
        };
        let id = object.get("id").and_then(Value::as_str).unwrap_or_default();
        let Some(stored) = previous.hosted_models.iter().find(|model| model.id == id) else {
            continue;
        };
        if !object.contains_key("endpoint") {
            object.insert("endpoint".into(), json!(stored.endpoint));
        }
        if !object.contains_key("secret") {
            object.insert("secret".into(), json!(stored.secret));
        }
    }
}

pub(super) async fn write(
    req: &mut Request,
    db: &D1Database,
    env: &Env,
    origin: &str,
    user: &Principal,
    rollback: bool,
) -> Api {
    let mut raw: Value = body(req, CONFIG_BODY_BYTES).await?;
    let (revision, previous) = current(db).await?;
    fill_hosted_credentials(&mut raw, &previous);
    let edit: Edit = serde_json::from_value(raw)?;
    if edit.revision != revision {
        return Err(CONFLICT);
    }
    let config = if rollback {
        if edit.config.is_some() || revision == 0 {
            return Err(INVALID);
        }
        let row: Option<Value> = one(
            db,
            "SELECT value FROM admin_revisions WHERE revision=?",
            &[ms(revision - 1)],
        )
        .await?;
        row.map(|row| serde_json::from_str(row["value"].as_str().unwrap_or("")))
            .transpose()?
            .unwrap_or_default()
    } else {
        edit.config.ok_or(INVALID)?
    };
    if config.hosted_models.len() > MAX_HOSTED_MODELS {
        return Err(Fault(400, "too_many_hosted_models"));
    }
    let available = models::configured(env, origin, &config.hosted_models)?;
    if config.models.as_ref().is_some_and(|ids| {
        ids.len() > 128 || {
            let mut seen = std::collections::BTreeSet::new();
            ids.iter()
                .any(|id| !seen.insert(id) || !available.iter().any(|model| &model.id == id))
        }
    }) || config
        .daily_limit
        .is_some_and(|limit| !(1..=1_000_000).contains(&limit))
        || config.allowlist.len() > 128
        || config
            .allowlist
            .iter()
            .any(|id| github_ids(id).is_none_or(|ids| ids != [id.as_str()]))
        || !valid_web_search(&config.web_search, &available)
    {
        return Err(INVALID);
    }
    let data = kiana_json::stringify_native(&serde_json::json!(config));
    let writes = run(
        db,
        "INSERT OR IGNORE INTO admin_revisions(revision,actor,at,operation,value)
       SELECT ?1+1,?2,?3,?4,?5 WHERE ifnull((SELECT max(revision) FROM admin_revisions),0)=?1",
        &[
            ms(revision),
            user.account_id.as_str().into(),
            ms(now()),
            (if rollback { "rollback" } else { "edit" }).into(),
            data.into(),
        ],
    )
    .await?;
    if writes != 1 {
        return Err(CONFLICT);
    }
    read(db, env, origin).await
}
