//! 处理外部设置变更。先检查项目是否受信任，再重载可用层并返回各层诊断。

use std::sync::Arc;

use super::layers::ConfigLayerSource;
use super::manager::SettingsManager;
use super::manager_layers::{GlobalLayersLoad, ProjectLayersLoad};
use super::manager_types::SettingsWatchSource;
use super::{audit, watch};

impl SettingsManager {
    /// 文件后端的监听目标；内存后端返回 `None`。
    pub fn watch_source(&self) -> Option<SettingsWatchSource> {
        self.shared.watch_source.clone()
    }

    /// `isProjectTrusted()`。
    pub fn is_project_trusted(&self) -> bool {
        self.read_state().project_trusted
    }

    /// 应用一次外部配置变更：Project/Local 层在项目未受信时跳过并写审计，否则重载。
    ///
    /// hooks 的准入由会话层在调用本方法之前完成；本方法只负责信任门与重载。
    pub async fn apply_external_change(
        &self,
        change: &watch::ConfigChange,
    ) -> watch::ConfigChangeOutcome {
        let untrusted_project = matches!(
            change.scope,
            ConfigLayerSource::Project | ConfigLayerSource::Local
        ) && !self.is_project_trusted();
        if untrusted_project {
            let reason = "project settings changed but the project is not trusted".to_string();
            let entry = audit::ConfigAuditEntry::new(
                audit::ACTOR_SESSION,
                audit::AuditAction::Skipped,
                Some(change.scope.as_str().to_string()),
                audit::AuditResult::Skipped,
            )
            .with_file(Some(change.file.display().to_string()))
            .with_detail(serde_json::json!({ "reason": reason.clone() }));
            let audit_warning = audit::append_async(self.shared.agent_dir.clone(), entry).await;
            return watch::ConfigChangeOutcome {
                change: change.clone(),
                applied: false,
                block_reason: Some(reason),
                audit_warning,
            };
        }
        self.reload().await;
        watch::ConfigChangeOutcome {
            change: change.clone(),
            applied: true,
            block_reason: None,
            audit_warning: None,
        }
    }

    /// 按优先级重新读取文件层。加载失败时保留该层上一次的值并记录错误。
    pub async fn reload(&self) {
        let settings = self.clone();
        if let Err(error) = tokio::task::spawn_blocking(move || settings.reload_blocking()).await {
            crate::logging::log(
                crate::logging::LogLevel::Warn,
                "kiana::settings",
                &format!("Could not reload settings: {error}"),
            );
        }
    }

    fn reload_blocking(&self) {
        let paths = self.read_state().settings_paths.clone();
        let policy = self.load_policy();
        loop {
            // 发布前检查修订号，避免读取过程中出现的编辑被较早的结果覆盖。
            let revision = self.read_state().file_layers_revision;

            let global = GlobalLayersLoad::read(&*self.shared.storage, &paths, policy);
            let project_trusted = {
                let state = self.read_state();
                if state.file_layers_revision != revision {
                    continue;
                }
                state.project_trusted
            };
            let project = ProjectLayersLoad::read(
                &*self.shared.storage,
                &paths,
                project_trusted && !policy.skip_user_project_local,
                || self.read_state().file_layers_revision == revision,
            );

            let mut state = self.write_state();
            if state.file_layers_revision != revision {
                continue;
            }
            state.modified_fields.clear();
            state.modified_nested_fields.clear();
            state.modified_project_fields.clear();
            state.modified_project_nested_fields.clear();
            state.apply_file_layers(global, project, true);
            return;
        }
    }

    /// `setProjectTrusted(trusted)`：切换项目信任状态并同步 Project 与 Local。
    ///
    /// - 值未变化时是空操作（不重载文件、不产生错误）。
    /// - 变为不可信：丢弃内存中的项目设置（置空对象）、清空项目 modified 标记与加载错误，
    ///   不记错误；之后项目写 setter 返回 [`super::PROJECT_NOT_TRUSTED_WRITE_MESSAGE`]。
    /// - 变为可信：策略允许时加载 Project 与 Local，逐层记录加载错误。
    pub fn set_project_trusted(&self, trusted: bool) {
        let (paths, request) = {
            let mut state = self.write_state();
            if !trusted {
                state.pending_project_trust = None;
                if state.project_trusted {
                    state.apply_project_trust(false, ProjectLayersLoad::untrusted());
                }
                return;
            }
            if state.project_trusted {
                return;
            }
            // Revocation invalidates the token even before a pending grant has been published.
            let request = state
                .pending_project_trust
                .get_or_insert_with(|| Arc::new(()))
                .clone();
            (state.settings_paths.clone(), request)
        };
        let project = ProjectLayersLoad::read(
            &*self.shared.storage,
            &paths,
            !self.load_policy().skip_user_project_local,
            || self.read_state().has_pending_project_trust(&request),
        );

        let mut state = self.write_state();
        if state.has_pending_project_trust(&request) {
            state.pending_project_trust = None;
            state.apply_project_trust(true, project);
        }
    }
}
