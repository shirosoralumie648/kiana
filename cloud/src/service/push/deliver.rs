use super::*;
use wasm_bindgen::JsValue;

#[derive(Deserialize)]
pub(crate) struct Target {
    pub(super) session_digest: String,
    pub(super) endpoint: String,
    #[serde(default)]
    pub(super) trusted: i64,
}

const SUCCESS_LEGACY: &str =
    "UPDATE pm_push SET last_delivered_at=?, failure_count=0 WHERE session_digest=? AND endpoint=?";
const SUCCESS_DEVICE: &str = "UPDATE pm_push_device SET last_delivered_at=?, failure_count=0 WHERE session_digest=? AND endpoint=?";
const DELETE_LEGACY: &str = "DELETE FROM pm_push WHERE session_digest=? AND endpoint=?";
const DELETE_DEVICE: &str = "DELETE FROM pm_push_device WHERE session_digest=? AND endpoint=?";
const FAILURE_LEGACY: &str = "UPDATE pm_push SET last_failure_at=?, failure_count=failure_count+1 WHERE session_digest=? AND endpoint=?";
const FAILURE_DEVICE: &str = "UPDATE pm_push_device SET last_failure_at=?, failure_count=failure_count+1 WHERE session_digest=? AND endpoint=?";
const ALERT_LEGACY: &str = "INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
    SELECT b.account_id,?,'push_failing','browser' FROM pm_push p
    JOIN browser_sessions b ON b.digest=p.session_digest
    WHERE p.session_digest=? AND p.endpoint=? AND p.failure_count=3";
const ALERT_DEVICE: &str = "INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
    SELECT account_id,?,'push_failing',id FROM pm_push_device
    WHERE session_digest=? AND endpoint=? AND failure_count=3";

pub(super) async fn send_ref(db: &D1Database, keys: &Keys, targets: Vec<Target>) {
    futures::future::join_all(targets.into_iter().map(|target| async move {
        // A pause can start after a producer claimed this target. Leave its
        // durable ready/lease state intact so the alarm can retry on resume.
        let table = if target.trusted != 0 { "pm_push_device" } else { "pm_push" };
        let sql = format!("SELECT 1 AS allowed FROM {table} WHERE session_digest=? AND endpoint=? AND expires_at>? AND pause_until<=?");
        let args = [target.session_digest.as_str().into(), target.endpoint.as_str().into(), ms(now()), ms(now())];
        if !matches!(one::<Value>(db, &sql, &args).await, Ok(Some(_))) { return; }
        let delivery = wake(&target.endpoint, &keys.secret, &keys.public, &keys.subject).await;
        crate::service::ops::dependency(
            crate::service::ops::Dependency::Push,
            delivery
                .as_ref()
                .is_ok_and(|status| (200..300).contains(status)),
        );
        let trusted = target.trusted != 0;
        let args: Vec<JsValue> = vec![
            target.session_digest.as_str().into(),
            target.endpoint.as_str().into(),
        ];
        match delivery {
            Ok(status) if (200..300).contains(&status) => {
                let sql = if trusted {
                    SUCCESS_DEVICE
                } else {
                    SUCCESS_LEGACY
                };
                let mut bind = vec![ms(now())];
                bind.extend(args);
                let _ = run(db, sql, &bind).await;
            }
            Ok(404 | 410) => {
                let sql = if trusted {
                    DELETE_DEVICE
                } else {
                    DELETE_LEGACY
                };
                let _ = run(db, sql, &args).await;
            }
            _ => {
                let at = ms(now());
                let sql = if trusted {
                    FAILURE_DEVICE
                } else {
                    FAILURE_LEGACY
                };
                let mut bind = vec![at.clone()];
                bind.extend(args.iter().cloned());
                let _ = run(db, sql, &bind).await;
                let alert = if trusted { ALERT_DEVICE } else { ALERT_LEGACY };
                let mut bind = vec![at];
                bind.extend(args);
                let _ = run(db, alert, &bind).await;
            }
        }
    }))
    .await;
}

pub(super) fn deliver(
    state: &worker::State,
    env: &Env,
    db: D1Database,
    keys: Keys,
    targets: Vec<Target>,
) {
    let safe = targets
        .into_iter()
        .filter(|target| endpoint(&target.endpoint, env).is_ok())
        .collect::<Vec<_>>();
    if !safe.is_empty() {
        state.wait_until(async move {
            send_ref(&db, &keys, safe).await;
        });
    }
}
