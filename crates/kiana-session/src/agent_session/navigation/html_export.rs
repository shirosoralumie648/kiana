//! Export the current session and its tool output to HTML.

use kiana_session_core::export::{
    ExportOptions, ExportSessionState, ExportToolInfo, export_session_to_html,
};

#[cfg(feature = "tui")]
use crate::export_adapter::{
    ExtensionToolHtmlRenderer, GetToolRenderersFn, ToolHtmlRendererDeps, create_tool_html_renderer,
    theme_export_colors_from_theme,
};

use super::*;

impl AgentSession {
    /// `exportToHtml(outputPath?, options?)`。
    pub fn export_to_html(
        &self,
        output_path: Option<String>,
        options: Option<ExportThemeOptions>,
    ) -> Result<String, AgentSessionError> {
        #[cfg(feature = "tui")]
        let theme_name = options
            .as_ref()
            .and_then(|options| options.theme_name.clone())
            .filter(|name| kiana_tui::theme::theme::get_theme_by_name(name).is_some())
            .or_else(|| {
                self.core
                    .settings_manager
                    .get_theme()
                    .filter(|name| kiana_tui::theme::theme::get_theme_by_name(name).is_some())
            });
        #[cfg(not(feature = "tui"))]
        let theme_name = options.and_then(|options| options.theme_name);
        let state = self.core.agent.state();
        let tools = state
            .tools
            .iter()
            .map(|tool| ExportToolInfo {
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: tool.parameters.clone(),
            })
            .collect();
        let export_state = ExportSessionState {
            system_prompt: Some(state.system_prompt),
            tools: Some(tools),
        };
        #[cfg(feature = "tui")]
        let mut renderer = self.export_tool_renderer();
        // 导出器会在同步渲染扩展工具时回调会话 API（`kiana.getSessionName()` 等）。
        // 如果此时仍持有 `core.session_manager` 的锁，回调会在同一线程再次加锁并死锁。
        // 导出是只读操作，先克隆一份会话快照、释放锁，再把快照交给导出器。
        let manager = {
            let guard = lock(&self.core.session_manager);
            guard.clone()
        };
        let options = ExportOptions {
            output_path,
            theme_name,
            ..Default::default()
        };
        #[cfg(feature = "tui")]
        let options = match renderer.as_mut() {
            Some(renderer) => ExportOptions {
                theme_resolver: Some(theme_export_colors_from_theme),
                tool_renderer: Some(renderer),
                ..options
            },
            None => options,
        };
        export_session_to_html(&manager, Some(&export_state), Some(options))
            .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    #[cfg(feature = "tui")]
    fn export_tool_renderer(&self) -> Option<ExtensionToolHtmlRenderer> {
        // TS 直接把**实时** SessionManager 交给导出：会话文件、名称、leaf 与持久化状态
        // 都来自它（内存会话则按 TS 报错）。同时构造扩展工具渲染器。
        let core = Arc::downgrade(&self.core);
        let runner = self.core.runner();
        let get_tool_renderers: GetToolRenderersFn = Arc::new(move |name: &str| {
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
        let theme = kiana_tui::theme::theme::current_theme()
            .or_else(|| kiana_tui::theme::theme::get_theme_by_name("dark"))?;
        Some(create_tool_html_renderer(ToolHtmlRendererDeps {
            get_tool_renderers,
            theme,
            cwd: self.core.session_cwd(),
            width: None,
        }))
    }
}
