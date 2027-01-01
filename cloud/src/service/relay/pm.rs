//! Account PM storage and effects. A browser may send a typed command,
//! never a raw mesh frame. The regular device socket and its authenticated
//! route bind replies to this account before the ledger sees them.
use super::*;
use crate::service::{auth::Principal, devices};
use kiana_json::stringify_native;
use kiana_pm_core::{self as core, Desk, Device, Outbound, Store};
use kiana_protocol::mesh_sync::relay::MeshTaskStatus;

pub(super) const PM: &str = "personal-pm";

#[derive(Serialize, Deserialize)]
struct Submission {
    action: core::Request,
    proposal: Option<core::Proposal>,
    #[serde(default)]
    expected_revision: Option<u64>,
}

pub(crate) async fn public(
    req: &mut Request,
    env: &Env,
    user: &Principal,
    ctx: &worker::Context,
    origin: &str,
) -> Api {
    let path = req.path();
    if path == "/api/pm/reminders"
        || path == "/api/pm/plan/stop"
        || path.starts_with("/api/pm/history")
        || path.starts_with("/api/pm/tickets/")
    {
        crate::service::console_data::authorize(req, user, origin)?;
    }
    let mut quota_notice = None;
    let response = match (req.method(), path.as_str()) {
        (Method::Get | Method::Post, "/api/pm/handoff") => {
            crate::service::console_data::authorize(req, user, origin)?;
            if req.headers().get("X-Kiana-Account")?.as_deref() != Some(user.account_id.as_str()) {
                return Err(DENIED);
            }
            let sid = crate::domain::digest(
                &cookie(req, crate::service::auth::COOKIE)?.ok_or(UNAUTHORIZED)?,
            );
            let mut value = if req.method() == Method::Get {
                json!({"op":"list"})
            } else {
                body::<serde_json::Value>(req, 20 * 1024).await?
            };
            let object = value.as_object_mut().ok_or(INVALID)?;
            object.insert("session".into(), sid.into());
            internal(env, user, "/pm/handoff", Some(stringify_native(&value))).await
        }
        (Method::Get, "/api/pm/history" | "/api/pm/history/export") => {
            let url = req.url()?;
            let path = &url[url::Position::BeforePath..];
            internal(env, user, &path[4..], None).await
        }
        (Method::Post, "/api/pm/tickets/cancel-queued") => {
            let request = body::<serde_json::Value>(req, 4096).await?;
            internal(
                env,
                user,
                "/pm/tickets/cancel-queued",
                Some(stringify_native(&request)),
            )
            .await
        }
        (Method::Get, path) if path.starts_with("/api/pm/tickets/") => {
            internal(env, user, &path[4..], None).await
        }
        (Method::Post, "/api/pm/plan/stop" | "/api/pm/history/clear") => {
            let value = body::<serde_json::Value>(req, 1024).await?;
            internal(env, user, &path[4..], Some(stringify_native(&value))).await
        }
        (Method::Post, "/api/pm/reminders") => {
            let value = body::<serde_json::Value>(req, 4096).await?;
            internal(env, user, "/pm/reminders", Some(stringify_native(&value))).await
        }
        (Method::Get, "/api/pm") => {
            match req.headers().get("X-Kiana-Pm-History-Version")?.as_deref() {
                None => internal(env, user, "/pm", None).await,
                Some("1") => internal(env, user, "/pm/outcomes-v1", None).await,
                Some(_) => Err(INVALID),
            }
        }
        (Method::Post, "/api/pm") => {
            let action = body::<core::Request>(req, 24 * 1024).await?;
            if let core::Action::Model {
                model: Some(model), ..
            } = &action.action
                && !model.is_empty()
            {
                crate::service::gateway::planner_protocol(env, origin, model).await?;
            }
            // Complete model inference outside the account write lock.
            // Recheck the revision before applying any model suggestion.
            let proposal = if matches!(action.action, core::Action::Message { .. }) {
                let session = if user.device_id.is_none() {
                    Some(crate::domain::digest(
                        &cookie(req, crate::service::auth::COOKIE)?.ok_or(UNAUTHORIZED)?,
                    ))
                } else {
                    None
                };
                let transfer = req.headers().get("X-Kiana-Draft-Handoff")?;
                let mut reply = internal(
                    env,
                    user,
                    "/pm/plan",
                    Some(stringify_native(
                        &json!({"action":action,"session":session,"handoff":transfer}),
                    )),
                )
                .await?;
                if reply.status_code() != 200 {
                    return Ok(reply.with_headers(worker::Headers::new()));
                }
                let plan: serde_json::Value = reply.json().await?;
                if plan["payload"].is_object() {
                    match infer(env, ctx, user, origin, &plan).await {
                        Ok(Planning::Advice(proposal, notice)) => {
                            quota_notice = notice;
                            Some(proposal)
                        }
                        Ok(Planning::Quota(response)) => {
                            abandon_plan(env, user, &action.id).await;
                            return Ok(response);
                        }
                        Err(error) => {
                            abandon_plan(env, user, &action.id).await;
                            return Err(error);
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };
            let expected_revision = req
                .headers()
                .get("X-Kiana-Pm-Revision")?
                .map(|value| value.parse::<u64>().map_err(|_| INVALID))
                .transpose()?;
            let submission = Submission {
                action,
                proposal,
                expected_revision,
            };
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
    if let Some(value) = response.headers().get("Content-Disposition")? {
        headers.set("Content-Disposition", &value)?;
    }
    if let Some(notice) = quota_notice {
        headers.set("X-Kiana-Quota-Notice", &notice)?;
    }
    Ok(response.with_headers(headers))
}

enum Planning {
    Advice(core::Proposal, Option<String>),
    Quota(Response),
}

fn planner_wire(
    id: &str,
    protocol: &str,
    limit: u32,
    messages: &serde_json::Value,
) -> Api<(String, serde_json::Value)> {
    use kiana_protocol::hosted::{GEMINI, MESSAGES, OPENAI, RESPONSES};
    let system = messages[0]["content"].as_str().ok_or(INVALID)?;
    let user = messages[1]["content"].as_str().ok_or(INVALID)?;
    let wire = match protocol {
        OPENAI => (
            "/v1/chat/completions".into(),
            json!({"model":id,"stream":false,
            "max_tokens":limit,"response_format":{"type":"json_object"},"messages":messages}),
        ),
        MESSAGES => (
            "/v1/messages".into(),
            json!({"model":id,"stream":false,
            "max_tokens":limit,"system":system,"messages":[{"role":"user","content":user}]}),
        ),
        RESPONSES => (
            "/v1/responses".into(),
            json!({"model":id,"stream":false,
            "max_output_tokens":limit,"instructions":system,"input":[{"role":"user","content":user}],
            "text":{"format":{"type":"json_object"}}}),
        ),
        GEMINI => (
            format!("/v1beta/models/{id}:generateContent"),
            json!({"systemInstruction":{"parts":[{"text":system}]},
                "contents":[{"role":"user","parts":[{"text":user}]}],
                "generationConfig":{"maxOutputTokens":limit,"responseMimeType":"application/json"}}),
        ),
        _ => return Err(INVALID),
    };
    Ok(wire)
}

fn planner_text(protocol: &str, result: &serde_json::Value) -> Option<String> {
    use kiana_protocol::hosted::{GEMINI, MESSAGES, OPENAI, RESPONSES};
    let parts = match protocol {
        OPENAI => {
            return result["choices"][0]["message"]["content"]
                .as_str()
                .map(str::to_owned);
        }
        MESSAGES => result["content"]
            .as_array()?
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>(),
        RESPONSES => result["output"]
            .as_array()?
            .iter()
            .filter(|msg| msg["type"] == "message")
            .filter_map(|msg| msg["content"].as_array())
            .flatten()
            .filter(|part| part["type"] == "output_text")
            .filter_map(|part| part["text"].as_str())
            .collect(),
        GEMINI => result["candidates"][0]["content"]["parts"]
            .as_array()?
            .iter()
            .filter(|part| part["thought"] != true)
            .filter_map(|part| part["text"].as_str())
            .collect(),
        _ => return None,
    };
    (!parts.is_empty()
        && parts
            .iter()
            .try_fold(0_usize, |used, part| used.checked_add(part.len()))
            .is_some_and(|size| size <= 12 * 1024))
    .then(|| parts.concat())
}

async fn abandon_plan(env: &Env, user: &Principal, id: &str) {
    let _ = internal(
        env,
        user,
        "/pm/plan/abandon",
        Some(stringify_native(&json!({"id":id}))),
    )
    .await;
}

async fn infer(
    env: &Env,
    ctx: &worker::Context,
    user: &Principal,
    origin: &str,
    plan: &serde_json::Value,
) -> Api<Planning> {
    let model = plan["payload"]["model"].as_str().ok_or(INVALID)?;
    let (protocol, limit) = crate::service::gateway::planner_protocol(env, origin, model).await?;
    let (path, payload) = planner_wire(
        model,
        &protocol,
        limit.min(2048),
        &plan["payload"]["messages"],
    )?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_body(Some(stringify_native(&payload).into()));
    let mut request = Request::new_with_init(&format!("{origin}{path}"), &init)?;
    request
        .headers_mut()?
        .set("Content-Type", "application/json")?;
    let mut response = crate::service::gateway::infer(
        &mut request,
        env,
        ctx,
        crate::service::gateway::Caller {
            account: &user.account_id,
            device: user.device_id.as_deref(),
            source: "pm",
            api_key_id: None,
            web_search_allowed: false,
        },
        origin,
        kiana_protocol::hosted::route(&path).ok_or(INVALID)?,
    )
    .await?;
    if response.status_code() == 429 {
        if response.headers().has("X-Kiana-Quota-Reset-At")? {
            return Ok(Planning::Quota(response));
        }
        let body: serde_json::Value = response
            .json()
            .await
            .map_err(|_| Fault(502, "pm_model_upstream_error"))?;
        if body["error"]["code"] == "kiana_daily_limit" {
            let at = now();
            let end = at / 86_400_000 * 86_400_000 + 86_400_000;
            let mut output = json(json!({"error":{
                "code":"kiana_daily_limit","window":"daily","resetAt":end
            }}))?
            .with_status(429);
            output.headers_mut().set("X-Kiana-Quota-Notice", "daily")?;
            output
                .headers_mut()
                .set("X-Kiana-Quota-Reset-At", &end.to_string())?;
            output
                .headers_mut()
                .set("Retry-After", &(end - at).div_ceil(1000).to_string())?;
            return Ok(Planning::Quota(output));
        }
        return Err(Fault(502, "pm_model_upstream_error"));
    }
    if response.status_code() != 200 {
        return Err(Fault(502, "pm_model_upstream_error"));
    }
    let notice = response.headers().get("X-Kiana-Quota-Notice")?;
    let result: serde_json::Value = response
        .json()
        .await
        .map_err(|_| Fault(502, "invalid_pm_response"))?;
    let text = planner_text(&protocol, &result).ok_or(Fault(502, "invalid_pm_response"))?;
    Ok(Planning::Advice(
        core::Proposal {
            revision: plan["revision"].as_u64().ok_or(INVALID)?,
            advice: core::Advice::parse_text(&text)
                .map_err(|_| Fault(502, "invalid_pm_response"))?,
        },
        notice,
    ))
}

fn fault(e: core::Error) -> Fault {
    match e {
        core::Error::Invalid => INVALID,
        core::Error::ReworkObjectiveTooLong => Fault(400, "pm_rework_objective_too_long"),
        core::Error::Conflict => Fault(409, "pm_state_changed"),
        core::Error::Unavailable => Fault(503, "pm_unavailable"),
        core::Error::Full => Fault(409, "pm_inbox_full"),
    }
}

impl Store for Account {
    type Failure = Fault;
    async fn load(&self) -> Result<Desk, Fault> {
        self.read_pm_snapshot().await
    }
    async fn save(&self, desk: &Desk) -> Result<(), Fault> {
        self.save_archived(desk, desk).await
    }
    async fn save_archived(&self, desk: &Desk, uncompacted: &Desk) -> Result<(), Fault> {
        let before = if self.env.secret("PM_VAPID_JWK").is_ok() {
            self.load().await.ok()
        } else {
            None
        };
        self.write_pm_snapshot(desk, uncompacted, desk.revision.saturating_sub(1))
            .await?;
        self.changed();
        if let Some(previous) = before {
            let _ = crate::service::push::notify(&self.state, &self.env, &previous, desk).await;
        }
        Ok(())
    }
}

impl Account {
    pub(super) async fn pm_devices(&self, account: &str) -> Api<Vec<Device>> {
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

    pub(super) async fn device_jobs(&self, id: &str) -> Api {
        if !valid_id(id) {
            return Err(NOT_FOUND);
        }
        let desk = self.load().await?;
        let mut assigned: Vec<_> = desk
            .tickets
            .iter()
            .filter(|ticket| ticket.device.as_deref() == Some(id))
            .collect();
        assigned.sort_by_key(|ticket| std::cmp::Reverse(ticket.updated_at));
        let mut recent = 0;
        let out: Vec<_> = assigned
            .into_iter()
            .filter(|ticket| {
                if ticket.state.active() {
                    true
                } else {
                    recent += 1;
                    recent <= 10
                }
            })
            .map(|ticket| {
                json!({
                    "taskId":ticket.task_id,"state":ticket.state,"project":ticket.project,
                    "updatedAt":ticket.updated_at
                })
            })
            .collect();
        json(json!(out))
    }

    pub(super) async fn device_revoked(&self, id: &str) -> Api<()> {
        let _guard = self.pm_lock.lock().await;
        let mut desk = self.load().await?;
        let at = now();
        let mut changed = false;
        for ticket in desk
            .tickets
            .iter_mut()
            .filter(|ticket| ticket.device.as_deref() == Some(id) && ticket.state.active())
        {
            let key = format!("route/{}", digest(&ticket.task_id));
            if let Some(mut route) = self.state.storage().get::<Route>(&key).await? {
                route.finished = true;
                route.pending_cancel = None;
                self.state.storage().put(&key, &route).await?;
            }
            ticket.state = core::State::NeedsReview;
            ticket.attention = Some("设备已撤销，远端执行结果尚未核实。".into());
            ticket.updated_at = at;
            changed = true;
        }
        if changed {
            desk.revision = desk.revision.saturating_add(1);
            self.save(&desk).await?;
        }
        Ok(())
    }
    /// Active models from the admin config merged with the deployment catalog.
    /// A failed lookup is logged, not silently treated as "no planner".
    async fn planner_models(&self) -> Result<Vec<crate::catalog::Model>, &'static str> {
        let origin = value(&self.env, "PUBLIC_ORIGIN").ok_or("public_origin_unset")?;
        let db = self.env.d1("DB").map_err(|_| "d1_unbound")?;
        crate::service::admin::active_models(&db, &self.env, &origin)
            .await
            .map_err(|fault| fault.1)
    }
    /// `id` 还在 active 模型里并且能规划才算可用；查询失败记安全错误码。
    async fn usable_planner_model(&self, id: &str) -> Option<String> {
        let models = match self.planner_models().await {
            Ok(models) => models,
            Err(code) => {
                worker::console_warn!(
                    "{}",
                    json!({"kind":"pm_planner_models_query_failed","code":code})
                );
                return None;
            }
        };
        match crate::catalog::planner_model(&models, id) {
            Some(model) => Some(model),
            None => {
                worker::console_warn!(
                    "{}",
                    json!({"kind":"pm_planner_model_unavailable","model":id})
                );
                None
            }
        }
    }
    /// Deployment default planner model from `PM_DEFAULT_MODEL`, only while it
    /// is still an active model that can plan.
    async fn default_planner_model(&self) -> Option<String> {
        let id = value(&self.env, "PM_DEFAULT_MODEL")?;
        self.usable_planner_model(&id).await
    }
    /// The planning model in effect. An explicit choice only counts while that
    /// model is still active and can plan; a user who turned planning off stays
    /// off; otherwise the deployment default applies.
    async fn planner_model(&self, desk: &Desk) -> Option<String> {
        if let Some(id) = desk.preferences.model.as_deref() {
            return self.usable_planner_model(id).await;
        }
        if desk.preferences.model_disabled {
            return None;
        }
        self.default_planner_model().await
    }
    pub(super) async fn snapshot_with_planner(
        &self,
        desk: &Desk,
        devices: &[Device],
    ) -> serde_json::Value {
        let mut snapshot = desk.snapshot(devices);
        let model = self.planner_model(desk).await;
        let available = model.is_some();
        snapshot["effectiveModel"] = json!(model);
        snapshot["plannerAvailable"] = json!(available);
        snapshot
    }
    pub(super) async fn pm_plan(&self, mut req: Request, account: &str) -> Api {
        #[derive(Deserialize)]
        struct PlanInput {
            action: core::Request,
            session: Option<String>,
            handoff: Option<String>,
        }
        let input: PlanInput = serde_json::from_value(
            kiana_json::parse_native(&req.text().await?).map_err(|_| INVALID)?,
        )?;
        let command = input.action;
        let _guard = self.pm_lock.lock().await;
        if !super::pm_history::operation_id(&command.id) {
            return Err(INVALID);
        }
        if input.session.is_none() && input.handoff.is_some() {
            return Err(DENIED);
        }
        // A retry after a lost receipt can outlive the transfer. A completed
        // request only returns the existing result, never another plan.
        let desk = self.load().await?;
        if desk.duplicate(&command.id)
            || self.plan_status(&command.id).await?.as_deref() == Some("completed")
        {
            // Recover if the original result was committed but updating the
            // transfer receipt failed before the caller got a response.
            let _ = crate::service::db::run(&self.env.d1("DB")?,
                "UPDATE pm_draft_handoffs SET state='sent',text='' WHERE account_id=?1 AND request_id=?2 AND state='sending'",
                &[account.into(), command.id.as_str().into()]).await;
            return json(json!({"duplicate":true}));
        }
        if let Some(session) = input.session.as_deref() {
            self.handoff_before_plan(account, session, input.handoff.as_deref(), &command.id)
                .await?;
        }
        self.plan_begin(&command.id).await?;
        let Some(model) = self.planner_model(&desk).await else {
            return json(json!({}));
        };
        let devices = self.pm_devices(account).await?;
        json(json!({"revision":desk.revision,
            "payload":desk.planning_request_for(Some(&model),&command,&devices)}))
    }
    pub(super) async fn pm_request(&self, mut req: Request, account: &str) -> Api {
        let (mut request, proposal, expected_revision) = if req.method() == Method::Post {
            let s: Submission = serde_json::from_str(&req.text().await?)?;
            (Some(s.action), s.proposal, s.expected_revision)
        } else {
            (None, None, None)
        };
        let _guard = self.pm_lock.lock().await;
        if let Some(expected) = expected_revision
            && self.load().await?.revision != expected
        {
            return Err(Fault(409, "pm_state_changed"));
        }
        let planned_operation = if let Some(command) = &request
            && matches!(command.action, core::Action::Message { .. })
        {
            match self.plan_status(&command.id).await?.as_deref() {
                Some("stopped") => return Err(Fault(409, "pm_plan_stopped")),
                Some("planning") => Some(command.id.clone()),
                Some("completed") => {
                    let devices = self.pm_devices(account).await?;
                    let desk = self.load().await?;
                    return json(self.snapshot_with_planner(&desk, &devices).await);
                }
                _ => None,
            }
        } else {
            None
        };
        let actor_device = req.headers().get("X-Kiana-Device")?;
        let mut review_redispatch = None;
        if let Some(command) = &mut request {
            let request_id = command.id.clone();
            if let core::Action::Review {
                task_id,
                decision,
                actor,
                actor_kind,
                actor_device: target,
                ..
            } = &mut command.action
            {
                *actor = Some(account.to_owned());
                *actor_kind = Some(
                    if actor_device.is_some() {
                        "device"
                    } else {
                        "browser"
                    }
                    .to_owned(),
                );
                *target = actor_device.clone();
                if *decision == core::ReviewDecision::Rework {
                    review_redispatch = Some((task_id.clone(), format!("pm-{request_id}-0")));
                }
            }
        }
        let redispatch = if let Some(command) = &request
            && let core::Action::Redispatch { task_id, .. } = &command.action
        {
            if expected_revision.is_none() {
                return Err(INVALID);
            }
            self.validate_redispatch(task_id).await?;
            Some((task_id.clone(), format!("pm-{}-0", command.id)))
        } else {
            None
        };
        let devices = self.pm_devices(account).await?;
        let mut approval_seen = None;
        if let Some(cmd) = &request
            && let core::Action::Decide {
                task_id,
                request_id,
                decision,
                ..
            } = &cmd.action
        {
            let desk = self.load().await?;
            if !desk.duplicate(&cmd.id) {
                let ticket = desk.ticket(task_id).ok_or(INVALID)?;
                let target = ticket.device.as_deref().ok_or(INVALID)?;
                self.socket(target)?;
                if let Some(card) = ticket
                    .approvals
                    .iter()
                    .find(|card| card.request_id == *request_id)
                {
                    approval_seen = Some((
                        task_id.clone(),
                        request_id.clone(),
                        target.to_owned(),
                        card.tool.clone(),
                        *decision,
                    ));
                }
            }
        }
        let applied = if let Some(cmd) = request {
            let desk = self.load().await?;
            let model = self.planner_model(&desk).await;
            core::apply_advised_with_model(self, &devices, cmd, now(), proposal, model.as_deref())
                .await
        } else {
            core::advance(self, now()).await
        };
        let (mut desk, out) = match applied {
            Ok(applied) => applied,
            Err(error) => {
                if let Some(operation) = &planned_operation {
                    let _ = self.discard_pending_plan(operation).await;
                }
                return Err(fault(error));
            }
        };
        if let Some((task_id, request_id, executor, tool, outcome)) = approval_seen {
            let outcome = json!(outcome);
            let _ = self
                .append_pm_approval_decision(super::pm_history::ApprovalDecision {
                    task_id: &task_id,
                    request_id: &request_id,
                    at: now(),
                    actor_kind: if actor_device.is_some() {
                        "device"
                    } else {
                        "browser"
                    },
                    actor_device: actor_device.as_deref(),
                    executor_device: Some(&executor),
                    tool: &tool,
                    outcome: outcome.as_str().unwrap_or("closed"),
                })
                .await;
        }
        if let Some((parent, child)) = redispatch {
            self.link_redispatch(&parent, &child).await?;
        }
        if let Some((parent, child)) = review_redispatch {
            self.link_redispatch(&parent, &child).await?;
        }
        if let Some(operation) = planned_operation {
            let _ = self.plan_finish(&operation).await;
            // Failure leaves the handoff in the conservative sending state.
            let _ = crate::service::db::run(&self.env.d1("DB")?,
                "UPDATE pm_draft_handoffs SET state='sent',text='' WHERE account_id=?1 AND request_id=?2 AND state='sending'",
                &[account.into(), operation.as_str().into()]).await;
        }
        if desk
            .tickets
            .iter()
            .any(|t| t.state.active() || !t.approval_receipts.is_empty())
        {
            self.schedule().await?;
        }
        for mut job in out {
            self.upgrade_approval(&desk, &mut job)?;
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
        json(self.snapshot_with_planner(&desk, &devices).await)
    }

    fn upgrade_approval(&self, desk: &Desk, job: &mut Outbound) -> Api<()> {
        let Frame::StreamChunk {
            task_id, content, ..
        } = &job.frame
        else {
            return Ok(());
        };
        let Ok(WorkMessage::ApprovalDecision {
            request_id,
            decision,
            reason,
        }) = WorkMessage::parse(content)
        else {
            return Ok(());
        };
        let Some(peer) = self.socket(&job.device).ok().and_then(|ws| identity(&ws)) else {
            return Ok(());
        };
        if !peer.approval_v2.iter().any(|task| task == task_id) {
            return Ok(());
        }
        let pending = desk
            .ticket(task_id)
            .and_then(|ticket| {
                ticket
                    .pending_approvals
                    .iter()
                    .find(|p| p.request_id == request_id && p.decision == decision)
            })
            .ok_or(INVALID)?;
        let Some(instance_id) = pending.instance_id.clone() else {
            return Ok(());
        };
        job.frame = WorkMessage::ApprovalDecisionV2 {
            request_id,
            instance_id,
            decision_id: pending.decision_id.clone(),
            decision,
            reason,
        }
        .frame(task_id)
        .map_err(|_| INVALID)?;
        Ok(())
    }

    async fn send_job(&self, job: &Outbound) -> Api<()> {
        let storage = self.state.storage();
        if let Frame::TaskCancel { task_id } = &job.frame {
            let key = format!("route/{}", digest(task_id));
            let mut route = storage.get::<Route>(&key).await?.ok_or(EXPIRED)?;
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
            if let Some(existing) = storage.get::<Route>(&key).await? {
                // 管家派出的任务已经结束时，允许同一张工单重新派给当前设备
                //（例如设备未就绪后恢复或换设备）。其它重复派工仍然拒绝。
                if !(existing.finished && existing.from == PM && existing.work) {
                    return Err(EXPIRED);
                }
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
            let late_control = if let Frame::StreamChunk { content, .. } = &job.frame {
                matches!(
                    WorkMessage::parse(content),
                    Ok(WorkMessage::ApprovalCapabilityProbeV2 {}
                        | WorkMessage::ApprovalReceiptAckV2 { .. })
                )
            } else {
                false
            };
            if (route.finished && !late_control)
                || route.expires <= now()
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
        let closed = if let Frame::StreamChunk {
            task_id, content, ..
        } = frame
            && let Ok(WorkMessage::ApprovalClosed { request_id }) = WorkMessage::parse(content)
        {
            let desk = self.load().await?;
            desk.ticket(task_id)
                .and_then(|ticket| {
                    ticket
                        .approvals
                        .iter()
                        .find(|approval| approval.request_id == request_id)
                })
                .map(|approval| (task_id.clone(), request_id, approval.tool.clone()))
        } else {
            None
        };
        let at = now();
        let desk = core::receive(self, device, frame, at)
            .await
            .map_err(fault)?;
        if let Frame::StreamChunk {
            task_id, content, ..
        } = frame
            && let Ok(WorkMessage::ApprovalResultV2 {
                request_id,
                decision_id,
                outcome,
            }) = WorkMessage::parse(content)
            && desk.ticket(task_id).is_some_and(|ticket| {
                ticket.expires_at > now()
                    && ticket.knows_approval_receipt(&request_id, &decision_id, outcome)
            })
        {
            let ack = WorkMessage::ApprovalReceiptAckV2 {
                request_id,
                decision_id,
            }
            .frame(task_id)
            .map_err(|_| INVALID)?;
            self.send_job(&Outbound {
                device: device.to_owned(),
                frame: ack,
            })
            .await?;
        }
        if let Some((task_id, request_id, tool)) = closed
            && desk.ticket(&task_id).is_some_and(|ticket| {
                ticket
                    .approvals
                    .iter()
                    .all(|card| card.request_id != request_id)
            })
        {
            let _ = self
                .append_pm_approval_decision(super::pm_history::ApprovalDecision {
                    task_id: &task_id,
                    request_id: &request_id,
                    actor_kind: "executor",
                    actor_device: Some(device),
                    executor_device: Some(device),
                    tool: &tool,
                    outcome: "closed",
                    at,
                })
                .await;
        }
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
        Ok(desk
            .tickets
            .iter()
            .any(|t| t.state.active() || !t.approval_receipts.is_empty()))
    }
}
