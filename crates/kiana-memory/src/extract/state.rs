use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{
    ClaimOutcome, DAY_MS, DailyState, EXTRACTION_STATE_FORMAT_VERSION, ExtractionState,
    ExtractionStateStore, ExtractionWatermark, FileExtractionStore, FileLock, LeaseRecord,
    StateCommit, now_millis,
};
use crate::config::ScopePaths;
use crate::error::{MemoryError, MemoryResult, io_error};
use crate::store::{atomic_write, backup_file};

impl Default for ExtractionState {
    fn default() -> Self {
        Self {
            version: EXTRACTION_STATE_FORMAT_VERSION,
            revision: 0,
            watermark_ms: 0,
            watermark_session: None,
            legacy_watermark: None,
            session_progress: Default::default(),
            daily: DailyState::default(),
            lease: None,
            consecutive_failures: 0,
            last_error: None,
            processed_sessions: 0,
        }
    }
}

impl FileExtractionStore {
    /// 构造。
    pub fn new(
        state_path: impl Into<PathBuf>,
        lock_path: impl Into<PathBuf>,
        lock_timeout: Duration,
    ) -> Self {
        Self {
            state_path: state_path.into(),
            lock_path: lock_path.into(),
            lock_timeout,
        }
    }

    /// 从 scope 路径构造。
    pub fn for_scope(paths: &ScopePaths, lock_timeout: Duration) -> Self {
        Self::new(
            paths.extraction_state_path.clone(),
            paths.extraction_lock_path.clone(),
            lock_timeout,
        )
    }

    /// 状态文件路径。
    pub fn state_path(&self) -> &Path {
        &self.state_path
    }

    /// 读取状态（无锁；原子替换保证不会读到半个文件）。
    pub fn load(&self) -> MemoryResult<ExtractionState> {
        self.read_state()
    }

    pub(crate) fn inspect(&self) -> MemoryResult<ExtractionState> {
        self.read_state_with_recovery(false)
    }

    /// 用当前时间 claim。
    pub fn claim(&self, owner: &str, ttl_ms: u64) -> MemoryResult<ClaimOutcome> {
        self.claim_at(now_millis(), owner, ttl_ms)
    }

    /// 用指定时间 claim（测试可注入时钟）。
    pub fn claim_at(&self, now_ms: u64, owner: &str, ttl_ms: u64) -> MemoryResult<ClaimOutcome> {
        let _lock = self.lock()?;
        let mut state = self.read_state()?;
        state.version = EXTRACTION_STATE_FORMAT_VERSION;
        let day = now_ms / DAY_MS;
        if state.daily.day != day {
            state.daily = DailyState {
                day,
                runs: 0,
                bytes: 0,
            };
            state.consecutive_failures = 0;
            state.last_error = None;
        }
        if let Some(lease) = &state.lease
            && lease.expires_at_ms > now_ms
        {
            return Ok(ClaimOutcome::Busy {
                lease: lease.clone(),
            });
        }
        let stale_takeover = state.lease.is_some();
        let attempt = state
            .lease
            .as_ref()
            .map(|lease| lease.attempt.saturating_add(1))
            .unwrap_or(1);
        let lease = LeaseRecord {
            owner: owner.to_string(),
            acquired_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(ttl_ms),
            attempt,
        };
        state.lease = Some(lease.clone());
        state.revision = state.revision.saturating_add(1);
        self.write_state(&state)?;
        Ok(ClaimOutcome::Claimed {
            lease,
            revision: state.revision,
            stale_takeover,
        })
    }

    /// 释放 lease（只有 owner 匹配时）。
    pub fn release(&self, owner: &str) -> MemoryResult<bool> {
        let _lock = self.lock()?;
        let mut state = self.read_state()?;
        let matches = state
            .lease
            .as_ref()
            .map(|lease| lease.owner == owner)
            .unwrap_or(false);
        if matches {
            state.lease = None;
            state.revision = state.revision.saturating_add(1);
            self.write_state(&state)?;
        }
        Ok(matches)
    }

    /// 提交 watermark/预算并清空 lease；`expected_revision` 做乐观并发。
    pub fn commit(
        &self,
        owner: &str,
        expected_revision: u64,
        now_ms: u64,
        commit: StateCommit,
    ) -> MemoryResult<ExtractionState> {
        let _lock = self.lock()?;
        let mut state = self.read_state()?;
        if state.revision != expected_revision {
            return Err(MemoryError::RevisionConflict {
                expected: expected_revision,
                actual: state.revision,
            });
        }
        match &state.lease {
            Some(lease) if lease.owner == owner => {}
            Some(lease) => {
                return Err(MemoryError::LeaseBusy {
                    owner: lease.owner.clone(),
                    expires_at_ms: lease.expires_at_ms,
                });
            }
            None => {
                return Err(MemoryError::InvalidArgument(
                    "cannot commit extraction state without a lease".into(),
                ));
            }
        }
        // 报告水位只前进。即使本次重试的是旧会话，仍保留最高已处理的 (mtime, id)。
        let advance = match commit.watermark_ms.cmp(&state.watermark_ms) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => match (
                commit.watermark_session.as_deref(),
                state.watermark_session.as_deref(),
            ) {
                (Some(next), Some(current)) => next > current,
                (Some(_), None) => true,
                (None, _) => false,
            },
        };
        if advance {
            state.watermark_ms = commit.watermark_ms;
            state.watermark_session = commit.watermark_session;
        }
        state.session_progress.extend(commit.session_progress);
        let day = now_ms / DAY_MS;
        if state.daily.day != day {
            state.daily = DailyState {
                day,
                runs: 0,
                bytes: 0,
            };
        }
        state.daily.runs = state.daily.runs.saturating_add(commit.runs_delta);
        state.daily.bytes = state.daily.bytes.saturating_add(commit.bytes_delta);
        state.processed_sessions = state
            .processed_sessions
            .saturating_add(commit.processed_delta);
        state.consecutive_failures = commit.consecutive_failures;
        state.last_error = commit.last_error;
        state.lease = None;
        state.revision = state.revision.saturating_add(1);
        self.write_state(&state)?;
        Ok(state)
    }

    fn lock(&self) -> MemoryResult<FileLock> {
        FileLock::acquire(&self.lock_path, self.lock_timeout)
    }

    fn read_state(&self) -> MemoryResult<ExtractionState> {
        self.read_state_with_recovery(true)
    }

    fn read_state_with_recovery(&self, recover: bool) -> MemoryResult<ExtractionState> {
        let bytes = match fs::read(&self.state_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ExtractionState::default());
            }
            Err(error) => return Err(io_error(&self.state_path, error)),
        };
        if bytes.is_empty() {
            return Ok(ExtractionState::default());
        }
        match serde_json::from_slice::<ExtractionState>(&bytes) {
            Ok(mut state) => {
                if state.version > EXTRACTION_STATE_FORMAT_VERSION {
                    return Err(MemoryError::UnsupportedFormat {
                        path: self.state_path.clone(),
                        version: state.version,
                    });
                }
                if state.version <= 1 {
                    state.legacy_watermark = Some(ExtractionWatermark {
                        modified_ms: state.watermark_ms,
                        session_id: state.watermark_session.clone(),
                    });
                    // v1 将单会话与扫描错误混在一个计数器里，迁移时不能继承全局阻塞。
                    state.consecutive_failures = 0;
                    state.version = EXTRACTION_STATE_FORMAT_VERSION;
                }
                Ok(state)
            }
            Err(_) if recover => {
                // 状态文件损坏（例如进程崩溃时写了一半）：备份后重置，后台任务不能因此
                // 永久停摆。它与用户记忆文件不同，不包含需要人工合并的内容。
                let _ = backup_file(&self.state_path);
                Ok(ExtractionState::default())
            }
            Err(error) => Err(error.into()),
        }
    }

    fn write_state(&self, state: &ExtractionState) -> MemoryResult<()> {
        let bytes = kiana_json::stringify_pretty(&serde_json::to_value(state)?, 2).into_bytes();
        atomic_write(&self.state_path, &bytes)
    }
}

impl ExtractionStateStore for FileExtractionStore {
    fn load(&self) -> MemoryResult<ExtractionState> {
        FileExtractionStore::load(self)
    }

    fn claim_at(&self, now_ms: u64, owner: &str, ttl_ms: u64) -> MemoryResult<ClaimOutcome> {
        FileExtractionStore::claim_at(self, now_ms, owner, ttl_ms)
    }

    fn release(&self, owner: &str) -> MemoryResult<bool> {
        FileExtractionStore::release(self, owner)
    }

    fn commit(
        &self,
        owner: &str,
        expected_revision: u64,
        now_ms: u64,
        commit: StateCommit,
    ) -> MemoryResult<ExtractionState> {
        FileExtractionStore::commit(self, owner, expected_revision, now_ms, commit)
    }
}
