//! Account-owned, one-shot reminders. A reminder never grants permission.
use super::*;
use crate::service::db::{ms, one, run, stmt};
use serde_json::Value;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Command {
    List,
    Set {
        task_id: String,
        request_id: String,
        instance_id: String,
        due_at: u64,
        revision: Option<String>,
    },
    Delete {
        task_id: String,
        request_id: String,
        instance_id: String,
        revision: String,
    },
    Validate {
        task_id: String,
        request_id: String,
        instance_id: String,
        revision: String,
        claim_id: String,
    },
    Release {
        task_id: String,
        request_id: String,
        instance_id: String,
        revision: String,
        claim_id: String,
    },
    Ack {
        task_id: String,
        request_id: String,
        instance_id: String,
        revision: String,
        claim_id: String,
    },
    Start {
        task_id: String,
        request_id: String,
        instance_id: String,
        revision: String,
    },
    Claim {
        task_id: String,
        request_id: String,
        instance_id: String,
        revision: String,
        probe_id: String,
    },
}

fn approval_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

impl Account {
    pub(super) async fn reminders(&self, mut req: Request) -> Api {
        let command: Command = body(&mut req, 4096).await?;
        let db = self.env.d1("DB")?;
        let desk = self.state.id().to_string();
        if matches!(command, Command::List) {
            let _guard = self.pm_lock.lock().await;
            run(
                &db,
                "DELETE FROM pm_approval_reminders WHERE desk=? AND expires_at<=?",
                &[desk.as_str().into(), ms(now())],
            )
            .await?;
            let rows: Vec<Value> = stmt(&db, "SELECT task_id AS taskId,request_id AS requestId,instance_id AS instanceId,due_at AS dueAt,expires_at AS expiresAt,revision FROM pm_approval_reminders WHERE desk=? ORDER BY due_at LIMIT 256", &[desk.as_str().into()])?.all().await?.results()?;
            return json(json!({"reminders":rows}));
        }
        let (task, request, instance) = match &command {
            Command::Set {
                task_id,
                request_id,
                instance_id,
                ..
            }
            | Command::Delete {
                task_id,
                request_id,
                instance_id,
                ..
            }
            | Command::Validate {
                task_id,
                request_id,
                instance_id,
                ..
            }
            | Command::Release {
                task_id,
                request_id,
                instance_id,
                ..
            }
            | Command::Ack {
                task_id,
                request_id,
                instance_id,
                ..
            }
            | Command::Start {
                task_id,
                request_id,
                instance_id,
                ..
            }
            | Command::Claim {
                task_id,
                request_id,
                instance_id,
                ..
            } => (task_id, request_id, instance_id),
            Command::List => unreachable!(),
        };
        if !approval_id(task) || !approval_id(request) || !approval_id(instance) {
            return Err(INVALID);
        }
        match &command {
            Command::Set {
                due_at, revision, ..
            } => {
                let _guard = self.pm_lock.lock().await;
                let snapshot = self.read_pm_snapshot().await?;
                let ticket = snapshot
                    .tickets
                    .iter()
                    .find(|t| t.task_id == *task)
                    .ok_or(Fault(409, "approval_changed"))?;
                if ticket
                    .pending_approvals
                    .iter()
                    .any(|p| p.request_id == *request)
                    || ticket.uncertain_approvals.contains(request)
                {
                    return Err(Fault(409, "approval_changed"));
                }
                let card = ticket
                    .approvals
                    .iter()
                    .find(|c| {
                        c.request_id == *request && c.instance_id.as_deref() == Some(instance)
                    })
                    .ok_or(Fault(409, "approval_changed"))?;
                if *due_at <= now() || *due_at >= card.expires_at {
                    return Err(Fault(400, "reminder_time"));
                }
                let expected = revision.as_deref().unwrap_or("");
                let n = run(&db, "INSERT INTO pm_approval_reminders (desk,task_id,request_id,instance_id,due_at,expires_at,revision) SELECT ?1,?2,?3,?4,?5,?6,lower(hex(randomblob(16))) WHERE ?7='' OR EXISTS(SELECT 1 FROM pm_approval_reminders WHERE desk=?1 AND task_id=?2 AND request_id=?3 AND instance_id=?4 AND revision=?7) ON CONFLICT(desk,task_id,request_id,instance_id) DO UPDATE SET due_at=excluded.due_at,expires_at=excluded.expires_at,revision=excluded.revision,claim_id=NULL,claim_until=NULL WHERE pm_approval_reminders.revision=?7 AND (pm_approval_reminders.claim_until IS NULL OR pm_approval_reminders.claim_until<=?8)", &[desk.as_str().into(), task.as_str().into(), request.as_str().into(), instance.as_str().into(), ms(*due_at), ms(card.expires_at), expected.into(), ms(now())]).await?;
                if n != 1 {
                    return Err(Fault(409, "reminder_changed"));
                }
                json(json!({"ok":true}))
            }
            Command::Delete { revision, .. } => {
                let _guard = self.pm_lock.lock().await;
                let n = run(&db, "DELETE FROM pm_approval_reminders WHERE desk=? AND task_id=? AND request_id=? AND instance_id=? AND revision=? AND (claim_until IS NULL OR claim_until<=?)", &[desk.as_str().into(), task.as_str().into(), request.as_str().into(), instance.as_str().into(), revision.as_str().into(), ms(now())]).await?;
                if n != 1 {
                    return Err(Fault(409, "reminder_changed"));
                }
                json(json!({"ok":true}))
            }
            Command::Validate {
                revision, claim_id, ..
            } => {
                let _guard = self.pm_lock.lock().await;
                let at = now();
                let row: Option<Value> = one(&db, "SELECT claim_until AS claimUntil FROM pm_approval_reminders WHERE desk=? AND task_id=? AND request_id=? AND instance_id=? AND revision=? AND claim_id=? AND due_at<=? AND expires_at>? AND claim_until>?", &[desk.as_str().into(), task.as_str().into(), request.as_str().into(), instance.as_str().into(), revision.as_str().into(), claim_id.as_str().into(), ms(at), ms(at), ms(at)]).await?;
                let snapshot = self.read_pm_snapshot().await?;
                let current = snapshot
                    .tickets
                    .iter()
                    .find(|t| t.task_id == *task)
                    .is_some_and(|t| {
                        !t.pending_approvals.iter().any(|p| p.request_id == *request)
                            && !t.uncertain_approvals.contains(request)
                            && t.approvals.iter().any(|c| {
                                c.request_id == *request
                                    && c.instance_id.as_deref() == Some(instance)
                                    && c.expires_at > at
                            })
                    });
                json(
                    json!({"ok":current && row.is_some(), "claimUntil":row.and_then(|r| r["claimUntil"].as_u64())}),
                )
            }
            Command::Release {
                revision, claim_id, ..
            } => {
                let _guard = self.pm_lock.lock().await;
                let n = run(&db, "UPDATE pm_approval_reminders SET claim_id=NULL,claim_until=NULL WHERE desk=? AND task_id=? AND request_id=? AND instance_id=? AND revision=? AND claim_id=?", &[desk.as_str().into(), task.as_str().into(), request.as_str().into(), instance.as_str().into(), revision.as_str().into(), claim_id.as_str().into()]).await?;
                json(json!({"ok": n == 1}))
            }
            Command::Ack {
                revision, claim_id, ..
            } => {
                let _guard = self.pm_lock.lock().await;
                let n = run(&db, "DELETE FROM pm_approval_reminders WHERE desk=? AND task_id=? AND request_id=? AND instance_id=? AND revision=? AND claim_id=? AND claim_until>? AND expires_at>?", &[desk.as_str().into(), task.as_str().into(), request.as_str().into(), instance.as_str().into(), revision.as_str().into(), claim_id.as_str().into(), ms(now()), ms(now())]).await?;
                json(json!({"ok": n == 1}))
            }
            Command::Start { revision, .. } | Command::Claim { revision, .. } => {
                if revision.len() != 32 || !revision.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err(INVALID);
                }
                let args = [
                    desk.as_str().into(),
                    task.as_str().into(),
                    request.as_str().into(),
                    instance.as_str().into(),
                    revision.as_str().into(),
                    ms(now()),
                ];
                let row: Option<Value> = one(&db, "SELECT 1 AS present FROM pm_approval_reminders WHERE desk=?1 AND task_id=?2 AND request_id=?3 AND instance_id=?4 AND revision=?5 AND due_at<=?6 AND expires_at>?6 AND (claim_until IS NULL OR claim_until<=?6)", &args).await?;
                if row.is_none() {
                    return json(json!({"status":"gone"}));
                }
                match &command {
                    Command::Start { .. } => {
                        let probe = self.approval_presence_start(task, request, instance).await;
                        json(
                            json!({"status": if probe.is_some() { "waiting" } else { "unknown" }, "probeId":probe}),
                        )
                    }
                    Command::Claim { probe_id, .. } => {
                        use super::presence::PresencePoll;
                        let status = self.approval_presence_poll(probe_id, task, request, instance);
                        match status {
                            PresencePoll::Waiting => json(json!({"status":"waiting"})),
                            PresencePoll::Unknown => json(json!({"status":"unknown"})),
                            PresencePoll::Pending | PresencePoll::NotPending => {
                                let _guard = self.pm_lock.lock().await;
                                let args = [
                                    desk.as_str().into(),
                                    task.as_str().into(),
                                    request.as_str().into(),
                                    instance.as_str().into(),
                                    revision.as_str().into(),
                                    ms(now()),
                                ];
                                let snapshot = self.read_pm_snapshot().await?;
                                let current = snapshot
                                    .tickets
                                    .iter()
                                    .find(|t| t.task_id == *task)
                                    .is_some_and(|t| {
                                        !t.pending_approvals
                                            .iter()
                                            .any(|p| p.request_id == *request)
                                            && !t.uncertain_approvals.contains(request)
                                            && t.approvals.iter().any(|c| {
                                                c.request_id == *request
                                                    && c.instance_id.as_deref() == Some(instance)
                                                    && c.expires_at > now()
                                            })
                                    });
                                if current && matches!(status, PresencePoll::Pending) {
                                    let lease = uuid::Uuid::new_v4().to_string();
                                    let mut lease_args = args.to_vec();
                                    lease_args.push(lease.as_str().into());
                                    let lease_until = now().saturating_add(30_000);
                                    lease_args.push(ms(lease_until));
                                    let n = run(&db, "UPDATE pm_approval_reminders SET claim_id=?7,claim_until=?8 WHERE desk=?1 AND task_id=?2 AND request_id=?3 AND instance_id=?4 AND revision=?5 AND due_at<=?6 AND expires_at>?6 AND (claim_until IS NULL OR claim_until<=?6)", &lease_args).await?;
                                    json(
                                        json!({"status":if n == 1 { "pending" } else { "gone" },"claimId":if n == 1 { Some(lease) } else { None }, "claimUntil":lease_until}),
                                    )
                                } else if matches!(status, PresencePoll::NotPending) {
                                    run(&db, "DELETE FROM pm_approval_reminders WHERE desk=?1 AND task_id=?2 AND request_id=?3 AND instance_id=?4 AND revision=?5 AND due_at<=?6 AND expires_at>?6 AND (claim_until IS NULL OR claim_until<=?6)", &args).await?;
                                    json(json!({"status":"gone"}))
                                } else {
                                    json(json!({"status":"unknown"}))
                                }
                            }
                        }
                    }
                    _ => unreachable!(),
                }
            }
            Command::List => unreachable!(),
        }
    }
}
