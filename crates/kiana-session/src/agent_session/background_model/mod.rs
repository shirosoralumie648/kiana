//! 后台杂事用的小模型入口：自动选便宜模型、共用并发上限、5KB 硬上限与今日用量。

mod bridge;
mod budget;
mod client;
mod ledger;
mod select;
mod tasks;

use super::*;
use kiana_ai::http::SharedHttpClient;
use kiana_ai::types::Usage;
use kiana_config::logging::{LogLevel::Warn, log};
use kiana_config::models::runtime::runtime_http_client;
use kiana_config::settings::BackgroundModelSetting;
use tokio::sync::Semaphore;

pub(crate) use bridge::ProviderMemoryModel;
pub(crate) use budget::{json_escaped_len, truncate_bytes, truncate_chars};
pub use ledger::{BackgroundTaskUsage, BackgroundUsageSummary};

pub(crate) const MAX_BACKGROUND_REQUEST_BYTES: usize = 5 * 1024;
pub(crate) const MAX_BACKGROUND_CONTEXT_BYTES: usize = 4 * 1024;
pub(super) const BACKGROUND_TIMEOUT_MS: u64 = 12_000;
pub(super) const MAX_BACKGROUND_ATTEMPTS: usize = 2;
const BACKGROUND_MAX_CONCURRENCY: usize = 2;
pub(super) const TITLE_USER_CHARS: usize = 2000;
pub(super) const RECAP_IDLE_MS: i64 = 30 * 60 * 1000;
pub(super) const RECAP_MIN_USER_MESSAGES: usize = 3;
pub(super) const RECAP_TRANSCRIPT_MESSAGES: usize = 6;
pub(super) const RECAP_TRANSCRIPT_CHARS: usize = 500;
pub(super) const RECAP_MAX_OUTPUT_CHARS: usize = 600;
pub(super) const RECAP_MAX_TOKENS: u64 = 256;

#[derive(Debug, thiserror::Error)]
pub(crate) enum BackgroundModelError {
    #[error("background model is off")]
    Off,
    #[error("no eligible background model")]
    NoModel,
    #[error("background request cancelled")]
    Cancelled,
    #[error("background request timed out")]
    Timeout,
    #[error("background request too large: {0} bytes")]
    TooLarge(usize),
    #[error("background request returned an empty response")]
    EmptyResponse,
    #[error("background request concurrency limit reached")]
    Busy,
    #[error("background http client unavailable: {0}")]
    Client(String),
    #[error("background request failed: {message}")]
    Http { message: String, retryable: bool },
}

impl BackgroundModelError {
    pub(super) fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Timeout
                | Self::Http {
                    retryable: true,
                    ..
                }
        )
    }
}

pub(crate) struct BackgroundModelService {
    runtime: ModelRuntime,
    settings: SettingsManager,
    core: Weak<Core>,
    http: OnceLock<Result<SharedHttpClient, String>>,
    permits: Arc<Semaphore>,
    cancel: CancellationToken,
    ledger: Mutex<ledger::BackgroundUsageLedger>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    recap_in_flight: Mutex<Option<i64>>,
}

impl BackgroundModelService {
    pub(super) fn new(
        runtime: ModelRuntime,
        settings: SettingsManager,
        core: Weak<Core>,
        session_id: String,
        cancel: CancellationToken,
    ) -> Self {
        let ledger = ledger::BackgroundUsageLedger::load(&settings.agent_dir(), &session_id);
        Self {
            runtime,
            settings,
            core,
            http: OnceLock::new(),
            permits: Arc::new(Semaphore::new(BACKGROUND_MAX_CONCURRENCY)),
            cancel,
            ledger: Mutex::new(ledger),
            tasks: Mutex::new(Vec::new()),
            recap_in_flight: Mutex::new(None),
        }
    }

    pub(super) fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub(super) fn setting(&self) -> BackgroundModelSetting {
        self.settings.get_background_settings().model
    }

    pub(super) fn main_model(&self) -> Option<Model> {
        let core = self.core.upgrade()?;
        core.current_model()
            .filter(|model| !is_virtual_model(model))
    }

    pub(super) fn resolve_model(&self) -> Option<Model> {
        let setting = self.setting();
        select::select_background_model(&self.runtime, &setting, self.main_model().as_ref())
    }

    pub(super) fn is_available(&self) -> bool {
        !self.is_cancelled() && self.resolve_model().is_some()
    }

    pub(super) fn prewarm(&self) {
        // 无网络的配置/凭据预读：读一次 setting，并按当前候选解析一次模型。
        let _ = self.setting();
        let _ = self.resolve_model();
        if self.http_client().is_none() {
            log(
                Warn,
                "background_model",
                "background http client unavailable",
            );
        }
    }

    pub(super) fn http_client(&self) -> Option<SharedHttpClient> {
        match self
            .http
            .get_or_init(|| runtime_http_client(false).map_err(|error| error.to_string()))
        {
            Ok(client) => Some(Arc::clone(client)),
            Err(_) => None,
        }
    }

    pub(super) fn notify_first_use(&self, model: &Model) {
        let text = format!(
            "后台小任务将使用 {}/{}，可在设置 background.model 关闭或修改。",
            model.provider.as_str(),
            model.id
        );
        {
            let mut ledger = lock(&self.ledger);
            if ledger.notice_acknowledged() || ledger.notice_pending() {
                return;
            }
            ledger.set_notice_pending(&text);
        }
        if let Some(core) = self.core.upgrade() {
            core.emit(AgentSessionEvent::HookNotification {
                message: text,
                level: "info".to_string(),
                hook_event: "background_model".to_string(),
            });
        }
    }

    pub(super) fn usage_summary(&self) -> BackgroundUsageSummary {
        let mut summary = lock(&self.ledger).summary();
        let totals = ledger::cross_session_totals(&self.settings.agent_dir(), &summary.date);
        summary.sessions = totals.sessions;
        summary.all_requests = totals.requests;
        summary.all_total_tokens = totals.total_tokens;
        summary.all_cost_usd = totals.cost_usd;
        summary.main_cost_usd = self
            .core
            .upgrade()
            .map(|core| core.get_session_stats_inner().cost)
            .unwrap_or(0.0);
        summary
    }

    pub(crate) fn usage_json(&self) -> JsonValue {
        let setting = self.setting();
        self.usage_summary().to_json(setting.as_str())
    }

    pub(crate) fn usage_line(&self) -> String {
        let setting = self.setting();
        self.usage_summary().line(setting.as_str())
    }

    pub(super) fn track_task(&self, handle: tokio::task::JoinHandle<()>) {
        lock(&self.tasks).push(handle);
    }

    pub(super) async fn reap_tasks(&self) {
        let handles = std::mem::take(&mut *lock(&self.tasks));
        for handle in handles {
            if let Err(error) = handle.await {
                log(
                    Warn,
                    "background_model",
                    &format!("background task: {error}"),
                );
            }
        }
    }

    pub(super) fn take_title_attempt(&self) -> bool {
        lock(&self.ledger).take_title_attempt()
    }

    pub(super) fn release_title_attempt(&self) {
        lock(&self.ledger).release_title_attempt();
    }

    pub(super) fn last_recap_activity_ms(&self) -> i64 {
        lock(&self.ledger).last_recap_activity_ms()
    }

    pub(super) fn set_last_recap_activity_ms(&self, stamp: i64) {
        lock(&self.ledger).set_last_recap_activity_ms(stamp);
    }

    pub(super) fn begin_recap_attempt(&self, stamp: i64) -> bool {
        let mut in_flight = lock(&self.recap_in_flight);
        if *in_flight == Some(stamp) {
            return false;
        }
        *in_flight = Some(stamp);
        true
    }

    pub(super) fn finish_recap_attempt(&self) {
        *lock(&self.recap_in_flight) = None;
    }

    pub(super) fn pending_notice(&self) -> Option<String> {
        let ledger = lock(&self.ledger);
        ledger
            .notice_pending()
            .then(|| ledger.notice_text().to_string())
    }

    pub(super) fn acknowledge_notice(&self) {
        lock(&self.ledger).acknowledge_notice();
    }
}

impl Core {
    pub(super) fn initialize_background_model_runtime(self: &Arc<Self>) {
        let service = Arc::new(BackgroundModelService::new(
            self.model_runtime.clone(),
            self.settings_manager.clone(),
            Arc::downgrade(self),
            self.session_id(),
            self.config_watch_cancel.child_token(),
        ));
        if self.background_model.set(service).is_err() {
            log(
                Warn,
                "background_model",
                "background model already initialized",
            );
        }
    }

    pub(super) fn background_model_service(&self) -> Option<Arc<BackgroundModelService>> {
        self.background_model.get().cloned()
    }

    pub(super) fn cancel_background_model(&self) {
        if let Some(service) = self.background_model.get() {
            service.cancel();
        }
    }

    pub(super) async fn reap_background_model_tasks(&self) {
        if let Some(service) = self.background_model.get() {
            service.reap_tasks().await;
        }
    }
}

impl AgentSession {
    fn background_setting(&self) -> String {
        self.core
            .settings_manager
            .get_background_settings()
            .model
            .as_str()
            .to_string()
    }

    pub fn background_usage_json(&self) -> JsonValue {
        match self.core.background_model_service() {
            Some(service) => service.usage_json(),
            None => ledger::BackgroundUsageSummary::default().to_json(&self.background_setting()),
        }
    }

    pub fn background_usage_line(&self) -> String {
        match self.core.background_model_service() {
            Some(service) => service.usage_line(),
            None => ledger::BackgroundUsageSummary::default().line(&self.background_setting()),
        }
    }

    pub fn background_usage_summary(&self) -> BackgroundUsageSummary {
        match self.core.background_model_service() {
            Some(service) => service.usage_summary(),
            None => BackgroundUsageSummary::default(),
        }
    }

    pub fn prewarm_background_transport(&self) {
        if let Some(service) = self.core.background_model_service() {
            service.prewarm();
        }
    }

    pub fn take_pending_background_notice(&self) -> Option<String> {
        self.core.background_model_service()?.pending_notice()
    }

    pub fn acknowledge_background_model_notice(&self) {
        if let Some(service) = self.core.background_model_service() {
            service.acknowledge_notice();
        }
    }
}

#[cfg(test)]
mod tests;
