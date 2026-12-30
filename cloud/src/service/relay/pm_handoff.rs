//! A deliberate, browser-session-bound transfer of one unsent text draft.
use super::*;
use crate::service::db::{ms, one, run, stmt};
use kiana_pm_core::Store;
use serde_json::Value;

// Both callers hold pm_lock. Only a transfer that has not entered planning
// can be discarded when either browser signs out. Receipts and unresolved
// submissions survive the loss of a browser session for explicit review.
async fn discard_invalid_offers(db: &worker::D1Database, account: &str, at: u64) -> Api<()> {
    run(
        db,
        "DELETE FROM pm_draft_handoffs WHERE account_id=?1 AND (state='revoked' OR (state IN ('offered','claimed') AND (expires_at<=?2 OR NOT EXISTS(SELECT 1 FROM browser_sessions WHERE account_id=?1 AND digest=source AND expires_at>?2) OR NOT EXISTS(SELECT 1 FROM browser_sessions WHERE account_id=?1 AND digest=target AND expires_at>?2))))",
        &[account.into(), ms(at)],
    ).await?;
    Ok(())
}

impl Account {
    pub(super) async fn handoff(&self, mut req: Request, account: &str) -> Api {
        let input: Value = kiana_json::parse_native(&req.text().await?).map_err(|_| INVALID)?;
        let sid = input["session"].as_str().ok_or(INVALID)?;
        let op = input["op"].as_str().ok_or(INVALID)?;
        let db = self.env.d1("DB")?;
        let _guard = self.pm_lock.lock().await;
        let at = now();
        // Expired plaintext is removed even if a sender still needs to resolve
        // an uncertain submission. The request identity remains as a fence.
        run(&db, "UPDATE pm_draft_handoffs SET text='' WHERE account_id=?1 AND expires_at<=?2 AND text<>''", &[account.into(),ms(at)]).await?;
        discard_invalid_offers(&db, account, at).await?;
        match op {
            "list" => {
                let sessions=stmt(&db,"SELECT id,browser,os,last_used_at AS lastUsedAt FROM browser_sessions WHERE account_id=?1 AND digest<>?2 AND expires_at>?3 AND EXISTS(SELECT 1 FROM browser_sessions current_session WHERE current_session.digest=?2 AND current_session.account_id=?1 AND current_session.expires_at>?3) ORDER BY last_used_at DESC LIMIT 100",&[account.into(),sid.into(),ms(at)])?.all().await?.results::<Value>()?;
                let transfers=stmt(&db,"SELECT h.id,h.text,h.created_at AS createdAt,h.expires_at AS expiresAt,h.state,CASE WHEN h.source=?2 THEN 'outgoing' ELSE 'incoming' END AS direction,s.browser,s.os,s.id AS browserId,CASE WHEN s.expires_at>?3 THEN 1 ELSE 0 END AS peerLive FROM pm_draft_handoffs h LEFT JOIN browser_sessions s ON s.digest=CASE WHEN h.source=?2 THEN h.target ELSE h.source END WHERE h.account_id=?1 AND (h.source=?2 OR h.target=?2) AND EXISTS(SELECT 1 FROM browser_sessions current_session WHERE current_session.digest=?2 AND current_session.account_id=?1 AND current_session.expires_at>?3) AND ((h.expires_at>?3 AND h.state IN ('offered','claimed') AND s.account_id=?1 AND s.expires_at>?3) OR h.state IN ('sending','sent')) ORDER BY h.created_at DESC LIMIT 100",&[account.into(),sid.into(),ms(at)])?.all().await?.results::<Value>()?;
                json(json!({"sessions":sessions,"handoffs":transfers}))
            }
            "offer" => {
                let target = input["target"].as_str().ok_or(INVALID)?;
                let text = input["text"].as_str().ok_or(INVALID)?;
                if text.is_empty() || text.len() > 16 * 1024 {
                    return Err(INVALID);
                }
                let target: Option<Value>=one(&db,"SELECT digest FROM browser_sessions WHERE id=?1 AND account_id=?2 AND digest<>?3 AND expires_at>?4",&[target.into(),account.into(),sid.into(),ms(at)]).await?;
                let target = target
                    .and_then(|v| v["digest"].as_str().map(str::to_owned))
                    .ok_or(EXPIRED)?;
                let pending:Option<Value>=one(&db,"SELECT 1 AS present FROM pm_draft_session_submissions WHERE account_id=?1 AND (session=?2 OR session=?3) LIMIT 1",&[account.into(),sid.into(),target.as_str().into()]).await?;
                if pending.is_some() {
                    return Err(Fault(409, "draft_submission_unconfirmed"));
                }
                let active:Option<Value>=one(&db,"SELECT 1 AS present FROM pm_draft_handoffs WHERE account_id=?1 AND (source=?2 OR target=?2 OR source=?3 OR target=?3) AND ((expires_at>?4 AND state IN ('offered','claimed')) OR state IN ('sending','sent')) LIMIT 1",&[account.into(),sid.into(),target.as_str().into(),ms(at)]).await?;
                if active.is_some() {
                    return Err(Fault(409, "draft_handoff_conflict"));
                }
                let id = crate::domain::nonce();
                let expires = at + 30 * 60_000;
                let inserted=run(&db,"INSERT INTO pm_draft_handoffs(id,account_id,source,target,text,created_at,expires_at,state) SELECT ?1,?2,?3,?4,?5,?6,?7,'offered' WHERE EXISTS(SELECT 1 FROM browser_sessions WHERE digest=?3 AND account_id=?2 AND expires_at>?6) AND EXISTS(SELECT 1 FROM browser_sessions WHERE digest=?4 AND account_id=?2 AND expires_at>?6)",&[id.as_str().into(),account.into(),sid.into(),target.as_str().into(),text.into(),ms(at),ms(expires)]).await?;
                if inserted != 1 {
                    return Err(EXPIRED);
                }
                json(json!({"id":id,"expiresAt":expires}))
            }
            "claim" => {
                let id = input["id"].as_str().ok_or(INVALID)?;
                let changed=run(&db,"UPDATE pm_draft_handoffs SET state='claimed' WHERE id=?1 AND account_id=?2 AND target=?3 AND expires_at>?4 AND state IN ('offered','claimed') AND EXISTS(SELECT 1 FROM browser_sessions WHERE digest=source AND account_id=?2 AND expires_at>?4) AND EXISTS(SELECT 1 FROM browser_sessions WHERE digest=target AND account_id=?2 AND expires_at>?4)",&[id.into(),account.into(),sid.into(),ms(at)]).await?;
                if changed != 1 {
                    return Err(EXPIRED);
                }
                json(json!({"claimed":true}))
            }
            "ack_submission" => {
                let request = input["request"].as_str().ok_or(INVALID)?;
                if self.plan_status(request).await?.as_deref() != Some("completed")
                    && !self.load().await?.duplicate(request)
                {
                    return Err(Fault(409, "draft_submission_unconfirmed"));
                }
                run(&db,"DELETE FROM pm_draft_session_submissions WHERE account_id=?1 AND session=?2 AND request_id=?3",&[account.into(),sid.into(),request.into()]).await?;
                json(json!({"acknowledged":true}))
            }
            "resolve_submissions" => {
                let planning: Option<Value> = one(
                    &db,
                    "SELECT 1 AS present FROM pm_draft_session_submissions s JOIN pm_console_plans p ON p.request_id=s.request_id AND p.desk=?3 WHERE s.account_id=?1 AND s.session=?2 AND p.status='planning' LIMIT 1",
                    &[account.into(), sid.into(), self.history_namespace().into()],
                ).await?;
                if planning.is_some() {
                    return Err(Fault(409, "draft_submission_still_planning"));
                }
                run(
                    &db,
                    "DELETE FROM pm_draft_session_submissions WHERE account_id=?1 AND session=?2",
                    &[account.into(), sid.into()],
                )
                .await?;
                json(json!({"resolved":true}))
            }
            "acknowledge" => {
                let id = input["id"].as_str().ok_or(INVALID)?;
                let changed=run(&db,"UPDATE pm_draft_handoffs SET state='revoked',text='' WHERE id=?1 AND account_id=?2 AND state='sent' AND (source=?3 OR (target=?3 AND NOT EXISTS(SELECT 1 FROM browser_sessions WHERE digest=source AND account_id=?2 AND expires_at>?4)))",&[id.into(),account.into(),sid.into(),ms(at)]).await?;
                if changed != 1 {
                    return Err(Fault(409, "draft_handoff_not_confirmed"));
                }
                json(json!({"acknowledged":true}))
            }
            "abandon" => {
                let id = input["id"].as_str().ok_or(INVALID)?;
                let row:Option<Value>=one(&db,"SELECT request_id FROM pm_draft_handoffs WHERE id=?1 AND account_id=?2 AND state='sending' AND (source=?3 OR target=?3)",&[id.into(),account.into(),sid.into()]).await?;
                let request = row
                    .as_ref()
                    .and_then(|r| r["request_id"].as_str())
                    .ok_or(EXPIRED)?;
                if self.plan_status(request).await?.as_deref() == Some("completed")
                    || self.load().await?.duplicate(request)
                {
                    // The desk committed, but writing the receipt failed. Never
                    // stop or replay that request. Show the receipt for review.
                    run(&db,"UPDATE pm_draft_handoffs SET state='sent',text='' WHERE id=?1 AND account_id=?2 AND state='sending' AND (source=?3 OR target=?3)",&[id.into(),account.into(),sid.into()]).await?;
                    return json(json!({"sent":true}));
                }
                // Stop under the same lock as pm_request. A late model result
                // observes stopped and cannot be applied to the desk.
                let changed=run(&db,"INSERT INTO pm_console_plans VALUES (?1,?2,'stopped',?3) ON CONFLICT(desk,request_id) DO UPDATE SET status='stopped',updated=excluded.updated WHERE status='planning'",&[self.history_namespace().as_str().into(),request.into(),ms(at)]).await?;
                if changed == 0 && self.plan_status(request).await?.as_deref() != Some("stopped") {
                    return Err(Fault(409, "draft_handoff_still_pending"));
                }
                run(&db,"UPDATE pm_draft_handoffs SET state='revoked',text='' WHERE id=?1 AND account_id=?2 AND state='sending' AND (source=?3 OR target=?3)",&[id.into(),account.into(),sid.into()]).await?;
                json(json!({"abandoned":true}))
            }
            "revoke" => {
                let id = input["id"].as_str().ok_or(INVALID)?;
                let changed=run(&db,"UPDATE pm_draft_handoffs SET state='revoked',text='' WHERE id=?1 AND account_id=?2 AND (source=?3 OR target=?3) AND state IN ('offered','claimed')",&[id.into(),account.into(),sid.into()]).await?;
                if changed != 1 {
                    return Err(Fault(409, "draft_handoff_not_revocable"));
                }
                json(json!({"revoked":true}))
            }
            _ => Err(INVALID),
        }
    }

    // Called while pm_lock is held and before any model is invoked. The
    // browser session is injected by the public Worker, never by a caller.
    pub(super) async fn handoff_before_plan(
        &self,
        account: &str,
        sid: &str,
        transfer: Option<&str>,
        request: &str,
    ) -> Api<()> {
        let db = self.env.d1("DB")?;
        let at = now();
        discard_invalid_offers(&db, account, at).await?;
        if let Some(id) = transfer {
            let changed=run(&db,"UPDATE pm_draft_handoffs SET state=CASE WHEN state='sent' THEN 'sent' ELSE 'sending' END,request_id=?4,text='' WHERE id=?1 AND account_id=?2 AND target=?3 AND ((state='claimed' AND expires_at>?5) OR (state IN ('sending','sent') AND request_id=?4)) AND EXISTS(SELECT 1 FROM browser_sessions WHERE digest=source AND account_id=?2 AND expires_at>?5) AND EXISTS(SELECT 1 FROM browser_sessions WHERE digest=target AND account_id=?2 AND expires_at>?5)",&[id.into(),account.into(),sid.into(),request.into(),ms(at)]).await?;
            if changed != 1 {
                return Err(Fault(409, "draft_handoff_expired_or_changed"));
            }
        } else {
            let active:Option<Value>=one(&db,"SELECT 1 AS present FROM pm_draft_handoffs WHERE account_id=?1 AND (source=?2 OR target=?2) AND ((expires_at>?3 AND state IN ('offered','claimed')) OR state='sending' OR (source=?2 AND state='sent')) LIMIT 1",&[account.into(),sid.into(),ms(at)]).await?;
            if active.is_some() {
                return Err(Fault(409, "draft_handoff_requires_review"));
            }
        }
        run(&db,"INSERT OR IGNORE INTO pm_draft_session_submissions(account_id,session,request_id) VALUES (?1,?2,?3)",&[account.into(),sid.into(),request.into()]).await?;
        Ok(())
    }
}
