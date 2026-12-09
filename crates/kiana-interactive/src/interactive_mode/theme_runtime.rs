//! 将主题控制器接入当前 TUI 并处理重绑。

use std::cell::Cell;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use kiana_tui::TerminalColorScheme;
use kiana_tui::terminal_colors::TerminalColors;
use kiana_tui::theme::theme_controller::ThemeHost;

use crate::tui_renderer::{InteractiveRenderer, InteractiveTuiReference};

use super::InteractiveMode;

/// 把 [`InteractiveRenderer`] 适配成 [`ThemeHost`]。
pub(super) struct RendererThemeHost {
    ui: InteractiveTuiReference,
}

impl RendererThemeHost {
    pub(super) fn new(ui: InteractiveTuiReference) -> Self {
        Self { ui }
    }
}

impl ThemeHost for RendererThemeHost {
    fn query_terminal_colors(
        &mut self,
        timeout_ms: u64,
        on_late_reply: Option<Box<dyn FnMut(TerminalColors)>>,
    ) -> Pin<Box<dyn Future<Output = TerminalColors> + 'static>> {
        let query = match &mut *self.ui.renderer().borrow_mut() {
            InteractiveRenderer::Regular(renderer) => renderer
                .base_mut()
                .query_terminal_colors_with_late_reply(timeout_ms, on_late_reply),
            InteractiveRenderer::Fullscreen(renderer) => renderer
                .base_mut()
                .query_terminal_colors_with_late_reply(timeout_ms, on_late_reply),
        };
        self.ui
            .schedule_theme_poll(Duration::from_millis(timeout_ms));
        query
    }

    fn set_scheme_notifications(&mut self, enabled: bool) {
        match &mut *self.ui.renderer().borrow_mut() {
            InteractiveRenderer::Regular(renderer) => renderer
                .base_mut()
                .set_terminal_color_scheme_notifications(enabled),
            InteractiveRenderer::Fullscreen(renderer) => renderer
                .base_mut()
                .set_terminal_color_scheme_notifications(enabled),
        }
    }

    fn add_scheme_listener(&mut self, listener: Box<dyn FnMut(TerminalColorScheme)>) -> usize {
        match &mut *self.ui.renderer().borrow_mut() {
            InteractiveRenderer::Regular(renderer) => renderer
                .base_mut()
                .on_terminal_color_scheme_change(listener),
            InteractiveRenderer::Fullscreen(renderer) => renderer
                .base_mut()
                .on_terminal_color_scheme_change(listener),
        }
    }

    fn remove_scheme_listener(&mut self, id: usize) {
        match &mut *self.ui.renderer().borrow_mut() {
            InteractiveRenderer::Regular(renderer) => renderer
                .base_mut()
                .remove_terminal_color_scheme_listener(id),
            InteractiveRenderer::Fullscreen(renderer) => renderer
                .base_mut()
                .remove_terminal_color_scheme_listener(id),
        }
    }

    fn invalidate(&mut self) {
        self.ui.invalidate();
    }

    fn request_render(&mut self) {
        self.ui.request_render(false);
    }

    fn render_requested_handle(&self) -> Option<Rc<Cell<bool>>> {
        Some(self.ui.render_requested_handle())
    }
}

impl InteractiveMode {
    pub(super) fn pump_theme(&mut self, ui: &InteractiveTuiReference) {
        let controller = self.inner.borrow_mut().theme_controller.take();
        if let Some(mut controller) = controller {
            controller.pump(&mut RendererThemeHost::new(ui.clone()));
            self.inner.borrow_mut().theme_controller = Some(controller);
        }
    }

    /// 应用主题设置（TS `themeController.applyFromSettings()`；同步部分立即生效）。
    pub(crate) fn apply_theme_from_settings(&mut self) {
        let controller = self.inner.borrow_mut().theme_controller.take();
        let Some(mut controller) = controller else {
            return;
        };
        let ui = self.inner.borrow().ui.clone();
        {
            let mut host = RendererThemeHost::new(ui);
            let future = controller.apply_from_settings(&mut host);
            // 只执行同步部分（应用主题并**发起**终端颜色查询）；查询结果的驱动留给
            // init() 里的 wait_for_terminal_colors。kiana-tui::theme 的
            // `apply_from_settings` 文档保证：丢弃返回的 future 不会丢结果，未就绪的查询
            // 仍留在控制器队列里。
            drop(future);
        }
        self.inner.borrow_mut().theme_controller = Some(controller);
    }

    /// `await themeController.waitForTerminalColors()`。
    pub(super) async fn wait_for_terminal_colors(&mut self) {
        let controller = self.inner.borrow_mut().theme_controller.take();
        let Some(mut controller) = controller else {
            return;
        };
        let ui = self.inner.borrow().ui.clone();
        {
            let mut host = RendererThemeHost::new(ui);
            controller.wait_for_terminal_colors(&mut host).await;
        }
        self.inner.borrow_mut().theme_controller = Some(controller);
    }

    /// `themeController.disableAutoSync()`。
    pub(crate) fn disable_theme_auto_sync(&mut self) {
        let controller = self.inner.borrow_mut().theme_controller.take();
        let Some(mut controller) = controller else {
            return;
        };
        let ui = self.inner.borrow().ui.clone();
        {
            let mut host = RendererThemeHost::new(ui);
            controller.disable_auto_sync(&mut host);
        }
        self.inner.borrow_mut().theme_controller = Some(controller);
    }

    /// `themeController.rebindTui()`（`switchTuiMode` 之后调用）。
    pub(crate) fn rebind_theme_tui(&mut self) {
        let controller = self.inner.borrow_mut().theme_controller.take();
        let Some(mut controller) = controller else {
            return;
        };
        let ui = self.inner.borrow().ui.clone();
        {
            let mut host = RendererThemeHost::new(ui);
            controller.rebind_tui(&mut host);
        }
        self.inner.borrow_mut().theme_controller = Some(controller);
    }
}
