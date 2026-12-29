//! 记录一次工具调用改了哪些文件、算在谁头上：来源、写入账本和删除。
use super::*;
use crate::checkpoint::history::ToolFileChange;
use crate::provenance::{FileProvenanceRecord, WorkspaceProvenanceTracker};

struct RewindCapture {
    session: String,
    history_id: String,
    workdir: PathBuf,
}

struct CapturedTool {
    provenance: ToolCapture,
    rewind: Option<RewindCapture>,
}

impl Core {
    pub(super) async fn prepare_tool_capture(
        &self,
        context: &BeforeToolCallContext,
        provenance_parent: Option<&str>,
        lease: Option<&ToolHookLease>,
    ) -> Result<(), String> {
        let history_id = provenance_parent
            .is_none()
            .then(|| self.rewind_history_id(context))
            .flatten();
        if provenance_parent.is_none()
            && let Some(reason) = self.record_tool_dispatch(
                &context.tool_call.id,
                &context.tool_call.name,
                history_id.as_deref(),
            )
        {
            return Err(reason);
        }
        // 第 11 周后半：权限层放行后、真正执行前做私有 git checkpoint（每 turn/目录
        // 最多一次）。只读工具与非 mutating 工具由 is_mutating_tool 过滤。
        self.checkpoint_before_mutating_tool(context)
            .map_err(|error| format!("无法保存回退快照，工具未执行：{error}"))?;
        if let Some(lease) = lease {
            self.begin_tool_provenance(context, provenance_parent, lease, history_id)
                .await;
        }
        Ok(())
    }

    pub(super) fn rewind_history_id(&self, context: &BeforeToolCallContext) -> Option<String> {
        self.continuity.as_ref()?.checkpoint_manager()?;
        if !crate::checkpoint::is_mutating_tool(&context.tool_call.name)
            || !self.with_session(SessionManager::is_persisted)
            || self.settings_manager.get_credentials_store()
                == kiana_config::settings::schema::CredentialsStoreMode::Ephemeral
            || crate::provenance::is_ephemeral_env()
        {
            return None;
        }
        // Mark even a tool that cannot supply local evidence. A missing record then
        // fails closed instead of being mistaken for an older hash-only session.
        Some(uuid::Uuid::new_v4().to_string())
    }

    fn rewind_capture(
        &self,
        tool: &str,
        workdir: &Path,
        history_id: Option<String>,
    ) -> Option<RewindCapture> {
        let history_id = history_id?;
        if !self.tool_is_builtin(tool)
            || self.remote_tools.is_some()
            || workdir.canonicalize().ok()? != Path::new(&self.cwd).canonicalize().ok()?
        {
            return None;
        }
        Some(RewindCapture {
            session: self.session_id(),
            history_id,
            workdir: workdir.to_owned(),
        })
    }
}

pub(in crate::agent_session) struct ProvenanceSink {
    session_id: String,
    storage: Option<PathBuf>,
    tracker: Arc<WorkspaceProvenanceTracker>,
}

impl Core {
    /// 为当前会话构造宿主签发的溯源上下文（绝不信任模型工具参数中的身份字段）。
    pub(super) fn host_provenance_context(
        &self,
        tool_name: &str,
        tool_call_id: &str,
        parent_tool_call_id: Option<&str>,
    ) -> crate::provenance::ProvenanceContext {
        let session_id = self.session_id();
        let work_uid = self
            .active_work_id()
            .and_then(|work_id| self.known_work_uid(work_id))
            .or_else(|| {
                lock(&self.last_context_revision)
                    .as_ref()
                    .and_then(|revision| revision.work_uid.clone())
            });
        let run_id = self.active_work_run_id().unwrap_or_else(|| {
            format!("{session_id}:{}", self.run_sequence.load(Ordering::SeqCst))
        });
        let agent_id = match parent_tool_call_id {
            Some(parent) => format!("subagent:{parent}"),
            None => format!("session:{session_id}"),
        };
        crate::provenance::ProvenanceContext {
            space_id: None,
            session_id: Some(session_id),
            work_uid,
            run_id: Some(run_id),
            agent_id: Some(agent_id),
            task_id: None,
            workflow_node_id: None,
            tool_name: Some(tool_name.to_owned()),
            tool_call_id: Some(tool_call_id.to_owned()),
            decision_id: None,
            evidence_id: None,
            worktree_id: None,
        }
    }

    /// 获取当前工作区的溯源跟踪器；严格遵守 Ephemeral 零落盘约束。
    pub(super) fn provenance_tracker_for(
        &self,
        workdir: &Path,
    ) -> Arc<crate::provenance::WorkspaceProvenanceTracker> {
        let persisted = self.with_session(SessionManager::is_persisted)
            && self.settings_manager.get_credentials_store()
                != kiana_config::settings::schema::CredentialsStoreMode::Ephemeral
            && !crate::provenance::is_ephemeral_env();
        let storage = persisted.then(|| {
            let state_dir = self
                .continuity
                .as_ref()
                .map(|continuity| continuity.options().state_dir.clone())
                .unwrap_or_else(|| self.settings_manager.agent_dir().join("continuity"));
            crate::provenance::FileProvenanceLedger::default_storage_path(&state_dir, workdir)
        });
        let session_id = self.session_id();
        let mut current = lock(&self.provenance_sink);
        if let Some(sink) = current.as_ref()
            && sink.session_id == session_id
            && sink.storage == storage
            && sink.tracker.workdir() == workdir
        {
            return sink.tracker.clone();
        }
        let tracker = match &storage {
            Some(path) => WorkspaceProvenanceTracker::new(workdir, path, true, Default::default()),
            None => WorkspaceProvenanceTracker::new_in_memory(workdir),
        };
        *current = Some(ProvenanceSink {
            session_id,
            storage,
            tracker: tracker.clone(),
        });
        tracker
    }

    /// 溯源跟踪器使用的工作目录：内建文件工具和 `powershell` 固定项目根，
    /// `bash` 按本次 `workdir` 或持久 cwd，其他工具保持原有会话目录。
    fn provenance_workdir_for(&self, tool_name: &str, args: &JsonValue) -> PathBuf {
        let builtin = self.tool_is_builtin(tool_name);
        let project_root = self.permission_project_root();
        if let Some(workdir) =
            Self::permission_shell_workdir(tool_name, builtin, args, &project_root)
        {
            return workdir;
        }
        if builtin && tool_name != "bash" {
            return project_root;
        }
        self.bash_cwd_for_spawn()
    }

    /// 工具执行前的溯源快照钩子（远程工具不扫描本地目录）。
    pub(super) async fn begin_tool_provenance(
        &self,
        context: &BeforeToolCallContext,
        parent_tool_call_id: Option<&str>,
        lease: &ToolHookLease,
        history_id: Option<String>,
    ) {
        if self.remote_tools.is_some() && self.tool_is_builtin(&context.tool_call.name) {
            return;
        }
        let workdir = self.provenance_workdir_for(&context.tool_call.name, &context.args.get());
        let tracker = self.provenance_tracker_for(&workdir);
        let identity = self.host_provenance_context(
            &context.tool_call.name,
            &context.tool_call.id,
            parent_tool_call_id,
        );
        let args = context.args.get();
        let name = context.tool_call.name.clone();
        if !crate::provenance::is_structured_file_tool(&name)
            && !crate::provenance::is_black_box_mutating_tool(&name)
        {
            return;
        }
        let rewind = self.rewind_capture(&name, &workdir, history_id);
        match tokio::task::spawn_blocking(move || CapturedTool {
            provenance: ToolCapture::start(tracker, &name, &args, identity),
            rewind,
        })
        .await
        {
            Ok(capture) => {
                lease.retain(capture);
            }
            Err(error) => kiana_config::logging::log(
                kiana_config::logging::LogLevel::Warn,
                "provenance",
                &format!("workspace capture failed: {error}"),
            ),
        }
    }

    // The matching guard retains the original workspace and identity even if
    // another session has become active before the result arrives.
    pub(super) async fn finish_tool_provenance(
        context: &AfterToolCallContext,
        lease: Option<&ToolHookLease>,
    ) -> (Vec<FileProvenanceRecord>, Option<Vec<ToolFileChange>>) {
        let Some(lease) = lease
            .filter(|lease| lease.get::<CapturedTool>().is_some())
            .cloned()
        else {
            return (Vec::new(), None);
        };
        let (name, args, details, error) = (
            context.tool_call.name.clone(),
            context.args.clone(),
            context.result.details.clone(),
            context.is_error,
        );
        tokio::task::spawn_blocking(move || {
            let mut history = None;
            let records = lease
                .get::<CapturedTool>()
                .map(|capture| {
                    let observed = capture.rewind.as_ref().map(|_| &mut history);
                    capture
                        .provenance
                        .finish(&name, &args, &details, error, observed)
                })
                .unwrap_or_default();
            if let Some(changes) = &mut history
                && let Some(capture) = lease
                    .get::<CapturedTool>()
                    .and_then(|capture| capture.rewind.as_ref())
            {
                verify_write_history(&lease, &name, &capture.workdir, &details, changes);
            }
            (records, history)
        })
        .await
        .unwrap_or_else(|error| {
            kiana_config::logging::log(
                kiana_config::logging::LogLevel::Warn,
                "provenance",
                &format!("workspace delta failed: {error}"),
            );
            (Vec::new(), None)
        })
    }

    /// 工具完成后记录账本与验收证据。关闭 continuity 时仍保留文件溯源。
    pub(super) async fn record_tool_effects(
        &self,
        context: &AfterToolCallContext,
        lease: Option<&ToolHookLease>,
    ) {
        let (provenance_records, history) = Self::finish_tool_provenance(context, lease).await;
        let Some(continuity) = &self.continuity else {
            return;
        };
        if let Some(history) = history
            && let Some(capture) = lease
                .and_then(|lease| lease.get::<CapturedTool>())
                .and_then(|capture| capture.rewind.as_ref())
            && let Some(manager) = continuity.checkpoint_manager()
            && let Err(error) = manager.store_tool_history(
                &capture.workdir,
                &capture.session,
                &capture.history_id,
                history,
            )
        {
            continuity.push_diagnostic(format!("checkpoint history update failed: {error}"));
        }
        let output = tool_result_text(&context.result.content);
        let workdir = self.provenance_workdir_for(&context.tool_call.name, &context.args);
        continuity.record_execution_with_receipt(
            &context.tool_call.name,
            context.args.clone(),
            output,
            receipt_status(context.is_error),
            |record| {
                if self.tool_is_builtin(&context.tool_call.name) {
                    match crate::receipt::ReceiptSigner::load_or_create(
                        &self.settings_manager.agent_dir(),
                    ) {
                        Ok(signer) => {
                            let session_id = self.session_id();
                            let receipt_context = crate::receipt::ReceiptContext::for_session(
                                &session_id,
                                &session_id,
                                &workdir,
                            );
                            record.sign(&signer, &receipt_context, &context.tool_call.id);
                        }
                        Err(error) => continuity
                            .push_diagnostic(format!("tool receipt signing failed: {error}")),
                    }
                }
            },
        );
        let black_box = self.tool_is_builtin(&context.tool_call.name)
            && !crate::provenance::is_structured_file_tool(&context.tool_call.name)
            && crate::provenance::is_black_box_mutating_tool(&context.tool_call.name);
        if context.is_error && !black_box {
            return;
        }
        if !context.is_error {
            self.record_write_ledger(continuity, &workdir, context, &provenance_records);
        }
        if black_box {
            let changes = observed_black_box_changes(&provenance_records);
            continuity.record_observed_tool_changes(&workdir, changes);
        }
    }

    pub(super) fn record_write_ledger(
        &self,
        continuity: &crate::continuity::ContinuityRuntime,
        workdir: &Path,
        context: &AfterToolCallContext,
        provenance_records: &[crate::provenance::FileProvenanceRecord],
    ) {
        let mut ledger_paths = written_paths_from_args(&context.tool_call.name, &context.args);
        for extra in crate::provenance::extract_mutated_paths_from_args(
            &context.tool_call.name,
            &context.args,
        ) {
            if !ledger_paths.iter().any(|existing| existing == &extra) {
                ledger_paths.push(extra);
            }
        }
        for record in provenance_records {
            if record.source == crate::provenance::AttributionSource::RecordedTool
                && record.kind.is_mutation()
                && record.kind != crate::provenance::FileChangeKind::Delete
                && !ledger_paths.iter().any(|existing| existing == &record.path)
            {
                ledger_paths.push(record.path.clone());
            }
        }
        for relative in ledger_paths {
            let path = if Path::new(&relative).is_absolute() {
                PathBuf::from(&relative)
            } else {
                workdir.join(&relative)
            };
            continuity.record_agent_write(workdir, &path);
        }
        if self.tool_is_builtin(&context.tool_call.name) {
            continuity.record_agent_removals(workdir, &context.tool_call.name, &context.args);
        }
    }
}

fn verify_write_history(
    lease: &ToolHookLease,
    name: &str,
    workdir: &Path,
    details: &JsonValue,
    changes: &mut [ToolFileChange],
) {
    if matches!(name, "edit" | "write") {
        let evidence = lease.effect::<kiana_tools::write_evidence::WriteEvidence>();
        for change in changes {
            change.proven &= evidence.is_some_and(|evidence| {
                change.before.as_ref().map(|revision| revision.sha.as_str())
                    == evidence.before_sha.as_deref()
                    && change.after.as_ref().map(|revision| revision.sha.as_str())
                        == Some(evidence.after_sha.as_str())
            });
            change.allow_merge = change.proven;
        }
    } else if name == "apply_patch" {
        for change in changes {
            change.proven &= details["files"].as_array().is_some_and(|files| {
                files.iter().any(|file| {
                    let Some(path) = file["path"].as_str() else {
                        return false;
                    };
                    crate::provenance::normalize_workspace_relative(workdir, Path::new(path))
                        .ok()
                        .as_deref()
                        == Some(change.path.as_str())
                        && file["oldContent"]
                            .as_str()
                            .map(|text| crate::subagent::result::sha256_hex(text.as_bytes()))
                            == change.before.as_ref().map(|revision| revision.sha.clone())
                        && file["newContent"]
                            .as_str()
                            .map(|text| crate::subagent::result::sha256_hex(text.as_bytes()))
                            == change.after.as_ref().map(|revision| revision.sha.clone())
                })
            });
            change.allow_merge = change.proven;
        }
    }
}
