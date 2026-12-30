//! Versioned account history. The owning account object serializes all writes.
mod bulk;
mod read;
mod timeline;
pub(super) use timeline::ApprovalDecision;

use super::*;
use crate::service::db::{ms, one, run, stmt};
use kiana_json::stringify_native;
use kiana_pm_core::{Desk, Message, Ticket};
use serde_json::Value;
use worker::D1Database;

const LEGACY: &str = "personal-pm/v1";

fn json_text(value: &impl Serialize) -> String {
    stringify_native(&json!(value))
}

impl Account {
    pub(super) fn history_namespace(&self) -> String {
        self.state.id().to_string()
    }

    pub(super) async fn read_pm_snapshot(&self) -> Api<Desk> {
        let db = self.env.d1("DB")?;
        let desk = self.history_namespace();
        for (table, version) in [
            ("pm_console_snapshots_v4", 4),
            ("pm_console_snapshots_v3", 3),
            ("pm_console_snapshots_v2", 2),
            ("pm_console_snapshots", 1),
        ] {
            let sql = format!("SELECT payload,version FROM {table} WHERE desk=?");
            if let Some(row) = one::<Value>(&db, &sql, &[desk.as_str().into()]).await? {
                if row["version"] != version {
                    return Err(Fault(503, "pm_history_version"));
                }
                let mut snapshot: Desk =
                    serde_json::from_str(row["payload"].as_str().ok_or(INVALID)?)?;
                if version < 3
                    && snapshot.tickets.iter().any(|t| {
                        !t.pending_approvals.is_empty()
                            || !t.uncertain_approvals.is_empty()
                            || !t.approval_receipts.is_empty()
                    })
                {
                    return Err(Fault(503, "pm_history_version"));
                }
                if version < 4 {
                    for ticket in &mut snapshot.tickets {
                        ticket.receipt_received_at = None;
                        ticket.history_excluded = true;
                    }
                }
                return Ok(snapshot);
            }
        }
        let value = self.state.storage().get::<String>(LEGACY).await?;
        let mut snapshot: Desk = value
            .map(|text| serde_json::from_str(&text))
            .transpose()?
            .unwrap_or_default();
        for ticket in &mut snapshot.tickets {
            ticket.receipt_received_at = None;
            ticket.history_excluded = true;
        }
        Ok(snapshot)
    }

    /// Publish the snapshot and its history atomically in a single D1 batch.
    pub(super) async fn write_pm_snapshot(
        &self,
        snapshot: &Desk,
        uncompacted: &Desk,
        expected_revision: u64,
    ) -> Api<()> {
        let db = self.env.d1("DB")?;
        let desk = self.history_namespace();
        let before = self.read_pm_snapshot().await?;
        if before.revision != expected_revision {
            return Err(Fault(409, "pm_state_changed"));
        }
        let initialized = one::<Value>(
            &db,
            "SELECT 1 AS present FROM pm_console_snapshots_v4 WHERE desk=? UNION ALL SELECT 1 FROM pm_console_snapshots_v3 WHERE desk=?1 UNION ALL SELECT 1 FROM pm_console_snapshots_v2 WHERE desk=?1 UNION ALL SELECT 1 FROM pm_console_snapshots WHERE desk=?1 LIMIT 1",
            &[desk.as_str().into()],
        )
        .await?
        .is_some();
        let mut batch = vec![stmt(
            &db,
            "INSERT INTO pm_console_snapshots SELECT ?1,1,?2,?3
             WHERE NOT EXISTS (SELECT 1 FROM pm_console_snapshots_v2 WHERE desk=?1) AND NOT EXISTS (SELECT 1 FROM pm_console_snapshots_v3 WHERE desk=?1) AND NOT EXISTS (SELECT 1 FROM pm_console_snapshots_v4 WHERE desk=?1)
             ON CONFLICT(desk) DO NOTHING",
            &[desk.as_str().into(), ms(before.revision), json_text(&before).into()],
        )?, stmt(
            &db,
            "INSERT INTO pm_console_snapshots_v4 VALUES (?,4,?,?,?)
            ON CONFLICT(desk) DO UPDATE SET version=excluded.version,revision=excluded.revision,payload=excluded.payload,legacy_revision=excluded.legacy_revision",
            &[
                desk.as_str().into(),
                ms(snapshot.revision),
                json_text(snapshot).into(),
                ms(expected_revision),
            ],
        )?];
        if !initialized {
            append_messages(&db, &desk, 0, &before.conversation, &mut batch)?;
            for ticket in &before.tickets {
                batch.push(ticket_row(&db, &desk, ticket)?);
            }
        }
        let remaining = unread_suffix(&before.conversation, &uncompacted.conversation);
        append_messages(&db, &desk, snapshot.revision, remaining, &mut batch)?;
        for ticket in &uncompacted.tickets {
            let old = before.ticket(&ticket.task_id);
            if old.is_some_and(|old| json_text(old) == json_text(ticket)) {
                continue;
            }
            batch.push(ticket_row(&db, &desk, ticket)?);
            timeline::append(&db, &desk, snapshot.revision, old, ticket, &mut batch)?;
        }
        db.batch(batch).await?;
        Ok(())
    }

    pub(super) async fn history_api(&self, mut req: Request) -> Api {
        let path = req.path();
        let _guard = self.pm_lock.lock().await;
        let db = self.env.d1("DB")?;
        let desk = self.history_namespace();
        let visible = self.read_pm_snapshot().await?;
        if one::<Value>(
            &db,
            "SELECT 1 AS present FROM pm_console_snapshots_v4 WHERE desk=? UNION ALL SELECT 1 FROM pm_console_snapshots_v3 WHERE desk=?1 UNION ALL SELECT 1 FROM pm_console_snapshots_v2 WHERE desk=?1 UNION ALL SELECT 1 FROM pm_console_snapshots WHERE desk=?1 LIMIT 1",
            &[desk.as_str().into()],
        )
        .await?
        .is_none()
            && (!visible.conversation.is_empty() || !visible.tickets.is_empty())
        {
            self.write_pm_snapshot(&visible, &visible, visible.revision).await?;
        }
        if path == "/pm/history" {
            return read::history(&db, &desk, &req, visible.revision).await;
        }
        if path == "/pm/history/export" {
            return read::export(&db, &desk, &req).await;
        }
        if path == "/pm/history/clear" {
            let command: Value = body(&mut req, 1024).await?;
            if command.as_object().is_none_or(|obj| obj.len() != 1) || command["confirmed"] != true
            {
                return Err(INVALID);
            }
            let previous_revision = visible.revision;
            let mut next = visible.clone();
            next.revision = next.revision.saturating_add(1);
            next.conversation.clear();
            db.batch(vec![
                stmt(&db,"INSERT INTO pm_console_snapshots SELECT ?1,1,?2,?3
                    WHERE NOT EXISTS (SELECT 1 FROM pm_console_snapshots_v2 WHERE desk=?1) AND NOT EXISTS (SELECT 1 FROM pm_console_snapshots_v3 WHERE desk=?1) AND NOT EXISTS (SELECT 1 FROM pm_console_snapshots_v4 WHERE desk=?1)
                    ON CONFLICT(desk) DO NOTHING",
                    &[desk.as_str().into(),ms(previous_revision),json_text(&visible).into()])?,
                stmt(&db,"DELETE FROM pm_console_messages WHERE desk=?",&[desk.as_str().into()])?,
                stmt(&db,"UPDATE pm_console_plans SET status='stopped',updated=? WHERE desk=? AND status='planning'",
                    &[ms(now()),desk.as_str().into()])?,
                stmt(&db,"INSERT INTO pm_console_snapshots_v4 VALUES (?,4,?,?,?)
                    ON CONFLICT(desk) DO UPDATE SET version=excluded.version,revision=excluded.revision,payload=excluded.payload,legacy_revision=excluded.legacy_revision",
                    &[desk.as_str().into(),ms(next.revision),json_text(&next).into(),ms(previous_revision)])?,
            ]).await?;
            self.changed();
            return json(json!({"cleared":true}));
        }
        if let Some(id) = path.strip_prefix("/pm/tickets/") {
            return read::detail(&db, &desk, id, visible.revision).await;
        }
        Err(NOT_FOUND)
    }

    pub(super) async fn validate_redispatch(&self, id: &str) -> Api<()> {
        if !operation_id(id) {
            return Err(INVALID);
        }
        let row: Option<Value> = one(
            &self.env.d1("DB")?,
            "SELECT state FROM pm_console_tickets WHERE desk=? AND task_id=?",
            &[self.history_namespace().into(), id.into()],
        )
        .await?;
        let state = row
            .as_ref()
            .and_then(|row| row["state"].as_str())
            .ok_or(NOT_FOUND)?;
        if !matches!(state, "failed" | "needs_review" | "cancelled") {
            return Err(Fault(409, "pm_ticket_not_redispatchable"));
        }
        Ok(())
    }

    pub(super) async fn link_redispatch(&self, parent: &str, child: &str) -> Api<()> {
        run(
            &self.env.d1("DB")?,
            "INSERT OR IGNORE INTO pm_console_redispatch SELECT ?,?,?
            WHERE EXISTS(SELECT 1 FROM pm_console_tickets WHERE desk=?1 AND task_id=?3)",
            &[self.history_namespace().into(), parent.into(), child.into()],
        )
        .await?;
        Ok(())
    }

    pub(super) async fn plan_status(&self, id: &str) -> Api<Option<String>> {
        let db = self.env.d1("DB")?;
        let value: Option<Value> = one(
            &db,
            "SELECT status FROM pm_console_plans WHERE desk=? AND request_id=?",
            &[self.history_namespace().into(), id.into()],
        )
        .await?;
        Ok(value.and_then(|row| row["status"].as_str().map(str::to_owned)))
    }

    pub(super) async fn plan_begin(&self, id: &str) -> Api<()> {
        if !operation_id(id) {
            return Err(INVALID);
        }
        let db = self.env.d1("DB")?;
        let desk = self.history_namespace();
        let changed = run(
            &db,
            "INSERT INTO pm_console_plans VALUES (?,?,'planning',?)
            ON CONFLICT(desk,request_id) DO UPDATE SET updated=excluded.updated
            WHERE status='planning' AND updated<?",
            &[
                desk.into(),
                id.into(),
                ms(now()),
                ms(now().saturating_sub(5 * 60_000)),
            ],
        )
        .await?;
        if changed != 1 {
            return Err(Fault(409, "pm_plan_pending_or_stopped"));
        }
        Ok(())
    }

    pub(super) async fn plan_finish(&self, id: &str) -> Api<()> {
        let db = self.env.d1("DB")?;
        run(
            &db,
            "UPDATE pm_console_plans SET status='completed',updated=?
            WHERE desk=? AND request_id=? AND status='planning'",
            &[ms(now()), self.history_namespace().into(), id.into()],
        )
        .await?;
        Ok(())
    }

    pub(super) async fn plan_abandon(&self, mut req: Request) -> Api {
        let body: Value = body(&mut req, 1024).await?;
        let id = body["id"]
            .as_str()
            .filter(|id| operation_id(id))
            .ok_or(INVALID)?;
        let _guard = self.pm_lock.lock().await;
        self.discard_pending_plan(id).await?;
        Ok(Response::empty()?.with_status(204))
    }

    pub(super) async fn discard_pending_plan(&self, id: &str) -> Api<()> {
        run(
            &self.env.d1("DB")?,
            "DELETE FROM pm_console_plans WHERE desk=? AND request_id=? AND status='planning'",
            &[self.history_namespace().into(), id.into()],
        )
        .await?;
        Ok(())
    }

    pub(super) async fn plan_stop(&self, mut req: Request) -> Api {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Plan {
            id: String,
        }
        let Plan { id } = body(&mut req, 1024).await?;
        if !operation_id(&id) {
            return Err(INVALID);
        }
        let _guard = self.pm_lock.lock().await;
        let db = self.env.d1("DB")?;
        let changed = run(
            &db,
            "INSERT INTO pm_console_plans VALUES (?,?,'stopped',?)
            ON CONFLICT(desk,request_id) DO UPDATE SET status='stopped',updated=excluded.updated
            WHERE status='planning'",
            &[
                self.history_namespace().into(),
                id.as_str().into(),
                ms(now()),
            ],
        )
        .await?;
        if changed == 0 && self.plan_status(&id).await?.as_deref() != Some("stopped") {
            return Err(Fault(409, "pm_plan_completed"));
        }
        json(json!({"stopped":true}))
    }
}

fn unread_suffix<'a>(old: &[Message], next: &'a [Message]) -> &'a [Message] {
    let overlap = (0..=old.len().min(next.len()))
        .rev()
        .find(|&count| old[old.len() - count..] == next[..count])
        .unwrap_or_default();
    &next[overlap..]
}

fn append_messages(
    db: &D1Database,
    desk: &str,
    rev: u64,
    messages: &[Message],
    batch: &mut Vec<worker::D1PreparedStatement>,
) -> Api<()> {
    for (index, message) in messages.iter().enumerate() {
        batch.push(stmt(
            db,
            "INSERT OR IGNORE INTO pm_console_messages
            (desk,revision,position,at,role,text,task_id) VALUES(?,?,?,?,?,?,?)",
            &[
                desk.into(),
                ms(rev),
                ms(index as u64),
                ms(message.at),
                message.role.as_str().into(),
                message.text.as_str().into(),
                message
                    .task_id
                    .as_deref()
                    .map_or(wasm_bindgen::JsValue::NULL, Into::into),
            ],
        )?);
    }
    Ok(())
}

fn ticket_row(db: &D1Database, desk: &str, ticket: &Ticket) -> Api<worker::D1PreparedStatement> {
    let nullable = |value: Option<&str>| value.map_or(wasm_bindgen::JsValue::NULL, Into::into);
    let state = json!(ticket.state);
    stmt(db,"INSERT INTO pm_console_tickets VALUES (?,?,?,?,?,?,?,?)
        ON CONFLICT(desk,task_id) DO UPDATE SET updated=excluded.updated,project=excluded.project,
         device=excluded.device,state=excluded.state,objective=excluded.objective,payload=excluded.payload",
        &[desk.into(),ticket.task_id.as_str().into(),ms(ticket.updated_at),nullable(ticket.project.as_deref()),
        nullable(ticket.device.as_deref()),nullable(state.as_str()),ticket.objective.as_str().into(),json_text(ticket).into()])
}

pub(super) fn operation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-. ".contains(&byte) && byte != b' ')
}
