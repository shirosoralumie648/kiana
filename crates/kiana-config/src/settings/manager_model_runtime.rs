//! 管理模型调用的传输和会话相关运行选项，写入路径沿用设置管理器的作用域规则。

use kiana_core::http_dispatcher::DEFAULT_HTTP_IDLE_TIMEOUT_MS;

use super::defaults::SETTINGS_DEFAULTS;
use super::manager::{SettingsManager, invalid_setting_error, mark_modified};
use super::manager_types::{
    ResolvedBranchSummarySettings, ResolvedProviderRetrySettings, ResolvedRetrySettings,
    SettingsValueError,
};
use super::raw_values::{
    boolean_setting, js_floor, js_string_number, nested_boolean_setting, nested_number_setting,
    optional_nested_number_setting, timeout_setting,
};
use super::schema::{
    BranchSummarySettings, CacheRetentionMode, CacheWarmingMode, CompactionSettings,
    CredentialsStoreMode, HttpSettings, RetrySettings, SessionShareDestination, TimeoutSetting,
    TransportSetting,
};
use super::{CACHE_RETENTION_MODES, CACHE_WARMING_MODES};

impl SettingsManager {
    /// `getTransport()`。
    pub fn get_transport(&self) -> TransportSetting {
        self.with_settings(|settings| settings.transport.unwrap_or(SETTINGS_DEFAULTS.transport))
    }

    /// `setTransport(transport)`。
    pub fn set_transport(&self, transport: TransportSetting) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.transport = Some(transport);
            state.global_settings.typed.extra.shift_remove("transport");
            mark_modified(state, "transport", None);
        });
    }

    /// `getSessionShareDestination()`：仅 `"gist"` / `"radius"` 原样，其余 `"auto"`。
    pub fn get_session_share_destination(&self) -> SessionShareDestination {
        self.with_settings(|settings| match settings.session_share_destination {
            Some(SessionShareDestination::Gist) => SessionShareDestination::Gist,
            Some(SessionShareDestination::Radius) => SessionShareDestination::Radius,
            _ => SETTINGS_DEFAULTS.session_share_destination,
        })
    }

    /// `setSessionShareDestination(destination)`。
    pub fn set_session_share_destination(&self, destination: SessionShareDestination) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.session_share_destination = Some(destination);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("sessionShareDestination");
            mark_modified(state, "sessionShareDestination", None);
        });
    }

    /// `getCompactionEnabled()`。
    pub fn get_compaction_enabled(&self) -> bool {
        self.with_settings(|settings| {
            let typed = settings
                .compaction
                .as_ref()
                .and_then(|compaction| compaction.enabled);
            nested_boolean_setting(
                settings,
                &["compaction"],
                "enabled",
                typed,
                SETTINGS_DEFAULTS.compaction.enabled,
            )
        })
    }

    /// `setCompactionEnabled(enabled)`。
    ///
    /// # Errors
    ///
    /// `compaction` 是 truthy 的原始值时返回
    /// `Cannot create property 'enabled' on …`（TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_compaction_enabled(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("compaction", "enabled", false, |state| {
            state
                .global_settings
                .typed
                .compaction
                .get_or_insert_with(CompactionSettings::default)
                .enabled = Some(enabled);
            state.global_settings.typed.extra.shift_remove("compaction");
            mark_modified(state, "compaction", Some("enabled"));
        })
    }

    /// Persist the limit and enable the feature in a single settings write.
    pub fn set_compaction_trigger(
        &self,
        trigger: super::compaction::Trigger,
    ) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("compaction", "trigger", false, |state| {
            let compaction = state
                .global_settings
                .typed
                .compaction
                .get_or_insert_with(CompactionSettings::default);
            compaction.trigger = Some(trigger.to_string());
            compaction.enabled = Some(true);
            state.global_settings.typed.extra.shift_remove("compaction");
            mark_modified(state, "compaction", Some("trigger"));
            mark_modified(state, "compaction", Some("enabled"));
        })
    }

    // -- branch summary ----------------------------------------------------

    /// `getBranchSummarySettings()`。
    pub fn get_branch_summary_settings(&self) -> ResolvedBranchSummarySettings {
        self.with_settings(|settings| {
            let branch_summary = settings.branch_summary.as_ref();
            ResolvedBranchSummarySettings {
                reserve_tokens: nested_number_setting(
                    settings,
                    &["branchSummary"],
                    "reserveTokens",
                    branch_summary.and_then(|summary| summary.reserve_tokens),
                    SETTINGS_DEFAULTS.branch_summary.reserve_tokens,
                ),
                skip_prompt: nested_boolean_setting(
                    settings,
                    &["branchSummary"],
                    "skipPrompt",
                    branch_summary.and_then(|summary| summary.skip_prompt),
                    SETTINGS_DEFAULTS.branch_summary.skip_prompt,
                ),
            }
        })
    }

    /// `getBranchSummarySkipPrompt()`。
    pub fn get_branch_summary_skip_prompt(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["branchSummary"],
                "skipPrompt",
                settings
                    .branch_summary
                    .as_ref()
                    .and_then(|summary| summary.skip_prompt),
                SETTINGS_DEFAULTS.branch_summary.skip_prompt,
            )
        })
    }

    /// `setBranchSummarySkipPrompt(skip)`。
    ///
    /// # Errors
    ///
    /// `branchSummary` 是 truthy 的原始值时返回属性写入错误，内存与磁盘不变。
    pub fn set_branch_summary_skip_prompt(&self, skip: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("branchSummary", "skipPrompt", false, |state| {
            state
                .global_settings
                .typed
                .branch_summary
                .get_or_insert_with(BranchSummarySettings::default)
                .skip_prompt = Some(skip);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("branchSummary");
            mark_modified(state, "branchSummary", Some("skipPrompt"));
        })
    }

    // -- retry -------------------------------------------------------------

    /// `getRetryEnabled()`。
    pub fn get_retry_enabled(&self) -> bool {
        self.with_settings(|settings| {
            let typed = settings.retry.as_ref().and_then(|retry| retry.enabled);
            nested_boolean_setting(
                settings,
                &["retry"],
                "enabled",
                typed,
                SETTINGS_DEFAULTS.retry.enabled,
            )
        })
    }

    /// `setRetryEnabled(enabled)`。
    ///
    /// # Errors
    ///
    /// `retry` 是 truthy 的原始值时返回 `Cannot create property 'enabled' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_retry_enabled(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("retry", "enabled", false, |state| {
            state
                .global_settings
                .typed
                .retry
                .get_or_insert_with(RetrySettings::default)
                .enabled = Some(enabled);
            state.global_settings.typed.extra.shift_remove("retry");
            mark_modified(state, "retry", Some("enabled"));
        })
    }

    /// `getRetrySettings()`。
    pub fn get_retry_settings(&self) -> ResolvedRetrySettings {
        self.with_settings(|settings| {
            let retry = settings.retry.as_ref();
            ResolvedRetrySettings {
                enabled: nested_boolean_setting(
                    settings,
                    &["retry"],
                    "enabled",
                    retry.and_then(|retry| retry.enabled),
                    SETTINGS_DEFAULTS.retry.enabled,
                ),
                max_retries: nested_number_setting(
                    settings,
                    &["retry"],
                    "maxRetries",
                    retry.and_then(|retry| retry.max_retries),
                    SETTINGS_DEFAULTS.retry.max_retries,
                ),
                base_delay_ms: nested_number_setting(
                    settings,
                    &["retry"],
                    "baseDelayMs",
                    retry.and_then(|retry| retry.base_delay_ms),
                    SETTINGS_DEFAULTS.retry.base_delay_ms,
                ),
                max_agent_delay_ms: nested_number_setting(
                    settings,
                    &["retry"],
                    "maxAgentDelayMs",
                    retry.and_then(|retry| retry.max_agent_delay_ms),
                    SETTINGS_DEFAULTS.retry.max_agent_delay_ms,
                ),
            }
        })
    }

    /// `getProviderRetrySettings()`：`timeoutMs` / `maxRetries` 不填默认值。
    pub fn get_provider_retry_settings(&self) -> ResolvedProviderRetrySettings {
        self.with_settings(|settings| {
            let provider = settings
                .retry
                .as_ref()
                .and_then(|retry| retry.provider.as_ref());
            ResolvedProviderRetrySettings {
                timeout_ms: optional_nested_number_setting(
                    settings,
                    &["retry", "provider"],
                    "timeoutMs",
                    provider.and_then(|provider| provider.timeout_ms),
                ),
                max_retries: optional_nested_number_setting(
                    settings,
                    &["retry", "provider"],
                    "maxRetries",
                    provider.and_then(|provider| provider.max_retries),
                ),
                max_retry_delay_ms: nested_number_setting(
                    settings,
                    &["retry", "provider"],
                    "maxRetryDelayMs",
                    provider.and_then(|provider| provider.max_retry_delay_ms),
                    SETTINGS_DEFAULTS.retry.provider.max_retry_delay_ms,
                ),
            }
        })
    }

    /// Effective model credential storage mode.
    pub fn get_credentials_store(&self) -> CredentialsStoreMode {
        self.with_settings(|settings| {
            settings
                .credentials
                .as_ref()
                .and_then(|credentials| credentials.store)
                .unwrap_or_default()
        })
    }

    /// Effective TLS settings from the project's active configuration layers.
    pub fn get_http_settings(&self) -> HttpSettings {
        self.with_settings(|settings| settings.http.clone().unwrap_or_default())
    }

    /// `getHttpIdleTimeoutMs()`。
    ///
    /// # Errors
    ///
    /// 配置值非法时返回 `Invalid httpIdleTimeoutMs setting: ${String(value)}`。
    pub fn get_http_idle_timeout_ms(&self) -> Result<f64, SettingsValueError> {
        let configured =
            self.with_settings(|settings| timeout_setting(settings, "httpIdleTimeoutMs"));
        Ok(configured?.unwrap_or(DEFAULT_HTTP_IDLE_TIMEOUT_MS as f64))
    }

    /// `setHttpIdleTimeoutMs(timeoutMs)`。
    ///
    /// # Errors
    ///
    /// `timeoutMs` 非有限或为负时返回 `Invalid httpIdleTimeoutMs setting: ${String(ms)}`。
    pub fn set_http_idle_timeout_ms(&self, timeout_ms: f64) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        let mut state = self.write_state();
        state.global_settings.check_version()?;
        if !timeout_ms.is_finite() || timeout_ms < 0.0 {
            return Err(invalid_setting_error(
                "httpIdleTimeoutMs",
                &js_string_number(timeout_ms),
            ));
        }
        self.mutate_global_locked(&mut state, |state| {
            state.global_settings.typed.http_idle_timeout_ms =
                Some(TimeoutSetting::Millis(js_floor(timeout_ms)));
            state
                .global_settings
                .typed
                .extra
                .shift_remove("httpIdleTimeoutMs");
            mark_modified(state, "httpIdleTimeoutMs", None);
            true
        })?;
        drop(state);
        Ok(())
    }

    /// `getCacheWarmingMode()`：**只读全局设置**（预热要花钱）。
    pub fn get_cache_warming_mode(&self) -> CacheWarmingMode {
        self.read_state()
            .global_settings
            .typed
            .cache_warming
            .filter(|mode| CACHE_WARMING_MODES.contains(mode))
            .unwrap_or(SETTINGS_DEFAULTS.cache_warming)
    }

    /// `setCacheWarmingMode(mode)`。
    pub fn set_cache_warming_mode(&self, mode: CacheWarmingMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.cache_warming = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("cacheWarming");
            mark_modified(state, "cacheWarming", None);
        });
    }

    /// `getCacheRetention()`：只读全局设置。
    pub fn get_cache_retention(&self) -> CacheRetentionMode {
        self.read_state()
            .global_settings
            .typed
            .cache_retention
            .filter(|mode| CACHE_RETENTION_MODES.contains(mode))
            .unwrap_or(SETTINGS_DEFAULTS.cache_retention)
    }

    /// `setCacheRetention(mode)`。
    pub fn set_cache_retention(&self, mode: CacheRetentionMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.cache_retention = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("cacheRetention");
            mark_modified(state, "cacheRetention", None);
        });
    }

    /// `getWebSocketConnectTimeoutMs()`。
    ///
    /// # Errors
    ///
    /// 配置值非法时返回 `Invalid websocketConnectTimeoutMs setting: ${String(value)}`。
    pub fn get_websocket_connect_timeout_ms(&self) -> Result<Option<f64>, SettingsValueError> {
        self.with_settings(|settings| timeout_setting(settings, "websocketConnectTimeoutMs"))
    }

    /// `getHideThinkingBlock()`。
    pub fn get_hide_thinking_block(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "hideThinkingBlock",
                settings.hide_thinking_block,
                SETTINGS_DEFAULTS.hide_thinking_block,
            )
        })
    }

    /// `getShowCacheMissNotices()`。
    pub fn get_show_cache_miss_notices(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "showCacheMissNotices",
                settings.show_cache_miss_notices,
                SETTINGS_DEFAULTS.show_cache_miss_notices,
            )
        })
    }

    /// `setHideThinkingBlock(hide)`。
    pub fn set_hide_thinking_block(&self, hide: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.hide_thinking_block = Some(hide);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("hideThinkingBlock");
            mark_modified(state, "hideThinkingBlock", None);
        });
    }

    /// `setShowCacheMissNotices(show)`。
    pub fn set_show_cache_miss_notices(&self, show: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.show_cache_miss_notices = Some(show);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("showCacheMissNotices");
            mark_modified(state, "showCacheMissNotices", None);
        });
    }
}
