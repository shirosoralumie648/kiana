//! 读写遥测偏好，区分安装统计选项和运行时遥测设置。导出器由上层按生效值装配。

use serde_json::Value;

use super::defaults::SETTINGS_DEFAULTS;
use super::manager::{SettingsManager, mark_modified, record_global_edit_error_locked};
use super::raw_values::{boolean_setting, js_string_value, truthy_string_setting};
use super::schema::TelemetrySettingsInput;

impl SettingsManager {
    /// Read the merged telemetry overrides.
    pub fn get_telemetry_settings(&self) -> TelemetrySettingsInput {
        self.with_settings(|settings| settings.telemetry.clone().unwrap_or_default())
    }

    /// `getEnableInstallTelemetry()`。
    pub fn get_enable_install_telemetry(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "enableInstallTelemetry",
                settings.enable_install_telemetry,
                SETTINGS_DEFAULTS.enable_install_telemetry,
            )
        })
    }

    /// `setEnableInstallTelemetry(enabled)`。
    pub fn set_enable_install_telemetry(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.enable_install_telemetry = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("enableInstallTelemetry");
            mark_modified(state, "enableInstallTelemetry", None);
        });
    }

    /// `getEnableAnalytics()`。
    pub fn get_enable_analytics(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "enableAnalytics",
                settings.enable_analytics,
                SETTINGS_DEFAULTS.enable_analytics,
            )
        })
    }

    /// `getTrackingId()`。
    ///
    /// 类型化字段存在时原样返回（空串也是 `Some("")`）；字段类型不符时按 TS 的属性读取：
    /// `null` 与缺失返回 `None`，其它原始值按 `String(value)` 返回。
    pub fn get_tracking_id(&self) -> Option<String> {
        self.with_settings(|settings| match &settings.tracking_id {
            Some(value) => Some(value.clone()),
            None => match settings.raw("trackingId") {
                Some(Value::Null) | None => None,
                Some(raw) => Some(js_string_value(&raw)),
            },
        })
    }

    /// `setEnableAnalytics(enabled)`：首次 opt-in 时生成 tracking id。
    ///
    /// TS 的判定是 `if (enabled && !this.globalSettings.trackingId)`：空串、`0`、
    /// `false`、`null` 都是 falsy，会生成新的 UUID。
    pub fn set_enable_analytics(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.enable_analytics = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("enableAnalytics");
            mark_modified(state, "enableAnalytics", None);
            let has_tracking_id = truthy_string_setting(
                &state.global_settings.typed,
                "trackingId",
                &state.global_settings.typed.tracking_id,
            )
            .is_some();
            if enabled && !has_tracking_id {
                let tracking_id = uuid::Uuid::new_v4().to_string();
                state.global_settings.typed.tracking_id = Some(tracking_id);
                state.global_settings.typed.extra.shift_remove("trackingId");
                mark_modified(state, "trackingId", None);
            }
        });
    }

    /// `getOrCreateDeviceId()`：**只用全局设置**，首次调用生成并写盘。
    ///
    /// TS 的判定是 `if (!this.globalSettings.deviceId)`：空串是 falsy，会被替换成新 UUID。
    /// 检查和提交由同一把写锁保护，并发调用会复用已生成并提交的 UUID。
    /// 只读实例缺少 ID 时返回临时 UUID。
    pub fn get_or_create_device_id(&self) -> String {
        let mut state = self.write_state();
        if let Some(device_id) = truthy_string_setting(
            &state.global_settings.typed,
            "deviceId",
            &state.global_settings.typed.device_id,
        ) {
            return device_id;
        }
        let device_id = uuid::Uuid::new_v4().to_string();
        if self.load_policy().read_only {
            return device_id;
        }
        if let Err(error) = self.mutate_global_locked(&mut state, |state| {
            state.global_settings.typed.device_id = Some(device_id.clone());
            state.global_settings.typed.extra.shift_remove("deviceId");
            mark_modified(state, "deviceId", None);
            true
        }) {
            record_global_edit_error_locked(&mut state, &error);
        }
        device_id
    }
}
