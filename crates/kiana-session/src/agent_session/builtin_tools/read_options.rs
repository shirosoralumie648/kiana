//! 从会话设置和读取状态注册表构造内置 read 工具的选项。

use super::*;

impl Core {
    pub(super) fn builtin_read_options(
        &self,
        settings: &kiana_config::settings::schema::Settings,
    ) -> ReadToolOptions {
        let configured_pdf = settings
            .tools
            .as_ref()
            .and_then(|tools| tools.read.as_ref())
            .and_then(|read| read.pdf.as_ref());
        let mut pdf = kiana_tools::pdf::PdfReadSettings::default();
        if let Some(configured) = configured_pdf {
            if let Some(max_pages) = configured.max_pages {
                pdf.max_pages = usize::try_from(max_pages).unwrap_or(usize::MAX);
            }
            if let Some(inline_pages) = configured.inline_pages {
                pdf.inline_pages = usize::try_from(inline_pages).unwrap_or(usize::MAX);
            }
        }
        ReadToolOptions {
            pdf,
            text: settings
                .raw("tools")
                .and_then(|tools| tools.get("read").cloned())
                .map_or_else(Default::default, |read| {
                    kiana_tools::read::ReadTextSettings::from_json(&read, |message| {
                        kiana_core::tracing::warn!(target: "kiana::read", "{message}");
                    })
                }),
            auto_resize_images: self.settings_manager.get_image_auto_resize(),
            read_state: Some(Arc::clone(&self.read_state)),
            path_filter: Some(self.builtin_read_path_filter()),
            ..Default::default()
        }
    }
    /// 对枚举得到的实际路径应用当前会话的凭据地板与读取规则。
    pub(super) fn builtin_read_path_filter(&self) -> PathFilter {
        self.read_path_filter(false)
    }

    /// Listing preserves the existing discovery policy. A new content
    /// lookup without an interactive file prompt must already have Allow.
    pub(in crate::agent_session) fn read_path_filter(&self, require_allow: bool) -> PathFilter {
        self.read_path_filter_with_engine(require_allow, false)
    }

    /// Historical instruction paths need a current explicit policy decision.
    pub(in crate::agent_session) fn instruction_path_filter(
        &self,
        require_allow: bool,
    ) -> PathFilter {
        self.read_path_filter_with_engine(require_allow, require_allow)
    }

    fn read_path_filter_with_engine(
        &self,
        require_allow: bool,
        require_engine: bool,
    ) -> PathFilter {
        let core = lock(&self.self_ref).clone();
        Arc::new(move |path| {
            let Some(core) = core.upgrade() else {
                return false;
            };
            if lock(&core.workspace_confinement)
                .as_ref()
                .is_some_and(|confinement| !confinement.contains(path))
            {
                return false;
            }
            let engine = lock(&core.permissions).clone();
            let allow_bypass = engine
                .as_ref()
                .is_some_and(|engine| engine.mode().is_bypass());
            if !allow_bypass
                && kiana_policy::sensitive_path_reason(path, &core.bash_cwd_roots()).is_some()
            {
                return false;
            }
            let Some(engine) = engine else {
                // Historical instruction reads must have a policy decision.
                return !require_engine;
            };
            // 保留扫描器返回的路径，避免再次按模型输入的路径语法变换文件名。
            let mut request = PermissionRequest::from_tool_call(
                "read",
                &JsonValue::Null,
                core.workspace_execution_cwd(),
            );
            request.paths.push(path.to_owned());
            match engine.evaluate(&request) {
                PermissionDecision::Allow { .. } => true,
                PermissionDecision::Ask { .. } => !require_allow,
                PermissionDecision::Deny { .. } => false,
            }
        })
    }
}
