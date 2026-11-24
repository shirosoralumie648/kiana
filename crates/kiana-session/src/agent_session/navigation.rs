//! 提供会话树导航、统计、上下文、导出和替换会话上下文。
//! 会话前端和扩展通过这些方法访问历史分支与上下文。

use super::*;
use helpers::ai_thinking_level;
use kiana_ai::types::Usage;
use kiana_compaction::branch_summarization::{
    GenerateBranchSummaryOptions, collect_entries_for_branch_summary, generate_branch_summary,
};
use kiana_ext_api::events::{SessionTreeEvent, SessionTreeEventType};
use kiana_session_core::session_export::export_session_to_jsonl;
use replaced_context::SessionReplacedContext;

impl AgentSession {
    // -- 树导航 -------------------------------------------------------------

    /// `navigateTree(targetId, options?)`：把会话 leaf 移到目标条目（新建分支），可选地
    /// 对被放弃的分支生成摘要。流程：状态检查（流式/压缩中拒绝）→ 目标存在性 → 收集
    /// 待摘要条目 → `session_before_tree` 扩展事件（可取消、可提供摘要/指令/标签）→
    /// 默认摘要（`generate_branch_summary`，可中止/失败）→ `branch_with_summary` 或
    /// `branch`/`resetLeaf` 落盘 → 重建上下文与工具 → 发 `session_tree`。摘要结果为空
    /// 字符串时按 TS 的 truthiness 处理（视为没有摘要）。所有 `SessionManager` 写入失败
    /// 都会作为错误返回（TS 同样没有 catch）。
    pub async fn navigate_tree(
        &self,
        target_id: String,
        options: NavigateTreeOptions,
    ) -> Result<TreeNavigationResult, AgentSessionError> {
        if self.core.is_streaming_active() {
            return Err(AgentSessionError::TreeWhileStreaming);
        }
        if self.core.is_compacting() {
            return Err(AgentSessionError::TreeWhileCompacting);
        }
        let old_leaf_id = self
            .core
            .with_session(|manager| manager.get_leaf_id().map(str::to_string));
        if Some(target_id.as_str()) == old_leaf_id.as_deref() {
            return Ok(TreeNavigationResult {
                cancelled: false,
                ..Default::default()
            });
        }
        if options.summarize == Some(true) && self.core.current_model().is_none() {
            return Err(AgentSessionError::NoModelForSummarization);
        }
        let target_entry = self
            .core
            .with_session(|manager| manager.get_entry(&target_id).cloned());
        let Some(target_entry) = target_entry else {
            return Err(AgentSessionError::EntryNotFound { id: target_id });
        };

        let collected = {
            let manager = lock(&self.core.session_manager);
            collect_entries_for_branch_summary(&*manager, old_leaf_id.as_deref(), &target_id)
        };
        let mut custom_instructions = options.custom_instructions.clone();
        let mut replace_instructions = options.replace_instructions;
        let mut label = options.label.clone();
        let preparation = kiana_ext_api::events::TreePreparation {
            target_id: target_id.clone(),
            old_leaf_id: old_leaf_id.clone(),
            common_ancestor_id: collected.common_ancestor_id.clone(),
            entries_to_summarize: collected.entries.clone(),
            user_wants_summary: options.summarize.unwrap_or(false),
            custom_instructions: custom_instructions.clone(),
            replace_instructions,
            label: label.clone(),
        };
        let token = CancellationToken::new();
        *lock(&self.core.branch_summary_abort) = Some(token.clone());
        let outcome: Result<TreeNavigationResult, AgentSessionError> = async {
            let mut extension_summary: Option<kiana_ext_api::events::TreeSummary> = None;
            let mut from_extension = false;
            if let Some(runner) = self.core.runner()
                && runner.has_handlers("session_before_tree")
            {
                let result = runner
                    .emit(ExtensionEvent::Session(SessionEvent::BeforeTree(
                        kiana_ext_api::events::SessionBeforeTreeEvent {
                            event_type:
                                kiana_ext_api::events::SessionBeforeTreeEventType::SessionBeforeTree,
                            preparation: preparation.clone(),
                            signal: token.clone(),
                        },
                    )))
                    .await;
                if let Ok(Some(ExtensionEventResult::SessionBeforeTree(result))) = result {
                    if result.cancel == Some(true) {
                        return Ok(TreeNavigationResult {
                            cancelled: true,
                            ..Default::default()
                        });
                    }
                    if result.summary.is_some() && options.summarize == Some(true) {
                        extension_summary = result.summary;
                        from_extension = true;
                    }
                    if result.custom_instructions.is_some() {
                        custom_instructions = result.custom_instructions;
                    }
                    if result.replace_instructions.is_some() {
                        replace_instructions = result.replace_instructions;
                    }
                    if result.label.is_some() {
                        label = result.label;
                    }
                }
            }

            let mut summary_text: Option<String> = None;
            let mut summary_details: Option<serde_json::Value> = None;
            let mut summary_usage: Option<Usage> = None;
            if options.summarize == Some(true)
                && !collected.entries.is_empty()
                && extension_summary.is_none()
            {
                let Some(model) = self.core.current_model() else {
                    return Err(AgentSessionError::NoModelForSummarization);
                };
                let auth = self
                    .core
                    .summarization_request_auth(model, Some(token.clone()))
                    .await?;
                let branch_settings = self.core.settings_manager.get_branch_summary_settings();
                let result = generate_branch_summary(
                    &collected.entries,
                    &GenerateBranchSummaryOptions {
                        model: auth.model.clone(),
                        api_key: auth.api_key.clone(),
                        headers: auth.headers.clone(),
                        env: auth.env.clone(),
                        signal: abort_scope_from_token(&token),
                        custom_instructions: custom_instructions.clone(),
                        replace_instructions,
                        reserve_tokens: Some(branch_settings.reserve_tokens as u64),
                        stream_fn: Some(self.core.attested_stream_fn(
                            crate::work_context::RequestPurpose::BranchSummary,
                        )),
                        retry: Some(self.core.retry_policy()),
                        callbacks: Some(self.core.summarization_retry_callbacks(
                            SummarizationRetrySource::BranchSummary,
                            None,
                        )),
                    },
                )
                .await
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
                if result.aborted == Some(true) {
                    return Ok(TreeNavigationResult {
                        cancelled: true,
                        aborted: Some(true),
                        ..Default::default()
                    });
                }
                if let Some(error) = result.error {
                    return Err(AgentSessionError::other(error));
                }
                summary_text = result.summary;
                summary_usage = result.usage;
                summary_details = Some(serde_json::json!({
                    "readFiles": result.read_files.unwrap_or_default(),
                    "modifiedFiles": result.modified_files.unwrap_or_default(),
                }));
            } else if let Some(extension_summary) = extension_summary {
                summary_text = Some(extension_summary.summary);
                summary_details = extension_summary.details;
                summary_usage = extension_summary.usage;
            }

            let (new_leaf_id, editor_text) = match &target_entry {
                SessionEntry::Message(entry) if entry.message.role() == "user" => (
                    entry.parent_id.clone(),
                    Some(agent_message_text(&entry.message)),
                ),
                SessionEntry::CustomMessage(entry) => (
                    entry.parent_id.clone(),
                    Some({
                        // TS: `contentText(targetEntry.content, "")`。
                        let mut object = IndexMap::new();
                        object.insert("content".to_string(), entry.content.clone());
                        agent_message_text(&AgentMessage::Custom(Box::new(object)))
                    }),
                ),
                _ => (Some(target_id.clone()), None),
            };

            let mut summary_entry = None;
            // TS 用 truthiness 判断：空字符串等同于没有摘要（不建 branch_summary 条目，
            // 标签留在目标条目上，session_tree 的 fromExtension 为 undefined）。
            if let Some(summary_text) = summary_text.filter(|text| !text.is_empty()) {
                // TS 的这些 SessionManager 调用没有 catch：写失败会 reject navigateTree。
                let summary_id = self
                    .core
                    .with_session_mut(|manager| {
                        manager.branch_with_summary(
                            new_leaf_id.as_deref(),
                            &summary_text,
                            summary_details.clone(),
                            Some(from_extension),
                            summary_usage.clone(),
                        )
                    })
                    .map_err(|error| AgentSessionError::other(error.to_string()))?;
                summary_entry = self
                    .core
                    .with_session(|manager| manager.get_entry(&summary_id).cloned());
                if let Some(label) = &label {
                    self.core
                        .with_session_mut(|manager| {
                            manager.append_label_change(&summary_id, Some(label))
                        })
                        .map_err(|error| AgentSessionError::other(error.to_string()))?;
                }
            } else if new_leaf_id.is_none() {
                // `resetLeaf()` 只改内存 leaf（不落盘）。
                self.core.with_session_mut(|manager| manager.reset_leaf());
            } else if let Some(new_leaf_id) = &new_leaf_id {
                self.core
                    .with_session_mut(|manager| manager.branch(new_leaf_id))
                    .map_err(|error| AgentSessionError::other(error.to_string()))?;
            }
            if let (Some(label), None) = (&label, &summary_entry) {
                self.core
                    .with_session_mut(|manager| {
                        manager.append_label_change(&target_id, Some(label))
                    })
                    .map_err(|error| AgentSessionError::other(error.to_string()))?;
            }
            self.core.refresh_finalized_context();
            self.restore_tools_from_transcript(&[]);
            if let Some(runner) = self.core.runner() {
                let new_leaf = self
                    .core
                    .with_session(|manager| manager.get_leaf_id().map(str::to_string));
                let _ = runner
                    .emit(ExtensionEvent::Session(SessionEvent::Tree(
                        SessionTreeEvent {
                            event_type: SessionTreeEventType::SessionTree,
                            new_leaf_id: new_leaf,
                            old_leaf_id: old_leaf_id.clone(),
                            summary_entry: summary_entry.as_ref().and_then(|entry| match entry {
                                SessionEntry::BranchSummary(summary) => Some(summary.clone()),
                                _ => None,
                            }),
                            from_extension: summary_entry.as_ref().map(|_| from_extension),
                        },
                    )))
                    .await;
            }
            Ok(TreeNavigationResult {
                editor_text,
                cancelled: false,
                aborted: None,
                summary_entry,
            })
        }
        .await;
        *lock(&self.core.branch_summary_abort) = None;
        self.core.resolve_idle_wait_if_idle();
        outcome
    }

    /// `getUserMessagesForForking()`。
    pub fn get_user_messages_for_forking(&self) -> Vec<(String, String)> {
        let mut result = Vec::new();
        for entry in self.core.with_session(SessionManager::get_entries) {
            if let SessionEntry::Message(entry) = entry {
                if entry.message.role() != "user" {
                    continue;
                }
                let text = agent_message_text(&entry.message);
                if !text.is_empty() {
                    result.push((entry.id, text));
                }
            }
        }
        result
    }

    // -- 统计 / 上下文 ------------------------------------------------------

    /// `getSessionStats()`。
    pub fn get_session_stats(&self) -> SessionStats {
        self.core.get_session_stats_inner()
    }

    /// `getContextUsage()`。
    pub fn get_context_usage(&self) -> Option<kiana_ext_api::types::ContextUsage> {
        self.core.get_context_usage_inner()
    }

    /// `exportToHtml(outputPath?, options?)`。
    pub fn export_to_html(
        &self,
        output_path: Option<String>,
        options: Option<ExportThemeOptions>,
    ) -> Result<String, AgentSessionError> {
        let theme_name = options
            .as_ref()
            .and_then(|options| options.theme_name.clone())
            .filter(|name| kiana_theme::theme::get_theme_by_name(name).is_some())
            .or_else(|| {
                self.core
                    .settings_manager
                    .get_theme()
                    .filter(|name| kiana_theme::theme::get_theme_by_name(name).is_some())
            });
        let state = self.core.agent.state();
        let tools: Vec<kiana_export::ExportToolInfo> = state
            .tools
            .iter()
            .map(|tool| kiana_export::ExportToolInfo {
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: tool.parameters.clone(),
            })
            .collect();
        let export_state = kiana_export::ExportSessionState {
            system_prompt: Some(state.system_prompt),
            tools: Some(tools),
        };
        // TS 直接把**实时** SessionManager 交给导出：会话文件、名称、leaf 与持久化状态
        // 都来自它（内存会话则按 TS 报错）。同时构造扩展工具渲染器。
        let core = Arc::downgrade(&self.core);
        let runner = self.core.runner();
        let get_tool_renderers: kiana_export::GetToolRenderersFn = Arc::new(move |name: &str| {
            let base = || -> Option<kiana_ext_api::tool_types::ToolRenderers> {
                let core = core.upgrade()?;
                let definition = lock(&core.tool_definitions)
                    .get(name)
                    .map(|entry| entry.definition.clone())?;
                Some(kiana_ext_api::tool_types::ToolRenderers {
                    render_shell: definition.render_shell,
                    render_call: definition.render_call.clone(),
                    render_result: definition.render_result.clone(),
                })
            };
            match &runner {
                Some(runner) => runner.resolve_tool_renderers(name, &base),
                None => base(),
            }
        });
        let theme = kiana_theme::theme::current_theme()
            .or_else(|| kiana_theme::theme::get_theme_by_name("dark"))
            .ok_or_else(|| AgentSessionError::other("No theme available"))?;
        let mut renderer =
            kiana_export::create_tool_html_renderer(kiana_export::ToolHtmlRendererDeps {
                get_tool_renderers,
                theme,
                cwd: self.core.session_cwd(),
                width: None,
            });
        // 导出器会在同步渲染扩展工具时回调会话 API（`kiana.getSessionName()` 等）。
        // 如果此时仍持有 `core.session_manager` 的锁，回调会在同一线程再次加锁并死锁。
        // 导出是只读操作，先克隆一份会话快照、释放锁，再把快照交给导出器。
        let manager = {
            let guard = lock(&self.core.session_manager);
            guard.clone()
        };
        kiana_export::export_session_to_html(
            &manager,
            Some(&export_state),
            Some(kiana_export::ExportOptions {
                output_path,
                theme_name,
                tool_renderer: Some(&mut renderer),
            }),
        )
        .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    /// `exportToJsonl(outputPath?)`。
    pub fn export_to_jsonl(
        &self,
        output_path: Option<String>,
    ) -> Result<String, AgentSessionError> {
        let guard = lock(&self.core.session_manager);
        export_session_to_jsonl(&guard, output_path.as_deref(), None)
            .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    /// `summarizeForBugReport(options)`。
    pub async fn summarize_for_bug_report(
        &self,
        hint: Option<String>,
        signal: CancellationToken,
    ) -> Result<String, AgentSessionError> {
        let Some(model) = self.core.current_model() else {
            return Err(AgentSessionError::other("No model selected"));
        };
        let auth = self
            .core
            .summarization_request_auth(model, Some(signal.clone()))
            .await?;
        let stream_fn = self
            .core
            .attested_stream_fn(crate::work_context::RequestPurpose::BugReport);
        kiana_resources::bug_report::generate_bug_report_summary(
            kiana_resources::bug_report::GenerateBugReportSummaryOptions {
                messages: &self.core.agent.messages(),
                hint,
                model: &auth.model,
                api_key: auth.api_key,
                headers: auth.headers,
                env: auth.env,
                signal: Some(signal),
                thinking_level: ai_thinking_level(auth.thinking_level),
                stream_fn: Some(stream_fn),
                retry: Some(self.core.retry_policy()),
                session_id: Some(self.core.session_id()),
            },
        )
        .await
        .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    /// `getLastAssistantText()`。
    pub fn get_last_assistant_text(&self) -> Option<String> {
        self.core.get_last_assistant_text_inner()
    }

    /// `createReplacedSessionContext()`。
    pub fn create_replaced_session_context(
        &self,
    ) -> Arc<dyn kiana_ext_api::types::ReplacedSessionContextApi> {
        let inner = match self.core.runner() {
            Some(runner) => runner.create_command_context(),
            None => unreachable!("extension runner is installed"),
        };
        Arc::new(SessionReplacedContext {
            inner,
            core: Arc::downgrade(&self.core),
        })
    }
}
