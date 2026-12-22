//! Aggregate anonymous counts, never the HTTP body or account identity.
mod dashboard;
pub(super) use dashboard::{expire, read};

use super::db::{ms, rate, stmt};
use super::http::*;
use kiana_telemetry::product_events::{ProductBatch, ProductEvent};
use worker::{D1Database, Request, Response};

pub async fn collect(req: &mut Request, db: &D1Database) -> Api {
    if req.headers().has("Authorization")? || req.headers().has("Cookie")? {
        return Err(INVALID);
    }
    let batch: ProductBatch = body(req, 32 * 1024).await?;
    batch.validate().map_err(|_| INVALID)?;
    rate(db, "product", 10_000).await?;
    let day = now() / 86_400_000;
    let release = batch.release_bucket().to_owned();
    let mut statements = vec![];
    for event in batch.events {
        let (count, duration) = match &event {
            ProductEvent::FirstTurn { duration_ms } => (1, *duration_ms),
            ProductEvent::Session { duration_ms, turns } => (*turns, *duration_ms),
            ProductEvent::Command { count, .. } | ProductEvent::Tool { count } => (*count, 0),
            _ => (1, 0),
        };
        let mut dimension = serde_json::to_value(event)?;
        if let Some(fields) = dimension.as_object_mut() {
            if batch.version == kiana_telemetry::product_events::RELEASE_SCHEMA_VERSION {
                fields.insert("release".to_owned(), release.as_str().into());
            }
            for key in ["count", "durationMs", "turns"] {
                fields.remove(key);
            }
        }
        statements.push(stmt(db,"INSERT INTO product_events(day,dimension,samples,total,duration_ms)
            VALUES(?,?,1,?,?) ON CONFLICT(day,dimension) DO UPDATE SET
            samples=samples+1,total=total+excluded.total,duration_ms=duration_ms+excluded.duration_ms",
            &[ms(day),kiana_json::js_object::stringify(&dimension).into(),count.into(),duration.into()])?);
    }
    db.batch(statements).await?;
    Ok(Response::empty()?.with_status(204))
}
