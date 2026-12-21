//! Account PM storage and effects. A browser may send a typed command,
//! never a raw mesh frame. The regular device socket and its authenticated
//! route bind replies to this account before the ledger sees them.
use super::*;
use crate::service::{auth::Principal, devices};
use kiana_json::stringify_native;
use kiana_pm_core::{self as core, Desk, Device, Outbound, Store};
use kiana_protocol::mesh_sync::relay::MeshTaskStatus;

pub(super) const PM: &str = "personal-pm";
const KEY: &str = "personal-pm/v1";

#[derive(Serialize, Deserialize)]
struct Submission {
    action: core::Request,
    proposal: Option<core::Proposal>,
}

pub(crate) async fn public(
    req: &mut Request,
    env: &Env,
    user: &Principal,
    ctx: &worker::Context,
    origin: &str,
) -> Api {
    let path = req.path();
    let response = match (req.method(), path.as_str()) {
        (Method::Get, "/api/pm") => internal(env, user, "/pm", None).await,
        (Method::Post, "/api/pm") => {
            let action = body::<core::Request>(req, 24 * 1024).await?;
            // Complete model inference outside the account write lock.
            // Recheck the revision before applying any model suggestion.
            let proposal = if matches!(action.action, core::Action::Message { .. }) {
                let mut reply = internal(
                    env,
                    user,
                    "/pm/plan",
                    Some(stringify_native(&json!(action))),
                )
                .await?;
                if reply.status_code() != 200 {
                    return Err(Fault(503, "pm_unavailable"));
                }
                let plan: serde_json::Value = reply.json().await?;
                if plan["payload"].is_object() {
                    Some(infer(env, ctx, user, origin, &plan).await?)
                } else {
                    None
                }
            } else {
                None
            };
            let submission = Submission { action, proposal };
            internal(env, user, "/pm", Some(stringify_native(&json!(submission)))).await
        }
        (Method::Post, "/api/pm/grant" | "/api/pm/redeem") => {
            let value = body::<serde_json::Value>(req, 2048).await?;
            internal(env, user, &path[4..], Some(stringify_native(&value))).await
        }
        _ => Err(NOT_FOUND),
    }?;
    // A subrequest response has immutable headers. Build the public
    // header list before the router adds its no-store policy.
    let headers = worker::Headers::new();
    headers.set("Content-Type", "application/json; charset=utf-8")?;
    headers.set("X-Kiana-Account", &user.account_id)?;
    headers.set("X-Kiana-Expires", &user.expires_at.to_string())?;
    Ok(response.with_headers(headers))
}

async fn infer(
    env: &Env,
    ctx: &worker::Context,
    user: &Principal,
    origin: &str,
    plan: &serde_json::Value,
) -> Api<core::Proposal> {
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_body(Some(stringify_native(&plan["payload"]).into()));
    let mut request = Request::new_with_init(&format!("{origin}/v1/chat/completions"), &init)?;
    request
        .headers_mut()?
        .set("Content-Type", "application/json")?;
    let mut response = crate::service::gateway::infer(
        &mut request,
        env,
        ctx,
        &user.account_id,
        origin,
        kiana_protocol::hosted::route("/v1/chat/completions").ok_or(INVALID)?,
    )
    .await?;
    let result = response.json().await?;
    Ok(core::Proposal {
        revision: plan["revision"].as_u64().ok_or(INVALID)?,
        advice: core::Advice::parse(&result).map_err(|_| Fault(502, "invalid_pm_response"))?,
    })
}

fn fault(e: core::Error) -> Fault {
    match e {
        core::Error::Invalid => INVALID,
        core::Error::Conflict => Fault(409, "pm_state_changed"),
        core::Error::Unavailable => Fault(503, "pm_unavailable"),
        core::Error::Full => Fault(409, "pm_inbox_full"),
    }
}

impl Store for Account {
    type Failure = Fault;
    async fn load(&self) -> Result<Desk, Fault> {
        let value = self.state.storage().get::<String>(KEY).await?;
        value
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(Into::into)
    }
    async fn save(&self, desk: &Desk) -> Result<(), Fault> {
        let before = if self.env.secret("PM_VAPID_JWK").is_ok() {
            self.load().await.ok()
        } else {
            None
        };
        self.state
            .storage()
            .put(KEY, stringify_native(&json!(desk)))
            .await?;
        self.changed();
        // Notification failures must never drop an execution receipt.
        if let Some(previous) = before {
            let _ = crate::service::push::notify(&self.state, &self.env, &previous, desk).await;
        }
        Ok(())
    }
}

impl Account {
    async fn pm_devices(&self, account: &str) -> Api<Vec<Device>> {
        let db = self.env.d1("DB")?;
        let online = self.online();
        devices::rows(&db, account)
            .await?
            .into_iter()
            .map(|d| {
                Ok(Device {
                    online: online.contains(&d.id),
                    id: d.id,
                    name: d.name,
                    ceiling: serde_json::from_str(&d.ceiling)?,
                })
            })
            .collect()
    }

    pub(super) async fn pm_plan(&self, mut req: Request, account: &str) -> Api {
        let command = serde_json::from_str::<core::Request>(&req.text().await?)?;
        let desk = self.load().await?;
        if desk.preferences.model.is_none() {
            return json(json!({}));
        }
        let devices = self.pm_devices(account).await?;
        json(json!({"revision":desk.revision,"payload":desk.planning_request(&command,&devices)}))
    }
    pub(super) async fn pm_request(&self, mut req: Request, account: &str) -> Api {
        let (request, proposal) = if req.method() == Method::Post {
            let s: Submission = serde_json::from_str(&req.text().await?)?;
            (Some(s.action), s.proposal)
        } else {
            (None, None)
        };
        let _guard = self.pm_lock.lock().await;
        let devices = self.pm_devices(account).await?;
        if let Some(cmd) = &request
            && let core::Action::Decide { task_id, .. } = &cmd.action
        {
            let desk = self.load().await?;
            if !desk.duplicate(&cmd.id) {
                let target = desk
                    .ticket(task_id)
                    .and_then(|t| t.device.as_deref())
                    .ok_or(INVALID)?;
                self.socket(target)?;
            }
        }
        let (mut desk, out) = if let Some(cmd) = request {
            core::apply_advised(self, &devices, cmd, now(), proposal).await
        } else {
            core::advance(self, now()).await
        }
        .map_err(fault)?;
        if desk.tickets.iter().any(|t| t.state.active()) {
            self.schedule().await?;
        }
        for job in out {
            if let Err(err) = self.send_job(&job).await {
                match &job.frame {
                    Frame::TaskDispatch(t) => {
                        let failed = Frame::TaskResult {
                            task_id: t.task_id.clone(),
                            status: MeshTaskStatus::Failed,
                            output: None,
                            error_message: Some("dispatch_unavailable".into()),
                        };
                        desk = core::receive(self, &job.device, &failed, now())
                            .await
                            .map_err(fault)?;
                    }
                    Frame::TaskCancel { .. } => {}
                    _ => return Err(err),
                }
            }
        }
        json(desk.snapshot(&devices))
    }

    async fn send_job(&self, job: &Outbound) -> Api<()> {
        let storage = self.state.storage();
        if let Frame::TaskCancel { task_id } = &job.frame {
            let key = format!("route/{}", digest(task_id));
            let mut route = storage
                .get::<Route>(&key)
                .await?
                .ok_or(EXPIRED)?;
            if route.finished
                || route.from != PM
                || !route.work
                || route.to != job.device
                || route.destination(PM, &job.frame) != Some(job.device.as_str())
            {
                return Err(EXPIRED);
            }
            match &route.pending_cancel {
                Some(pending) if pending.task_id != *task_id => return Err(EXPIRED),
                Some(_) => {}
                None => {
                    route.pending_cancel = Some(crate::route::PendingCancel {
                        task_id: task_id.clone(),
                        last_attempt_at: None,
                    });
                    storage.put(&key, &route).await?;
                }
            }
            return self
                .flush_pending_cancels(Some(&job.device), true)
                .await
                .map_err(|_| EXPIRED);
        }

        let socket = self.socket(&job.device)?;
        if let Frame::TaskDispatch(task) = &job.frame {
            let key = format!("route/{}", digest(&task.task_id));
            if storage.get::<Route>(&key).await?.is_some() {
                return Err(EXPIRED);
            }
            let route = Route::start(PM, task, now())
                .filter(|r| r.work && r.to == job.device)
                .ok_or(INVALID)?;
            storage.put(&key, &route).await?;
        } else {
            let id = task_id(&job.frame).ok_or(INVALID)?;
            let route = storage
                .get::<Route>(&format!("route/{}", digest(id)))
                .await?
                .ok_or(EXPIRED)?;
            if route.finished
                || route.from != PM
                || route.destination(PM, &job.frame) != Some(job.device.as_str())
            {
                return Err(EXPIRED);
            }
        }
        send(&socket, &job.frame)
    }

    pub(super) async fn pm_reply(&self, device: &str, frame: &Frame) -> Api<()> {
        let _guard = self.pm_lock.lock().await;
        core::receive(self, device, frame, now())
            .await
            .map_err(fault)?;
        Ok(())
    }

    pub(super) async fn pm_alarm(&self) -> worker::Result<bool> {
        let _guard = self.pm_lock.lock().await;
        let (desk, out) = core::advance(self, now())
            .await
            .map_err(|_| worker::Error::RustError("PM alarm".into()))?;
        for job in out {
            let _ = self.send_job(&job).await;
        }
        Ok(desk.tickets.iter().any(|t| t.state.active()))
    }
}
