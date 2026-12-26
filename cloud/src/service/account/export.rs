use super::*;

// Explicit projections exclude raw credentials, session digests, push endpoints,
// wrapped backup keys, upstream endpoints and provider request bodies.
pub(super) async fn route(req: &Request, env: &Env, db: &D1Database, user: &Principal) -> Api {
    let url = req.url()?;
    let section = query(&url, "section").unwrap_or_else(|| "settings".into());
    let offset = query(&url, "offset")
        .map(|raw| raw.parse::<u32>().map_err(|_| INVALID))
        .transpose()?
        .unwrap_or(0);
    let mut key = user.account_id.clone();
    let sql = match section.as_str() {
        "settings" => {
            "SELECT theme,language,setup_hidden,web_search_disabled FROM console_preferences WHERE account_id=?1 LIMIT 100 OFFSET ?2"
        }
        "devices" => {
            "SELECT id,name,os,persistent,enrolled_at,expires_at,revoked_at FROM devices WHERE account_id=?1 ORDER BY id LIMIT 100 OFFSET ?2"
        }
        "usage" => {
            "SELECT id,model,started_ms,status,input_tokens,output_tokens,search_requested,search_uses,search_cost_micros FROM model_requests WHERE account_id=?1 ORDER BY started_ms,id LIMIT 100 OFFSET ?2"
        }
        "security" => {
            "SELECT id,at_ms,kind,object_id FROM account_security_events WHERE account_id=?1 ORDER BY at_ms,id LIMIT 100 OFFSET ?2"
        }
        "conversation" | "tickets" => {
            key = env
                .durable_object("ACCOUNTS")?
                .id_from_name(&user.account_id)?
                .to_string();
            if section == "conversation" {
                "SELECT seq,at,role,text,task_id FROM pm_console_messages WHERE desk=?1 ORDER BY seq LIMIT 100 OFFSET ?2"
            } else {
                "SELECT task_id,updated,project,device,state,objective FROM pm_console_tickets WHERE desk=?1 ORDER BY task_id LIMIT 100 OFFSET ?2"
            }
        }
        _ => return Err(INVALID),
    };
    let rows = stmt(db, sql, &[key.into(), offset.into()])?
        .all()
        .await?
        .results::<Value>()?;
    let rows: Vec<Value> = rows.into_iter().map(redact).collect();
    let next = (rows.len() == 100)
        .then(|| offset.checked_add(100))
        .flatten();
    let mut response = json(json!({"version":1,"section":section,"rows":rows,"nextOffset":next}))?;
    response.headers_mut().set(
        "Content-Disposition",
        &format!("attachment; filename=\"kiana-{section}-{offset}.json\""),
    )?;
    Ok(response)
}

fn redact(mut row: Value) -> Value {
    // These user-controlled fields may include pasted account credentials.
    for field in ["text", "objective", "name"] {
        let Some(text) = row[field].as_str() else {
            continue;
        };
        if text.split_whitespace().any(|word| {
            let word =
                word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '.'));
            word.starts_with("kds1.")
                || word.contains("kiana_sk_v1_")
                || word.starts_with("github_pat_")
                || word.starts_with("ghp_")
                || word.starts_with("sk-")
                || word.contains("/push/")
                || word.contains("/wp/")
        }) {
            row[field] = Value::String("[REDACTED]".into());
        }
    }
    row
}
