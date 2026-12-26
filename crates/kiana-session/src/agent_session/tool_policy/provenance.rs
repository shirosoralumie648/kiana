//! 记录一次工具调用改了哪些文件、算在谁头上：来源、写入账本和删除。
use super::*;
use crate::provenance::WorkspaceProvenanceTracker;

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
        match tokio::task::spawn_blocking(move || {
            ToolCapture::start(tracker, &name, &args, identity)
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
    ) -> Vec<crate::provenance::FileProvenanceRecord> {
        let Some(lease) = lease
            .filter(|lease| lease.get::<ToolCapture>().is_some())
            .cloned()
        else {
            return Vec::new();
        };
        let (name, args, details, error) = (
            context.tool_call.name.clone(),
            context.args.clone(),
            context.result.details.clone(),
            context.is_error,
        );
        tokio::task::spawn_blocking(move || {
            lease
                .get::<ToolCapture>()
                .map(|capture| capture.finish(&name, &args, &details, error))
                .unwrap_or_default()
        })
        .await
        .unwrap_or_else(|error| {
            kiana_config::logging::log(
                kiana_config::logging::LogLevel::Warn,
                "provenance",
                &format!("workspace delta failed: {error}"),
            );
            Vec::new()
        })
    }

    /// 工具完成后记录账本与验收证据。关闭 continuity 时仍保留文件溯源。
    pub(super) async fn record_tool_effects(
        &self,
        context: &AfterToolCallContext,
        lease: Option<&ToolHookLease>,
    ) {
        let provenance_records = Self::finish_tool_provenance(context, lease).await;
        let Some(continuity) = &self.continuity else {
            return;
        };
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
