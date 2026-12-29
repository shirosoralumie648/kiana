//! One account transaction at a time. Callers serialize load / commit
//! per owner and send any outbound frames only after a successful commit.
use super::*;
use std::future::Future;

/// Backends own durability and the account namespace. Storing preferences,
/// conversation and tickets together prevents a torn dashboard revision.
pub trait Store {
    type Failure;
    fn load(&self) -> impl Future<Output = Result<Desk, Self::Failure>>;
    fn save(&self, state: &Desk) -> impl Future<Output = Result<(), Self::Failure>>;

    /// The full state includes new rows before the active snapshot compacts.
    fn save_archived(
        &self,
        state: &Desk,
        _uncompacted: &Desk,
    ) -> impl Future<Output = Result<(), Self::Failure>> {
        self.save(state)
    }
}

impl Desk {
    /// SQLite-backed objects and local files share a rolling history.
    /// Keep live work and the latest result even under pressure. Normal
    /// snapshots stay small. Twelve concurrent tasks with pending cards
    /// may temporarily exceed the history target.
    fn compact(&mut self) -> Result<(), Error> {
        self.seen.drain(..self.seen.len().saturating_sub(128));
        self.conversation
            .drain(..self.conversation.len().saturating_sub(64));
        while self.tickets.len() > 48
            || kiana_json::stringify_native(&json!(self)).len() > 96 * 1024
        {
            if self.conversation.len() > 12 {
                self.conversation.drain(..8);
            } else if let Some(i) = self
                .tickets
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    !t.state.active()
                        && t.pending_approvals.is_empty()
                        && t.uncertain_approvals.is_empty()
                        && t.approval_receipts.is_empty()
                })
                .min_by_key(|(_, t)| t.updated_at)
                .filter(|_| self.tickets.iter().filter(|t| !t.state.active()).count() > 1)
                .map(|(i, _)| i)
            {
                self.tickets.remove(i);
            } else if kiana_json::stringify_native(&json!(self)).len() > 1024 * 1024 {
                return Err(Error::Full);
            } else {
                break;
            }
        }
        Ok(())
    }
    async fn commit(&mut self, backend: &impl Store) -> Result<(), Error> {
        self.revision = self.revision.saturating_add(1);
        let uncompacted = self.clone();
        self.compact()?;
        backend
            .save_archived(self, &uncompacted)
            .await
            .map_err(|_| Error::Unavailable)
    }
}

/// Process a command from a signed-in client. The caller supplies a clock
/// and the current, authenticated view of the enrolled devices.
pub async fn apply(
    backend: &impl Store,
    devices: &[Device],
    request: Request,
    now: u64,
) -> Result<(Desk, Vec<Outbound>), Error> {
    apply_advised(backend, devices, request, now, None).await
}

pub async fn apply_advised(
    backend: &impl Store,
    devices: &[Device],
    request: Request,
    now: u64,
    proposal: Option<Proposal>,
) -> Result<(Desk, Vec<Outbound>), Error> {
    apply_advised_for(backend, devices, request, now, proposal, None).await
}

pub async fn apply_advised_for(
    backend: &impl Store,
    devices: &[Device],
    request: Request,
    now: u64,
    proposal: Option<Proposal>,
    default_model: Option<&str>,
) -> Result<(Desk, Vec<Outbound>), Error> {
    let mut desk = backend.load().await.map_err(|_| Error::Unavailable)?;
    let model = desk.effective_model(default_model);
    apply_advised_loaded(backend, desk, devices, request, now, proposal, model).await
}

/// `model` 是调用方已经解析过的有效规划模型。显式偏好失效、用户关掉规划或
/// 部署默认不可用时传 `None`，这条消息就按「没有规划模型」处理。
pub async fn apply_advised_with_model(
    backend: &impl Store,
    devices: &[Device],
    request: Request,
    now: u64,
    proposal: Option<Proposal>,
    model: Option<&str>,
) -> Result<(Desk, Vec<Outbound>), Error> {
    let desk = backend.load().await.map_err(|_| Error::Unavailable)?;
    apply_advised_loaded(
        backend,
        desk,
        devices,
        request,
        now,
        proposal,
        model.map(str::to_owned),
    )
    .await
}

async fn apply_advised_loaded(
    backend: &impl Store,
    mut desk: Desk,
    devices: &[Device],
    request: Request,
    now: u64,
    proposal: Option<Proposal>,
    model: Option<String>,
) -> Result<(Desk, Vec<Outbound>), Error> {
    let (mut changed, mut out) = desk.expire(now);
    if !desk.duplicate(&request.id) {
        if !valid_id(&request.id) {
            return Err(Error::Invalid);
        }
        let id = request.id.clone();
        let advice = if let Some(proposal) = proposal {
            if proposal.revision != desk.revision
                || desk
                    .planning_request_for(model.as_deref(), &request, devices)
                    .is_none()
            {
                return Err(Error::Conflict);
            }
            proposal.advice.validate()?;
            Some(proposal.advice)
        } else {
            None
        };
        let no_model = model.is_none() && matches!(request.action, Action::Message { .. });
        out.extend(desk.command(request, devices, now, advice)?);
        if no_model && let Some(reply) = desk.conversation.last_mut().filter(|m| m.role == "pm") {
            reply.text.push_str(" 当前未启用规划模型。");
        }
        desk.seen.push(id);
        changed = true;
    }
    if changed {
        desk.commit(backend).await?;
    }
    Ok((desk, out))
}

pub(super) fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

/// The transport authenticates the sending device and binds it to the
/// route. The core verifies the task and ticket IDs again before mutation.
pub async fn receive(
    backend: &impl Store,
    device: &str,
    frame: &Frame,
    now: u64,
) -> Result<Desk, Error> {
    let mut desk = backend.load().await.map_err(|_| Error::Unavailable)?;
    if desk.receive(device, frame, now)? {
        desk.commit(backend).await?;
    }
    Ok(desk)
}

/// Alarm entry. A timed-out task cannot become accepted on a delayed reply.
pub async fn advance(backend: &impl Store, now: u64) -> Result<(Desk, Vec<Outbound>), Error> {
    let mut desk = backend.load().await.map_err(|_| Error::Unavailable)?;
    let (changed, out) = desk.expire(now);
    if changed {
        desk.commit(backend).await?;
    }
    Ok((desk, out))
}
