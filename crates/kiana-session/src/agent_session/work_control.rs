//! 将会话拥有的 Work 记录投影到作用域快照，控制状态变化后使旧快照失效。

use super::*;

impl AgentSession {
    /// 返回某个 Work 的最新 Project PM 阶段。读取完整分支中的账本回执，避免从
    /// Home 切回 Work 后因前台投影过滤而把阶段误判为 1。
    pub(crate) fn project_report(
        &self,
        header: &crate::subagent::work_store::WorkHeader,
    ) -> Option<crate::work_context::ProjectReport> {
        self.core
            .with_session(|manager| crate::work_context::project_report(manager, header))
    }

    pub(crate) fn invalidate_work_control_scope(&self) {
        self.core.invalidate_work_scope();
    }

    /// 本会话创建/拥有的 Work header 列表。
    pub async fn work_headers(
        &self,
    ) -> Result<Vec<crate::subagent::work_store::WorkHeader>, String> {
        self.work_engine()
            .list()
            .await
            .map_err(|error| error.to_string())
    }
}

impl WorkScopeSnapshot {
    pub(super) fn add_records(&mut self, records: Vec<crate::work_engine::WorkEngineRecord>) {
        for record in records {
            self.contracts.insert(
                record.uid.0.clone(),
                request_compile::Contract::from_record(&record),
            );
            if let Some(header) = record.legacy {
                if let Some(run) = header.tip_run() {
                    self.checkpoint_runs
                        .insert(record.uid.0.clone(), run.run_id.0.clone());
                }
                let current = record.current.as_ref();
                self.headers.push(crate::work_context::WorkScopeHeader {
                    work_id: header.work_id,
                    work_uid: record.uid.0.clone(),
                    owner_conversation_id: current
                        .map_or(header.owner_conversation_id, |work| work.owner.0.clone()),
                    detached: current.map_or(header.detached, |work| work.detached),
                    created_by: header.created_by,
                });
            } else if let Some(current) = record.current.as_ref() {
                self.current_works.push(current.clone());
            }
            if let Some(current) = record.current {
                self.checkpoint_runs.remove(record.uid.as_str());
                if let Some(run) = current
                    .active_run
                    .or_else(|| current.run_terminal.map(|terminal| terminal.run_id))
                {
                    self.checkpoint_runs.insert(record.uid.0, run.0);
                }
            }
        }
    }
}

// Register before writing Running so recovery never mistakes a new live Run for an orphan.
pub(super) fn register_live_run(
    options: &crate::subagent::WorkOptions,
    session_id: &str,
    request: &crate::subagent::WorkRequest,
    cancel: tokio_util::sync::CancellationToken,
) -> (
    Option<crate::subagent::work_store::WorkLiveGuard>,
    Option<crate::work_engine::WorkRuntime>,
) {
    use crate::subagent::work_store::WorkLiveGuard;
    use crate::work_engine::WorkRuntime;
    if options.store.is_none() {
        return (None, None);
    }
    (
        Some(WorkLiveGuard::register(
            session_id,
            request.work_id,
            &request.run_id,
        )),
        WorkRuntime::register(session_id, request.work_id, &request.run_id, cancel),
    )
}

pub(super) fn attach_worker(
    runtime: &crate::subagent::SubagentRuntime,
    session_id: &str,
    request: &crate::subagent::WorkRequest,
    sink: Option<Arc<dyn crate::subagent::WorkEventSink>>,
) {
    let control = crate::work_engine::control::RuntimeControl::find(
        session_id,
        request.work_id,
        &request.run_id,
    );
    if let Some(control) = control.as_ref() {
        let _ = runtime.work_control.set(Arc::clone(control));
    }
    if control.is_some() || sink.is_some() {
        runtime.set_on_agent_ready(Arc::new(move |agent| {
            if let Some(control) = &control {
                control.attach_worker(agent.clone());
            }
            if let Some(sink) = &sink {
                sink.attach_worker_agent(agent);
            }
        }));
    }
}

impl Core {
    pub(super) async fn attach_work_projection(
        &self,
        context: &mut AgentContext,
        model: &Model,
        scoped: &crate::work_context::ScopedProjection,
    ) {
        let before = context.messages.len();
        self.attach_active_work_context(context, scoped.work_id, scoped.work_uid.as_deref())
            .await;
        let mut extras = context.messages.split_off(before);
        self.compiler.pin_work_attachment(scoped, &extras);
        let home = if self.on_pm_home()
            && !self.desk_view().is_some_and(|view| view.topic.is_some())
            && let Some(AgentMessage::Standard(Message::User(user))) = extras.last()
            && let UserContent::Text(snapshot) = &user.content
            && snapshot.starts_with("<pm-home ")
        {
            let text = snapshot.clone();
            extras.pop();
            Some(text)
        } else {
            None
        };
        self.append_request_notes(context, scoped, home);
        let split = context.messages.len();
        context.messages.extend(extras);
        if self.on_pm_home() {
            self.attach_personal_recall(context, model);
            // Other recall, personal topics and revocable account details
            // remain ephemeral and are never recorded as durable inbox notes.
            let added = context.messages.len() - split;
            if added != 0
                && self.in_personal_workspace()
                && let Some(input) = context.messages[..split]
                    .iter()
                    .rposition(|m| matches!(m, AgentMessage::Standard(Message::User(_))))
            {
                context.messages[input..].rotate_right(added);
            }
        }
    }

    fn attach_home_summary(
        &self,
        context: &mut AgentContext,
        headers: Vec<crate::subagent::work_store::WorkHeader>,
        view: Option<&crate::personal_home::portfolio::DeskView>,
    ) {
        let engagement = self.settings_manager.get_work_engagement_settings();
        let attachment = self.with_session(|manager| {
            crate::work_context::home_attachment(headers, manager, engagement, view)
        });
        context
            .messages
            .push(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(attachment),
                timestamp: now_ms(),
            })));
    }

    /// 在请求副本中使用与状态查询相同的账本视图。摘要缺失时保留原有作用域。
    async fn attach_active_work_context(
        &self,
        context: &mut AgentContext,
        active_work: Option<crate::subagent::WorkId>,
        active_uid: Option<&str>,
    ) {
        let home = active_work.is_none() && active_uid.is_none() && self.on_pm_home();
        if !home && active_work.is_none() && active_uid.is_none() {
            return;
        }
        let desk = if home { self.desk_view() } else { None };
        if desk.as_ref().is_some_and(|v| v.topic.is_some()) {
            // A personal topic, agenda or device request has its own scope. Do
            // not mix in Work headers, reviewed checks or account notes.
            self.attach_home_summary(context, Vec::new(), desk.as_ref());
            return;
        }
        let Some(continuity) = self.continuity.as_ref() else {
            return;
        };
        let Some(store) = continuity.work_store() else {
            return;
        };
        let session_id = self.session_id();
        let records = match crate::work_engine::records::read_records(store, &session_id).await {
            Ok(records) => records,
            Err(error) => {
                continuity.push_diagnostic(format!("active Work context is unavailable: {error}"));
                return;
            }
        };
        if home {
            self.attach_home_work_context(context, records, &session_id, desk.as_ref());
            return;
        }
        let Some(record) = records.into_iter().find(|record| {
            active_uid.is_none_or(|uid| record.uid.as_str() == uid)
                && active_work
                    .is_none_or(|id| record.legacy.as_ref().is_some_and(|w| w.work_id == id))
        }) else {
            return;
        };
        self.attach_selected_work_context(context, &session_id, &record);
    }

    fn attach_home_work_context(
        &self,
        context: &mut AgentContext,
        records: Vec<crate::work_engine::WorkEngineRecord>,
        session_id: &str,
        desk: Option<&crate::personal_home::portfolio::DeskView>,
    ) {
        if let Some(reviewed) = self.reviewed_pm_checks() {
            push_user_context(context, reviewed);
        }
        if let Some(history) = self.pm_history() {
            push_user_context(context, history);
        }
        let headers = records
            .iter()
            .filter(|record| record.is_writable_by(session_id))
            .filter_map(|record| record.projected_header())
            .collect();
        // Reports are written while a Work is focused. Read the branch's
        // bounded custom receipts directly so returning to Home can still
        // show the latest phase without importing that Work's transcript.
        self.attach_home_summary(context, headers, desk);
    }

    fn attach_selected_work_context(
        &self,
        context: &mut AgentContext,
        session_id: &str,
        record: &crate::work_engine::WorkEngineRecord,
    ) {
        let mut text = if let Some(header) = record.projected_header() {
            if self.is_pm() && record.is_writable_by(session_id) {
                self.board_attachment(&header)
            } else {
                match header.tip_run() {
                    Some(run) => {
                        crate::work_context::work_context_attachment_with_header(run, Some(&header))
                    }
                    None => crate::work_context::work_header_attachment(&header),
                }
            }
        } else if let Some(current) = record.current.as_ref() {
            crate::work_context::current_work_attachment(current)
        } else {
            return;
        };
        if self.remote_tools.is_none()
            && record.is_writable_by(session_id)
            && let Some(header) = record.projected_header()
            && let Some(handoff) = crate::work_engine::rework_handoff::project(
                &header,
                std::path::Path::new(&self.cwd),
                &self.settings_manager.agent_dir(),
                self.artifact_store().as_deref(),
            )
        {
            text.push_str("\n\n");
            text.push_str(&crate::work_engine::rework_handoff::prompt(&handoff));
        }
        if let Some(reviewed) = self.reviewed_pm_checks_for_work(record) {
            push_user_context(context, reviewed);
        }
        // P2/D4：Work 内容是 user_data，不提升为 system。
        push_user_context(context, text);
    }

    fn reviewed_pm_checks_for_work(
        &self,
        record: &crate::work_engine::WorkEngineRecord,
    ) -> Option<String> {
        let context = record.check_context();
        self.reviewed_pm_checks_for(
            &record.check_acceptance_criteria(),
            context.workdir.as_deref(),
            context.workspace_revision.as_deref(),
        )
    }
}

fn push_user_context(context: &mut AgentContext, text: String) {
    context
        .messages
        .push(AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text),
            timestamp: now_ms(),
        })));
}

impl AgentSession {
    pub(crate) fn has_local_work_history(&self) -> bool {
        self.core.remote_tools.is_none()
    }
}
