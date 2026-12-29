use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::amendments::{Reviewed, review};
use super::{
    ClaimOutcome, DAY_MS, ExtractionDraft, ExtractionJob, ExtractionOutcome, ExtractionState,
    ExtractionStateStore, ExtractionStatus, NoHooks, Phase1Extractor, Phase2Consolidator,
    RawMemory, SessionCandidate, SessionProgress, SessionSource, StateCommit, check_daily_budget,
    now_millis, plan_extraction,
};
use crate::config::MemoryConfig;
use crate::error::{MemoryError, MemoryResult};
use crate::presentation::extraction_lease_message;
use crate::redact::{RedactionSummary, redact_secrets};
use crate::service::{MemoryService, WriteSource};

impl<'a> ExtractionJob<'a> {
    /// 构造，owner 使用进程 id + 时间。
    pub fn new(
        service: &'a MemoryService,
        state: Arc<dyn ExtractionStateStore>,
        source: &'a dyn SessionSource,
        extractor: &'a dyn Phase1Extractor,
        consolidator: &'a dyn Phase2Consolidator,
        config: &'a MemoryConfig,
    ) -> Self {
        Self {
            service,
            state,
            source,
            extractor,
            consolidator,
            config,
            current_session_id: None,
            owner: default_owner(),
            hooks: &NoHooks,
        }
    }

    /// 用当前时间运行。
    pub async fn run(&self) -> MemoryResult<ExtractionOutcome> {
        self.run_at(now_millis()).await
    }

    /// 用指定时间运行（测试注入时钟）。
    pub async fn run_at(&self, now_ms: u64) -> MemoryResult<ExtractionOutcome> {
        if !self.config.auto_extraction_enabled()
            || !self.service.store().config().auto_extraction_enabled()
        {
            let mut outcome = empty_outcome(ExtractionStatus::SkippedDisabled);
            outcome
                .errors
                .push(MemoryError::ExtractionDisabled.to_string());
            return Ok(outcome);
        }
        let extraction = &self.config.extraction;
        let claim = self
            .state
            .claim_at(now_ms, &self.owner, extraction.lease_ttl_ms)?;
        let revision = match claim {
            ClaimOutcome::Busy { lease } => {
                let mut outcome = empty_outcome(ExtractionStatus::SkippedLeaseBusy);
                outcome
                    .errors
                    .push(extraction_lease_message(lease.expires_at_ms, now_ms));
                return Ok(outcome);
            }
            ClaimOutcome::Claimed { revision, .. } => revision,
        };
        let state = match self.state.load() {
            Ok(state) => state,
            Err(error) => {
                // claim 已持久化 lease；load 失败也必须释放，否则后续抽取会被阻塞到
                // TTL 过期。
                let _ = self.state.release(&self.owner);
                return Err(error);
            }
        };
        if state.consecutive_failures >= extraction.max_consecutive_failures {
            self.state.release(&self.owner)?;
            let mut outcome = empty_outcome(ExtractionStatus::SkippedRetry);
            outcome.errors.push(
                MemoryError::RetryExhausted {
                    attempts: state.consecutive_failures,
                    last_error: state
                        .last_error
                        .clone()
                        .unwrap_or_else(|| "details unavailable".into()),
                }
                .to_string(),
            );
            return Ok(outcome);
        }
        if let Err(error) = check_daily_budget(&state, extraction, now_ms) {
            self.state.release(&self.owner)?;
            let mut outcome = empty_outcome(ExtractionStatus::SkippedBudget);
            outcome.errors.push(error.to_string());
            return Ok(outcome);
        }

        self.run_claimed(now_ms, revision, &state).await
    }

    async fn run_claimed(
        &self,
        now_ms: u64,
        revision: u64,
        state: &ExtractionState,
    ) -> MemoryResult<ExtractionOutcome> {
        let candidates = match self.source.scan_sessions().await {
            Ok(candidates) => candidates,
            Err(error) => {
                // 扫描错误也必须计入连续失败，否则目录权限/损坏文件会让每次启动都
                // 重新尝试，永远到不了 `max_consecutive_failures` 的退避。
                let message = redact_secrets(&error.to_string()).text;
                let commit = StateCommit {
                    consecutive_failures: state.consecutive_failures.saturating_add(1),
                    last_error: Some(message),
                    ..StateCommit::default()
                };
                let _ = self.commit_state(revision, now_ms, commit);
                return Err(error);
            }
        };
        let sessions_seen = candidates.len();
        let plan = plan_extraction(
            candidates,
            state,
            now_ms,
            self.current_session_id.as_deref(),
            &self.config.extraction,
        );
        let skipped = plan.skipped;
        if plan.selected.is_empty() {
            let committed_revision = if state.consecutive_failures > 0 {
                Some(
                    self.commit_state(revision, now_ms, StateCommit::default())?
                        .revision,
                )
            } else {
                self.state.release(&self.owner)?;
                None
            };
            let mut outcome = empty_outcome(ExtractionStatus::NoSessions);
            outcome.sessions_seen = sessions_seen;
            outcome.skipped = skipped;
            outcome.revision = committed_revision;
            outcome.watermark_ms = state.watermark_ms;
            return Ok(outcome);
        }

        let generation = self
            .service
            .store()
            .deletion_generation()
            .inspect_err(|_| {
                let _ = self.state.release(&self.owner);
            })?;
        let ProcessedSessions {
            entries_written,
            unmerged_updates,
            mut errors,
            last_synopsis,
            mut redactions,
            commit,
        } = self.process_sessions(&plan.selected, state, now_ms).await?;

        if !last_synopsis.trim().is_empty() {
            match self.service.write_summary(
                &last_synopsis,
                WriteSource::Extraction,
                now_ms,
                generation,
            ) {
                Ok(summary) => redactions.merge(summary),
                Err(error) => {
                    let _ = self.state.release(&self.owner);
                    return Err(error);
                }
            }
        }

        let sessions_processed = commit.processed_delta as usize;
        let bytes_written = commit.bytes_delta;
        let committed = self.commit_state(revision, now_ms, commit)?;
        errors.extend(redactions.notice());
        Ok(ExtractionOutcome {
            status: if sessions_processed > 0 {
                ExtractionStatus::Extracted
            } else {
                ExtractionStatus::Failed
            },
            sessions_seen,
            sessions_processed,
            entries_written,
            unmerged_updates,
            bytes_written,
            skipped,
            errors,
            revision: Some(committed.revision),
            watermark_ms: committed.watermark_ms,
        })
    }

    fn commit_state(
        &self,
        revision: u64,
        now_ms: u64,
        commit: StateCommit,
    ) -> MemoryResult<ExtractionState> {
        let result = self.state.commit(&self.owner, revision, now_ms, commit);
        if result.is_err() {
            let _ = self.state.release(&self.owner);
        }
        result
    }

    async fn process_sessions(
        &self,
        selected: &[SessionCandidate],
        state: &ExtractionState,
        now_ms: u64,
    ) -> MemoryResult<ProcessedSessions> {
        let mut result = ProcessedSessions::default();
        let day = now_ms / DAY_MS;
        for candidate in selected {
            let progress = match self.process_session(&candidate.session_id).await {
                Ok((entries, bytes, synopsis, redactions, skipped_updates)) => {
                    result.unmerged_updates += skipped_updates;
                    if skipped_updates > 0 {
                        let warning = format!(
                            "{skipped_updates} memory update(s) not merged: missing evidence, changed target or unavailable content"
                        );
                        result.errors.push(warning);
                        // Never publish an uncommitted or stale model synopsis.
                        result.last_synopsis.clear();
                    }
                    result.entries_written += entries;
                    result.redactions.merge(redactions);
                    result.commit.bytes_delta = result.commit.bytes_delta.saturating_add(bytes);
                    result.commit.processed_delta += 1;
                    result.commit.watermark_ms = candidate.modified_ms;
                    result.commit.watermark_session = Some(candidate.session_id.clone());
                    if entries > 0 || !synopsis.trim().is_empty() {
                        result.last_synopsis = synopsis;
                    }
                    // 模拟崩溃：故意不 release lease、不 commit 进度。
                    self.hooks.before_commit(&candidate.session_id)?;
                    SessionProgress::Processed {
                        modified_ms: candidate.modified_ms,
                    }
                }
                Err(error) => {
                    result.errors.push(redact_secrets(&error).text);
                    SessionProgress::Failed {
                        modified_ms: candidate.modified_ms,
                        day,
                        attempts: state
                            .failed_attempts_today(candidate, day)
                            .saturating_add(1),
                        previous_success_ms: state.last_success_ms(&candidate.session_id),
                    }
                }
            };
            result
                .commit
                .session_progress
                .insert(candidate.session_id.clone(), progress);
        }
        result.commit.runs_delta = u32::from(result.commit.processed_delta > 0);
        result.commit.last_error = result.errors.last().cloned();
        Ok(result)
    }

    async fn process_session(
        &self,
        session_id: &str,
    ) -> Result<(usize, u64, String, RedactionSummary, usize), String> {
        let (revision, manifest, retired) = self
            .service
            .store()
            .scan_for_extraction()
            .map_err(|e| format!("manifest {session_id}: {e}"))?;
        if manifest.truncated
            || !manifest.errors.is_empty()
            || manifest.scanned_files != manifest.entries.len()
        {
            // Missing headers invalidate both unique-name lookup and provisional ids.
            return Ok((0, 0, String::new(), RedactionSummary::default(), 1));
        }
        let existing = manifest.entries;
        let transcript = self
            .source
            .load_timed_session(session_id)
            .await
            .map_err(|error| format!("load {session_id}: {error}"))?;
        let draft = self
            .extractor
            .extract_timed(&transcript)
            .await
            .map_err(|error| format!("extract {session_id}: {error}"))?;
        let mut redactions = RedactionSummary::default();
        let draft = redact_draft(draft, &mut redactions);
        let plan = self
            .consolidator
            .consolidate(&existing, &draft)
            .await
            .map_err(|error| format!("consolidate {session_id}: {error}"))?;
        let synopsis = if plan.synopsis.trim().is_empty() {
            draft.synopsis
        } else {
            plan.synopsis.clone()
        };
        let Reviewed {
            batch,
            skipped,
            bytes,
        } = review(
            self.service.store(),
            revision,
            &existing,
            &transcript.transcript,
            &plan,
            &retired,
        );
        let preserve_summary = skipped == 0
            && batch.operations.iter().all(|op| {
                !matches!(
                    op,
                    crate::WriteOperation::ReplaceIfUnchanged { .. }
                        | crate::WriteOperation::Remove { .. }
                )
            });
        let synopsis = if preserve_summary {
            synopsis
        } else {
            String::new()
        };
        if batch.is_empty() {
            return Ok((0, 0, synopsis, redactions, skipped));
        }
        let attempted = batch.operations.len();
        let report = match self.service.apply(batch, WriteSource::Extraction) {
            Ok(report) => report,
            // Consume the stale session revision. Retrying it as a fresh
            // addition could recreate an entry explicitly deleted meanwhile.
            Err(
                MemoryError::RevisionConflict { .. }
                | MemoryError::EntryNotFound(_)
                | MemoryError::PinnedEntryChanged { .. },
            ) => {
                return Ok((0, 0, String::new(), redactions, skipped + attempted));
            }
            Err(error) => return Err(format!("apply {session_id}: {error}")),
        };
        redactions.merge(report.redaction_summary);
        Ok((report.applied.len(), bytes, synopsis, redactions, skipped))
    }
}

#[derive(Default)]
struct ProcessedSessions {
    entries_written: usize,
    unmerged_updates: usize,
    errors: Vec<String>,
    last_synopsis: String,
    redactions: RedactionSummary,
    commit: StateCommit,
}

fn redact_draft(draft: ExtractionDraft, redactions: &mut RedactionSummary) -> ExtractionDraft {
    ExtractionDraft {
        memories: draft
            .memories
            .into_iter()
            .map(|memory| {
                let name = redactions.record(redact_secrets(&memory.name));
                let description = redactions.record(redact_secrets(&memory.description));
                let body = redactions.record(redact_secrets(&memory.body));
                let source_key = memory
                    .source_key
                    .map(|key| redactions.record(redact_secrets(&key)));
                // derived_from 完全来自模型输出（会话 id / 路径等），同样可能夹带凭据。
                // 它同时受 `is_valid_id` 约束：脱敏后的 `[REDACTED]` 不是合法 id，会把
                // 整条记忆打成永久 `InvalidField`，因此替换过的项固定写成合法占位符。
                let derived_from = memory
                    .derived_from
                    .into_iter()
                    .map(|value| {
                        let report = redact_secrets(&value);
                        let was_redacted = report.redacted();
                        let safe_value = redactions.record(report);
                        if was_redacted {
                            "redacted".to_string()
                        } else {
                            safe_value
                        }
                    })
                    .collect();
                RawMemory {
                    name,
                    description,
                    mtype: memory.mtype,
                    body,
                    derived_from,
                    source_key,
                }
            })
            .collect(),
        synopsis: redactions.record(redact_secrets(&draft.synopsis)),
    }
}

fn empty_outcome(status: ExtractionStatus) -> ExtractionOutcome {
    ExtractionOutcome {
        status,
        sessions_seen: 0,
        sessions_processed: 0,
        entries_written: 0,
        unmerged_updates: 0,
        bytes_written: 0,
        skipped: Vec::new(),
        errors: Vec::new(),
        revision: None,
        watermark_ms: 0,
    }
}

static OWNER_COUNTER: AtomicU64 = AtomicU64::new(0);

fn default_owner() -> String {
    format!(
        "{}-{}-{}",
        std::process::id(),
        now_millis(),
        OWNER_COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}
