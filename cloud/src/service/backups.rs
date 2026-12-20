//! R2 contains opaque chunks, D1 orders a per-account append-only log.
//! Each upload uses a new object name. A losing concurrent writer can
//! discard its object without touching the winning device's ciphertext.
use super::{
    auth::Principal,
    db::{ms, one, run, stmt},
    http::*,
};
use crate::domain::{digest, nonce};
use kiana_protocol::mesh_sync::backup::{
    HEADERS, Head, MAX_CHUNK, MAX_STREAM, OVERHEAD, Part, opaque, valid_object,
};
use serde::Deserialize;
use serde_json::{Value, json};
use worker::{D1Database, Env, Method, Request, Response};

const CONFLICT: Fault = Fault(409, "backup_revision_changed");
const UNAVAILABLE: Fault = Fault(503, "backup_unavailable");
const PAGE: usize = 100;

pub(super) async fn route(req: &mut Request, env: &Env, db: &D1Database, user: &Principal) -> Api {
    let path = req.path();
    if path == "/api/backups" && req.method() == Method::Get {
        let cursor = req
            .url()?
            .query_pairs()
            .find(|(key, _)| key == "after")
            .map(|(_, s)| s.into_owned())
            .unwrap_or_default();
        return listing(db, user, &cursor).await;
    }
    if user.device_id.is_none() {
        return Err(DENIED);
    }
    let (stream, seq) = path
        .strip_prefix("/api/backups/")
        .and_then(|s| s.split_once('/'))
        .ok_or(NOT_FOUND)?;
    let index = seq.parse::<u32>().map_err(|_| INVALID)?;
    if !opaque(stream) || seq != index.to_string() || u64::from(index) >= MAX_STREAM {
        return Err(INVALID);
    }
    match req.method() {
        Method::Get => download(env, db, &user.account_id, stream, index).await,
        Method::Put => {
            let info =
                Part::from_headers(stream, index, |key| req.headers().get(key).ok().flatten())
                    .ok_or(INVALID)?;
            upload(req, env, db, &user.account_id, info).await
        }
        _ => Err(NOT_FOUND),
    }
}

async fn listing(db: &D1Database, user: &Principal, cursor: &str) -> Api {
    if user.device_id.is_none() {
        // No ciphertext, vault ID, project or device information is needed
        // in a browser. A partial first upload must not appear restorable.
        let offset = if cursor.is_empty() {
            0
        } else {
            cursor.parse::<u32>().map_err(|_| INVALID)?
        };
        let mut items=stmt(db,"SELECT MAX(created_ms) AS updatedAt FROM backup_parts
            WHERE account_id=? AND final=1 GROUP BY stream ORDER BY updatedAt DESC,stream LIMIT 101 OFFSET ?",
            &[user.account_id.as_str().into(),offset.into()])?.all().await?.results::<Value>()?;
        let more = items.len() > PAGE;
        items.truncate(PAGE);
        return json(json!({"items":items,"more":more}));
    }
    if !cursor.is_empty() && !opaque(cursor) {
        return Err(INVALID);
    }
    let mut items = stmt(
        db,
        "WITH totals AS (
            SELECT account_id,stream,max(seq) AS last_seq, sum(length) AS bytes,
                coalesce(max(CASE WHEN final=1 THEN seq END)+1,0) AS ready
            FROM backup_parts WHERE account_id=? AND stream>?
            GROUP BY account_id,stream ORDER BY stream LIMIT 101)
        SELECT p.vault,p.stream,p.project,p.tag,p.seq+1 AS parts,t.ready AS committed,
            t.bytes AS length,p.created_ms AS updatedAt
        FROM totals AS t JOIN backup_parts AS p ON p.account_id=t.account_id
        AND p.stream=t.stream AND p.seq=t.last_seq ORDER BY p.stream",
        &[user.account_id.as_str().into(), cursor.into()],
    )?
    .all()
    .await?
    .results::<Head>()?;
    let more = items.len() > PAGE;
    items.truncate(PAGE);
    json(json!({"items":items,"more":more}))
}

async fn upload(req: &mut Request, env: &Env, db: &D1Database, account: &str, info: Part) -> Api {
    if req.headers().get("Content-Type")?.as_deref() != Some("application/octet-stream") {
        return Err(INVALID);
    }
    let sealed = bytes(req, MAX_CHUNK + OVERHEAD).await?;
    if !valid_object(&sealed) {
        return Err(INVALID);
    }
    let len = (sealed.len() - OVERHEAD) as u32;
    let key = format!("v1/{}/{}", digest(account), nonce());
    let objects = env.bucket("BACKUPS")?;
    objects
        .put(&key, sealed)
        .execute()
        .await?
        .ok_or(UNAVAILABLE)?;
    // A device may append only to a known predecessor in the same vault.
    // Use the insert itself as the check to keep two callers from racing.
    let wrote=run(db,"INSERT OR IGNORE INTO backup_parts
        (account_id,vault,project,stream,seq,previous,tag,final,length,object_key,created_ms)
        SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11
        WHERE NOT EXISTS(SELECT 1 FROM backup_parts WHERE account_id=?1 AND vault<>?2)
        AND (?5=0 OR EXISTS(SELECT 1 FROM backup_parts WHERE account_id=?1 AND stream=?4
             AND project=?3 AND seq=?5-1 AND tag=?6))
        AND (SELECT coalesce(sum(length),0) FROM backup_parts WHERE account_id=?1 AND stream=?4)+?9<=?12
        AND (SELECT coalesce(sum(length),0) FROM backup_parts WHERE account_id=?1)+?9<=1073741824",
        &[account.into(),info.vault.into(),info.project.into(),info.stream.into(),info.index.into(),
          info.previous.into(),info.tag.into(),u32::from(info.complete).into(),len.into(),
          key.as_str().into(),ms(now()),ms(MAX_STREAM)]).await?;
    if wrote != 1 {
        objects.delete(&key).await?;
        return Err(CONFLICT);
    }
    Ok(Response::empty()?.with_status(201))
}

#[derive(Deserialize)]
struct Stored {
    object_key: String,
    vault: String,
    project: String,
    previous: String,
    tag: String,
    #[serde(rename = "final")]
    finished: u32,
}

async fn download(env: &Env, db: &D1Database, account: &str, stream: &str, index: u32) -> Api {
    let row: Stored = one(
        db,
        "SELECT object_key,vault,project,previous,tag,final FROM backup_parts
        WHERE account_id=? AND stream=? AND seq=?",
        &[account.into(), stream.into(), index.into()],
    )
    .await?
    .ok_or(NOT_FOUND)?;
    let obj = env
        .bucket("BACKUPS")?
        .get(row.object_key)
        .execute()
        .await?
        .ok_or(UNAVAILABLE)?;
    let data = obj.body().ok_or(UNAVAILABLE)?.bytes().await?;
    if !valid_object(&data) {
        return Err(UNAVAILABLE);
    }
    let info = Part {
        stream: stream.to_owned(),
        index,
        vault: row.vault,
        project: row.project,
        previous: row.previous,
        tag: row.tag,
        complete: row.finished == 1,
    };
    let mut response = Response::from_bytes(data)?;
    for (key, value) in HEADERS.into_iter().zip(info.values()) {
        response.headers_mut().set(key, value)?;
    }
    Ok(response)
}
