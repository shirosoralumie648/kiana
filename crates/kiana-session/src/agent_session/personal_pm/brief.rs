//! Personal memory and cross-device turns may only propose a brief. Separate
//! user actions put an exact brief in the portfolio or post it to the channel.
//! No proposal or approval key is reconstructed from conversation history.
use super::*;
use crate::personal_home::{memory, portfolio};
use crate::subagent::result::sha256_hex;
pub(super) use portfolio::plan::Proposal;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const STALE: &str = "没有仍可发送的草稿。请重新核对话题、项目和委托内容。";

/// One volatile, immutable proposal tied to a completed manual turn.
pub(in crate::agent_session) struct Draft {
    proposal: Proposal,
    key: String,
    issued: Instant,
    release: Release,
    session: String,
    run: u64,
    answer: String,
}

enum Release {
    Desk(DeskView, portfolio::ProposalItems),
    Local {
        view: DeskView,
        query: Arc<str>,
        selection: String,
    },
    Device(pm_sync::DeviceTarget),
}

impl Core {
    fn local_proposal(&self, args: Value) -> Result<Proposal, String> {
        let recall = lock(&self.pm_recall).clone();
        let user = recall
            .as_ref()
            .and_then(|turn| turn.query.as_deref())
            .unwrap_or_default();
        let mut request = Proposal::parse(args, user)?;
        if let Some(turn) = recall.as_ref().filter(|turn| turn.query.is_some()) {
            let message =
                self.with_session(|manager| super::history::current_message(manager, turn));
            let (id, timestamp) =
                message.ok_or("The original user message is unavailable. Do not dispatch.")?;
            let task = portfolio::task_text(&request.objective, &request.acceptance_criteria);
            let quote = portfolio::capture(portfolio::message_time(&timestamp), &id, user, &task)
                .ok_or("The original user message is unavailable. Do not dispatch.")?;
            request.attach_quote(quote)?;
        }
        // A single local dispatch cannot resolve account routing or select a
        // different device. The user-selected channel remains authoritative.
        if !request.candidate_projects.is_empty() || request.device.is_some() {
            return Err(
                "Choose the exact linked project and use the current device channel.".into(),
            );
        }
        Ok(request)
    }

    pub(in crate::agent_session) fn propose_desk_dispatch(
        &self,
        args: Value,
    ) -> Result<String, String> {
        if !self.on_pm_home() {
            return Err("Project dispatch requires the Personal PM desk.".into());
        }
        let root = self
            .with_session(portfolio::desk_root)
            .ok_or("Only the Personal PM desk can dispatch to linked projects.")?;
        let request = self.local_proposal(args)?;
        let view = self
            .desk_view()
            .ok_or("Dispatch requires the user's original desk request.")?;
        if view.read_only() {
            return Err("This desk review is read-only. No dispatch.".into());
        }
        let ordinary = !view.facts && view.topic.is_none();
        if !request.parallel.is_empty() {
            if !ordinary || !self.pm_cards.load(Ordering::SeqCst) {
                return Err("并行分工只能从本机派工卡逐项审阅。".into());
            }
            portfolio::plan::check_group(&root, &request, &view)?;
        }
        if ordinary && !self.pm_cards.load(Ordering::SeqCst) {
            let id = request.queue(&root, &view)?;
            let locale = self.output_language().to_ascii_lowercase();
            let zh = locale == "zh"
                || locale.starts_with("zh-")
                || locale == "auto"
                    && lock(&self.pm_recall)
                        .as_ref()
                        .and_then(|turn| turn.query.as_deref())
                        .is_some_and(|text| {
                            text.contains(|ch| ('\u{3400}'..='\u{9fff}').contains(&ch))
                        });
            let next = match (zh, request.after.is_empty()) {
                (true, true) => format!("确认后在登记目录运行 `kiana work take {id}`。"),
                (true, false) => "接单前先核对前置验收和上游目录。".to_string(),
                (false, true) => {
                    format!("If approved, run `kiana work take {id}` in the registered project.")
                }
                (false, false) => {
                    "Review the prerequisites and required upstream directories before taking it."
                        .into()
                }
            };
            let project = &request.project;
            return Ok(if zh {
                format!(
                    "{project} 的委托已排队，尚未开工。用 `kiana work portfolio {id}` 核对。{next}"
                )
            } else {
                format!(
                    "The assignment for {project} is queued. Work has not started. Review with `kiana work portfolio {id}`. {next}"
                )
            });
        }

        portfolio::validate_brief(&request.objective, &request.acceptance_criteria)?;
        if view.topic.is_some() {
            if !request.after.is_empty() {
                return Err("A remote proposal cannot reference local prerequisites.".into());
            }
            let device = lock(&self.pm_recall)
                .as_ref()
                .and_then(|r| r.device.clone());
            device
                .ok_or("Check the device/project and account channel. No local fallback.")?
                .prepare(
                    self,
                    &request.project,
                    &request.remote_objective()?,
                    &request.acceptance_criteria,
                )?;
        } else if ordinary {
            portfolio::check_proposal(&root, &request.project, &request.after, &view)?;
        } else {
            portfolio::preview_dispatch(&root, &request.project, &request.after, &view)?;
        }
        let owner = self.session_id();
        let mut active = lock(&self.pm_recall);
        let turn = active
            .as_mut()
            .filter(|turn| {
                turn.run == self.run_sequence.load(Ordering::SeqCst)
                    && turn.session == owner
                    && turn.query.is_some()
                    && (ordinary
                        || turn.device.is_some()
                        || turn.view.facts
                            && turn
                                .attachment
                                .as_ref()
                                .is_some_and(|a| a.starts_with("<personal-facts source=")))
            })
            .ok_or("Personal memory changed or unavailable. Do not dispatch.")?;
        if turn
            .proposal
            .as_ref()
            .is_some_and(|prior| *prior != request)
        {
            return Err(
                "One private draft is already awaiting review. No further dispatch this turn."
                    .into(),
            );
        }
        turn.proposal = Some(request);
        if ordinary {
            return Ok("One dispatch card prepared for the user. Nothing queued, sent or started. Ask the user to review it in this desk and confirm Start if available. Do not call another dispatch.".into());
        }
        Ok("Private draft only. Nothing was queued or sent. Do not repeat private details. Ask the user to review the draft in this live desk via :work brief or the browser. Starting another turn or closing this session discards it.".into())
    }

    pub(super) fn finish_private_brief(&self, turn: Recall, answer: String) {
        let Some(proposal) = turn.proposal else {
            return;
        };
        let release = match (turn.device, turn.query, turn.attachment) {
            (None, Some(_), None) if !turn.view.facts && turn.view.topic.is_none() => {
                Release::Desk(turn.view, portfolio::ProposalItems::new(&proposal))
            }
            (Some(device), Some(_), None) => Release::Device(device),
            (None, Some(query), Some(attachment)) if turn.view.facts => Release::Local {
                view: turn.view,
                query,
                selection: sha256_hex(attachment.as_bytes()),
            },
            _ => return,
        };
        *lock(&self.pm_brief) = Some(Draft {
            proposal,
            key: uuid::Uuid::new_v4().simple().to_string(),
            issued: Instant::now(),
            release,
            session: turn.session,
            run: turn.run,
            answer,
        });
    }
}

impl AgentSession {
    /// The regular client poll receives only this flag. Rendering a draft
    /// requires a separate request, just like reading a project question.
    pub fn has_private_brief(&self) -> bool {
        self.has_brief() && !self.has_dispatch_card()
    }

    pub fn has_dispatch_card(&self) -> bool {
        self.has_brief()
            && lock(&self.core.pm_brief)
                .as_ref()
                .is_some_and(|d| matches!(d.release, Release::Desk(..)))
    }

    fn has_brief(&self) -> bool {
        if !self.on_pm_home() || self.is_streaming() || self.is_compacting() {
            return false;
        }
        let session = self.session_id();
        let mut pending = lock(&self.core.pm_brief);
        if pending.as_ref().is_some_and(|d| {
            d.session != session
                || d.run != self.core.run_sequence.load(Ordering::SeqCst)
                || d.issued.elapsed() > Duration::from_secs(300)
        }) {
            pending.take();
        }
        pending.is_some()
    }

    pub fn has_device_brief(&self) -> bool {
        self.has_private_brief()
            && lock(&self.core.pm_brief)
                .as_ref()
                .is_some_and(|d| matches!(d.release, Release::Device(_)))
    }

    /// A matching key is consumed once even if the final recheck fails.
    /// A stale browser cannot erase or confirm a different client's draft.
    fn access_brief<T>(
        &self,
        key: Option<&str>,
        action: impl FnOnce(&Draft, &std::path::Path) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.has_brief() {
            return Err(STALE.into());
        }
        let root = self.core.with_session(portfolio::desk_root).ok_or(STALE)?;
        let mut pending = lock(&self.core.pm_brief);
        let draft = pending
            .as_ref()
            .filter(|d| key.is_none_or(|k| k == d.key))
            .ok_or(STALE)?;
        let current = self.core.with_session(|manager| {
            crate::work_context::work_branch_rev(manager)
                .find(|e| {
                    matches!(
                        e,
                        kiana_session_core::session_manager::SessionEntry::Message(_)
                    )
                })
                .is_some_and(|e| e.id() == draft.answer)
        });
        let result = if current {
            match &draft.release {
                Release::Local {
                    query, selection, ..
                } => memory::with_selection(&root, query, selection, || action(draft, &root)),
                Release::Desk(..) | Release::Device(_) => action(draft, &root),
            }
        } else {
            Err(STALE.into())
        };
        if key.is_some() || result.is_err() {
            pending.take();
        }
        result
    }

    pub fn dispatch_card(&self) -> Result<portfolio::DispatchCard, String> {
        self.access_brief(None, |d, root| {
            let Release::Desk(view, items) = &d.release else {
                return Err(STALE.into());
            };
            let p = &d.proposal;
            let mut card = portfolio::DispatchCard::review_proposal(root, p, &d.key, view, items)?;
            card.suggestion = p.reason.clone();
            if let Some(access) = p.access {
                let label = match access {
                    kiana_pm_core::Access::Read => "只读",
                    kiana_pm_core::Access::Write => "写入",
                    kiana_pm_core::Access::Execute if p.network => "执行并联网",
                    kiana_pm_core::Access::Execute => "执行",
                };
                card.suggestion = Some(format!(
                    "建议权限为{label}，实际权限由项目策略和审批决定。{}",
                    p.reason.as_deref().unwrap_or_default()
                ));
            }
            Ok(card)
        })
    }

    pub fn ticket_card(
        &self,
        id: &str,
        instructions: Option<&str>,
    ) -> Result<portfolio::DispatchCard, String> {
        portfolio::DispatchCard::existing(&self.client_desk()?, id, instructions)
    }

    pub fn acknowledge_delivery(&self, id: &str, state: &str) -> Result<(), String> {
        portfolio::acknowledge(&self.client_desk()?, id, state)
    }

    pub fn resolve_dispatch_card(
        &self,
        card: portfolio::DispatchCard,
        start: bool,
        launch: bool,
    ) -> Result<Option<portfolio::ConfirmedDispatch>, String> {
        if let Some(key) = card.draft.clone() {
            return self.access_brief(Some(&key), |d, root| {
                let Release::Desk(view, _) = &d.release else {
                    return Err(STALE.into());
                };
                start
                    .then(|| card.confirm(root, Some(view), launch))
                    .transpose()
            });
        }
        start
            .then(|| card.confirm(&self.client_desk()?, None, launch))
            .transpose()
    }

    pub fn preview_private_brief(&self) -> Result<Value, String> {
        self.access_brief(None, |d, root| {
            let p = &d.proposal;
            let mut data = json!({"key":d.key,"project":p.project,"objective":p.objective,"origin":p.origin,"delivery":p.delivery,
                "checks":p.acceptance_criteria,"after":p.after,"reason":p.reason,"access":p.access,"network":p.network});
            match &d.release {
                Release::Desk(..) => return Err(STALE.into()),
                Release::Local { view, .. } => {
                    portfolio::preview_dispatch(root, &p.project, &p.after, view)?
                }
                Release::Device(target) => {
                    target.prepare(&self.core, &p.project, &p.remote_objective()?, &p.acceptance_criteria)?;
                    data["device"] = target.device().into();
                }
            }
            Ok(data)
        })
    }

    pub fn resolve_private_brief(&self, key: &str, send: bool) -> Result<Option<String>, String> {
        if !self.has_private_brief() {
            return Err(STALE.into());
        }
        self.access_brief(Some(key), |d, root| {
            if send {
                let Release::Local { view, .. } = &d.release else {
                    return Err(STALE.into());
                };
                d.proposal.queue(root, view).map(Some)
            } else {
                Ok(None)
            }
        })
    }

    /// Consume the exact reviewed proposal under the session lock, then
    /// release all locks before posting. A lost response never retries.
    pub async fn publish_device_brief(&self, key: &str) -> Result<String, String> {
        let post = self.access_brief(Some(key), |d, _| {
            let Release::Device(target) = &d.release else {
                return Err(STALE.into());
            };
            let p = &d.proposal;
            target.prepare(
                &self.core,
                &p.project,
                &p.remote_objective()?,
                &p.acceptance_criteria,
            )
        })?;
        post.publish().await
    }

    pub(crate) async fn private_brief_command(&self, args: &[&str]) -> Result<String, String> {
        match args {
            [] => {
                let mut view = self.preview_private_brief()?;
                let key = view["key"].take();
                view.as_object_mut()
                    .expect("brief projection")
                    .remove("key");
                let key = key.as_str().ok_or(STALE)?;
                if view.get("device").is_some() {
                    return Ok(format!(
                        "跨设备提议尚未发送。发送后账号服务和有权读取频道的设备均可见。\n{}\n确认发到账号频道  :work brief share {key}\n放弃草稿  :work brief discard {key}\n新对话或五分钟后失效。接收端仍须核对和接单。",
                        kiana_json::stringify_native_pretty(&view, 2)
                    ));
                }
                Ok(format!(
                    "本轮调用过个人记忆。以下内容还未进入项目清单。\n{}\n确认加入清单  :work brief send {key}\n放弃草稿  :work brief discard {key}\n新对话或五分钟后失效。确认不启动执行。",
                    kiana_json::stringify_native_pretty(&view, 2)
                ))
            }
            ["share", key] => self
                .publish_device_brief(key)
                .await
                .map(|id| format!("频道已收到 {id}，等待目标设备核对。")),
            [op @ ("send" | "discard"), key] => {
                match self.resolve_private_brief(key, *op == "send")? {
                    Some(id) => Ok(format!("委托 {id} 已进入项目清单，尚未启动执行。")),
                    None => Ok("已放弃草稿。".into()),
                }
            }
            _ => Err("用法 :work brief [send <编号> | share <编号> | discard <编号>]".into()),
        }
    }
}
