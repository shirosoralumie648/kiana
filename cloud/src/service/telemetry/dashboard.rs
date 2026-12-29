use super::*;
use crate::service::{admin, auth::Principal, db::run};
use serde_json::{Value, json};

const DAY_MS: u64 = 86_400_000;
const RETAIN_DAYS: u64 = 90;
const SMALL: u64 = 5;

pub(in crate::service) async fn expire(db: &D1Database) -> Api<()> {
    run(
        db,
        "DELETE FROM product_events WHERE day<?",
        &[ms((now() / DAY_MS).saturating_sub(RETAIN_DAYS - 1))],
    )
    .await?;
    Ok(())
}

pub(in crate::service) async fn read(
    req: &Request,
    env: &worker::Env,
    db: &D1Database,
    user: &Principal,
    origin: &str,
) -> Api {
    admin::authorize(req, env, db, user, origin).await?;
    let today = now() / DAY_MS;
    let url = req.url()?;
    let days = query(&url, "days")
        .map(|raw| raw.parse::<u64>().map_err(|_| INVALID))
        .transpose()?
        .unwrap_or(30);
    if !(1..=RETAIN_DAYS).contains(&days) {
        return Err(INVALID);
    }
    let start = today.saturating_sub(days - 1);
    let totals: Vec<Value> = stmt(
        db,
        "SELECT day,event,samples,total,duration_ms AS durationMs FROM product_daily_totals
        WHERE day>=?1 AND day<=?2 ORDER BY day,event",
        &[ms(start), ms(today)],
    )?
    .all()
    .await?
    .results()?;
    let breakdowns: Vec<Value> = stmt(db, "WITH grouped AS (
        SELECT json_extract(dimension,'$.event') AS event,
          coalesce(json_extract(dimension,'$.release'),'other') AS release,
          CASE json_extract(dimension,'$.event')
          WHEN 'install' THEN json_extract(dimension,'$.os')
          WHEN 'command' THEN json_extract(dimension,'$.command')
          WHEN 'error' THEN json_extract(dimension,'$.category')
          WHEN 'provider' THEN json_extract(dimension,'$.provider')||'/'||json_extract(dimension,'$.protocol')
          WHEN 'crash' THEN coalesce(json_extract(dimension,'$.buildId'),'legacy')||':'||json_extract(dimension,'$.stack')
          ELSE 'all' END AS label,
          sum(samples) AS samples,sum(total) AS total,sum(duration_ms) AS durationMs,min(day) AS firstDay
        FROM product_events WHERE day>=?1 AND day<=?2 GROUP BY event,release,label
    ), masked AS (
        SELECT event,CASE WHEN samples>=?3 THEN release ELSE 'other' END AS release,
          CASE WHEN samples>=?3 THEN label ELSE 'other' END AS label,
          samples,total,durationMs,firstDay FROM grouped)
      SELECT event,release,label,sum(samples) AS samples,sum(total) AS total,
        sum(durationMs) AS durationMs,min(firstDay) AS firstDay,
        CASE WHEN event='crash' AND label<>'other' THEN NOT EXISTS(
          SELECT 1 FROM product_events p WHERE p.day<?1
          AND json_extract(p.dimension,'$.event')='crash'
          AND (coalesce(json_extract(p.dimension,'$.buildId'),'legacy')||':'||json_extract(p.dimension,'$.stack'))=masked.label
        ) ELSE 0 END AS newFingerprint
      FROM masked GROUP BY event,release,label
      HAVING sum(samples)>=?3 ORDER BY event,samples DESC,label LIMIT 1000",
      &[ms(start),ms(today),ms(SMALL)])?.all().await?.results()?;
    let prior: Vec<Value> = stmt(
        db,
        "SELECT event,sum(samples) AS samples FROM product_daily_totals
        WHERE day>=?1 AND day<?2 GROUP BY event",
        &[ms(start.saturating_sub(days)), ms(start)],
    )?
    .all()
    .await?
    .results()?;
    json(
        json!({"timezone":"UTC","fromDay":start,"toDay":today,"retentionDays":RETAIN_DAYS,
        "minimumBreakdownSamples":SMALL,"totals":totals,"breakdowns":breakdowns,"previousTotals":prior}),
    )
}
