//! 管理交互模式的检查抽屉、命令面板与文档浮层。
//!
//! `InteractiveMode` 把终端尺寸、焦点和按键交给这里管理，最终返回渲染组件或转发选中动作。
//! 检查抽屉要求至少 110 列。上下文视图空间不足时使用文档浮层，已打开的抽屉随终端缩窄关闭。
//!
//! # 屏幕和借用边界
//! 临时界面可从普通屏切到全屏，抽屉和浮层都关闭后恢复普通屏。底部界面占用时禁止进入，
//! 也可抢占现有浮层。状态由当前 TUI 线程的 `Rc<Cell<_>>` 和 `Rc<RefCell<_>>` 共享，
//! 快捷键处理经 `spawn_local` 延后执行。布局回调通过弱引用获取界面，可借用时才刷新语言设置。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use kiana_tui::components::h_stack::HStack;
use kiana_tui::components::v_stack::{StackChild, StackEntryOptions, StackOptions, VStack};
use kiana_tui::layout_node::SharedComponent;
use kiana_tui::sanitizer::{SanitizeOptions, sanitize};
use kiana_tui::theme::Theme;
use kiana_tui::tui::{
    Component, OverlayHandle, OverlayOptions, SizeValue, TuiInputListenerResult, TuiMode,
};

use crate::cockpit::command_palette::{Action, CommandPalette, InputEffect};
use crate::cockpit::inspector_drawer::{InspectorDrawer, InspectorView};
use crate::workbench::operations::i18n::{Locale, MessageKey};

use super::super::{InteractiveMode, shared};
use super::cockpit_overlay::{DocumentView, PaletteView};

const INSPECTOR_MIN_COLUMNS: usize = 110;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::interactive_mode) enum PalettePage {
    Commands,
    Models,
    Themes,
}

struct ThemePreview {
    theme: Arc<Theme>,
    name: Option<String>,
}

#[derive(Default)]
pub(in crate::interactive_mode) struct CockpitSurfaces {
    inspector_open: Rc<Cell<bool>>,
    inspector_focused: Rc<Cell<bool>>,
    inspector: Rc<RefCell<InspectorDrawer>>,
    inspector_rows: Rc<Cell<usize>>,
    overlay: Option<Box<dyn OverlayHandle>>,
    palette_page: Option<PalettePage>,
    palette: Option<Rc<RefCell<CommandPalette>>>,
    document: Option<Rc<RefCell<DocumentView>>>,
    preview_original: Option<ThemePreview>,
    switched_to_fullscreen: bool,
}

#[path = "cockpit_surfaces_shortcuts.rs"]
mod shortcuts;
use shortcuts::Shortcut;

struct DrawerView {
    drawer: Rc<RefCell<InspectorDrawer>>,
    rows: Rc<Cell<usize>>,
    locale: Rc<Cell<Locale>>,
}

impl Component for DrawerView {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.drawer
            .borrow_mut()
            .render(width, self.rows.get(), self.locale.get())
    }
}

impl InteractiveMode {
    pub(in crate::interactive_mode) fn cockpit_locale(&self) -> Locale {
        Locale::from_tag(self.inner.borrow().render_core_host.locale())
    }

    pub(in crate::interactive_mode) fn cockpit_fullscreen_root(
        &self,
        pulse: SharedComponent,
        transcript: VStack,
    ) -> SharedComponent {
        let inner = self.inner.borrow();
        let surfaces = &inner.render_core_host.cockpit_surfaces;
        let open = Rc::clone(&surfaces.inspector_open);
        let rows = Rc::clone(&surfaces.inspector_rows);
        let locale = Rc::new(Cell::new(Locale::from_tag(inner.render_core_host.locale())));
        let drawer: SharedComponent = Rc::new(RefCell::new(DrawerView {
            drawer: Rc::clone(&surfaces.inspector),
            rows: Rc::clone(&rows),
            locale: Rc::clone(&locale),
        }));
        let weak = self.downgrade();
        let content = HStack::new(
            vec![
                StackChild::SharedEntry(shared(&Rc::new(RefCell::new(transcript))), growing()),
                StackChild::SharedEntry(
                    drawer,
                    StackEntryOptions {
                        basis: Some(38.0),
                        shrink: Some(0.0),
                        visible: Some(Rc::new(move |viewport| {
                            if let Some(inner) = weak.upgrade()
                                && let Ok(inner) = inner.try_borrow()
                            {
                                locale.set(Locale::from_tag(inner.render_core_host.locale()));
                            }
                            open.get() && viewport.width >= INSPECTOR_MIN_COLUMNS
                        })),
                        ..Default::default()
                    },
                ),
            ],
            StackOptions::default(),
        );
        shared(&Rc::new(RefCell::new(VStack::new(
            vec![
                StackChild::SharedEntry(
                    pulse,
                    StackEntryOptions {
                        basis: Some(1.0),
                        shrink: Some(0.0),
                        ..Default::default()
                    },
                ),
                StackChild::SharedEntry(shared(&Rc::new(RefCell::new(content))), growing()),
            ],
            StackOptions::default(),
        ))))
    }

    pub(in crate::interactive_mode) fn bind_cockpit_shortcuts(&self) {
        let weak = self.downgrade();
        self.inner
            .borrow()
            .renderer
            .borrow_mut()
            .set_viewport_shortcut_deferral(Rc::new(move || {
                weak.upgrade().is_some_and(|inner| {
                    let mode = InteractiveMode { inner };
                    mode.inner.borrow().active_selector_token.is_some()
                        || mode.cockpit_inspector_focused()
                })
            }));
        let weak = self.downgrade();
        self.inner
            .borrow_mut()
            .ui
            .add_input_listener(Box::new(move |data| {
                let mode = InteractiveMode {
                    inner: weak.upgrade()?,
                };
                let shortcut = mode.cockpit_shortcut(data)?;
                let data = matches!(shortcut, Shortcut::Drawer).then(|| data.to_owned());
                tokio::task::spawn_local(async move {
                    let mut mode = mode;
                    mode.handle_cockpit_shortcut(shortcut, data.as_deref());
                });
                Some(TuiInputListenerResult {
                    consume: Some(true),
                    data: None,
                })
            }));
    }

    pub(in crate::interactive_mode) fn cockpit_drawer(&self) -> Rc<RefCell<InspectorDrawer>> {
        Rc::clone(
            &self
                .inner
                .borrow()
                .render_core_host
                .cockpit_surfaces
                .inspector,
        )
    }

    pub(in crate::interactive_mode) fn cockpit_inspector_open(&self) -> bool {
        self.inner
            .borrow()
            .render_core_host
            .cockpit_surfaces
            .inspector_open
            .get()
    }

    fn cockpit_inspector_focused(&self) -> bool {
        let inner = self.inner.borrow();
        let surfaces = &inner.render_core_host.cockpit_surfaces;
        surfaces.inspector_open.get() && surfaces.inspector_focused.get()
    }

    fn set_cockpit_inspector_focused(&self, focused: bool) {
        let inner = self.inner.borrow();
        let surfaces = &inner.render_core_host.cockpit_surfaces;
        surfaces
            .inspector_focused
            .set(focused && surfaces.inspector_open.get());
    }

    fn cockpit_size(&self) -> (usize, usize) {
        let terminal = self.inner.borrow().ui.terminal();
        let terminal = terminal.borrow();
        (terminal.columns(), terminal.rows())
    }

    pub(in crate::interactive_mode) fn show_cockpit_context(&mut self) {
        if self.cockpit_size().0 >= INSPECTOR_MIN_COLUMNS
            && self.inner.borrow().fullscreen_layout_root.is_some()
        {
            self.open_cockpit_inspector(Some(InspectorView::Context));
            self.set_cockpit_inspector_focused(true);
        } else {
            let drawer = self.cockpit_drawer();
            drawer.borrow_mut().select(InspectorView::Context);
            self.refresh_cockpit_inspector(Rc::clone(&drawer));
            let document = drawer.borrow().context_document(self.cockpit_locale());
            let document = sanitize(&document, SanitizeOptions::default()).replace('\t', "   ");
            self.show_cockpit_document(&document, MessageKey::CockpitPaletteContext);
        }
    }

    fn open_cockpit_inspector(&mut self, view: Option<InspectorView>) {
        let (width, rows) = self.cockpit_size();
        if width < INSPECTOR_MIN_COLUMNS {
            let message = self
                .cockpit_locale()
                .text(MessageKey::CockpitInspectorNarrow);
            self.show_warning(&message);
            return;
        }
        if !self.enter_cockpit_screen() {
            return;
        }
        let drawer = self.cockpit_drawer();
        if let Some(view) = view {
            drawer.borrow_mut().select(view);
        }
        {
            let inner = self.inner.borrow();
            let surfaces = &inner.render_core_host.cockpit_surfaces;
            surfaces.inspector_rows.set(rows.saturating_sub(1));
            surfaces.inspector_open.set(true);
            surfaces.inspector_focused.set(false);
        }
        self.refresh_cockpit_inspector(drawer);
        self.request_render();
    }

    fn close_cockpit_inspector(&mut self) {
        {
            let inner = self.inner.borrow();
            let surfaces = &inner.render_core_host.cockpit_surfaces;
            surfaces.inspector_open.set(false);
            surfaces.inspector_focused.set(false);
        }
        self.leave_cockpit_screen_if_idle();
        self.request_render();
    }

    fn enter_cockpit_screen(&mut self) -> bool {
        if self.cockpit_bottom_is_blocking() || self.inner.borrow().fullscreen_layout_root.is_none()
        {
            return false;
        }
        if self.inner.borrow().ui.mode() == TuiMode::Regular {
            if !self.switch_tui_mode(TuiMode::Fullscreen, true, true) {
                return false;
            }
            let mut inner = self.inner.borrow_mut();
            inner
                .render_core_host
                .cockpit_surfaces
                .switched_to_fullscreen = true;
        }
        true
    }

    pub(in crate::interactive_mode) fn cockpit_transient_screen(&self) -> bool {
        self.inner
            .borrow()
            .render_core_host
            .cockpit_surfaces
            .switched_to_fullscreen
    }

    pub(super) fn cockpit_screen_configured(&mut self, mode: TuiMode) {
        let mut inner = self.inner.borrow_mut();
        let surfaces = &mut inner.render_core_host.cockpit_surfaces;
        surfaces.switched_to_fullscreen = false;
        if mode == TuiMode::Regular {
            surfaces.inspector_open.set(false);
            surfaces.inspector_focused.set(false);
        }
    }

    pub(super) fn stop_cockpit_screen(&mut self) {
        let transient = self.cockpit_transient_screen();
        self.detach_cockpit_overlay();
        self.cockpit_screen_configured(TuiMode::Regular);
        if transient && self.switch_tui_mode(TuiMode::Regular, false, false) {
            self.inner.borrow().renderer.borrow_mut().render_now(false);
        }
    }

    pub(in crate::interactive_mode) fn preempt_cockpit_overlay(&mut self) {
        let open = self
            .inner
            .borrow()
            .render_core_host
            .cockpit_surfaces
            .overlay
            .is_some();
        if open && self.cockpit_bottom_is_blocking() {
            self.close_cockpit_overlay();
        }
    }

    fn leave_cockpit_screen_if_idle(&mut self) {
        let restore = {
            let inner = self.inner.borrow();
            let surfaces = &inner.render_core_host.cockpit_surfaces;
            surfaces.switched_to_fullscreen
                && !surfaces.inspector_open.get()
                && surfaces.overlay.is_none()
        };
        if restore && self.switch_tui_mode(TuiMode::Regular, true, true) {
            let mut inner = self.inner.borrow_mut();
            inner
                .render_core_host
                .cockpit_surfaces
                .switched_to_fullscreen = false;
        }
    }

    pub(in crate::interactive_mode) fn pump_cockpit_surfaces(&mut self) {
        let (width, height) = self.cockpit_size();
        let (palette, document) = {
            let inner = self.inner.borrow();
            let surfaces = &inner.render_core_host.cockpit_surfaces;
            surfaces.inspector_rows.set(height.saturating_sub(1));
            (surfaces.palette.clone(), surfaces.document.clone())
        };
        if let Some(palette) = palette {
            palette.borrow_mut().resize(height);
        }
        if let Some(document) = document {
            document.borrow_mut().resize(height);
        }
        if self.cockpit_inspector_open() {
            if width < INSPECTOR_MIN_COLUMNS {
                self.close_cockpit_inspector();
            } else {
                self.refresh_cockpit_inspector(self.cockpit_drawer());
            }
        } else {
            self.leave_cockpit_screen_if_idle();
        }
    }

    fn open_cockpit_palette(&mut self, page: PalettePage) {
        let (_, rows) = self.cockpit_size();
        let (title, entries) = self.cockpit_palette_entries(page);
        let palette = CommandPalette::new(self.cockpit_locale(), title, entries, rows);
        let mut slot = self.inner.borrow_mut();
        let surfaces = &mut slot.render_core_host.cockpit_surfaces;
        if let Some(existing) = &surfaces.palette {
            let mut palette = palette;
            palette.set_focused(true);
            *existing.borrow_mut() = palette;
            surfaces.palette_page = Some(page);
            return;
        }
        drop(slot);
        if !self.enter_cockpit_screen() {
            return;
        }
        let palette = Rc::new(RefCell::new(palette));
        let component = PaletteView::new(Rc::clone(&palette), self.downgrade());
        let mut inner = self.inner.borrow_mut();
        let overlay = inner.ui.show_overlay(
            Box::new(component),
            OverlayOptions {
                width: Some(SizeValue::Absolute(72.0)),
                max_height: Some(SizeValue::Percent(95.0)),
                ..Default::default()
            },
        );
        let surfaces = &mut inner.render_core_host.cockpit_surfaces;
        surfaces.inspector_focused.set(false);
        surfaces.overlay = Some(overlay);
        surfaces.palette_page = Some(page);
        surfaces.palette = Some(palette);
    }

    pub(in crate::interactive_mode) fn apply_cockpit_palette_effect(
        &mut self,
        effect: InputEffect,
    ) {
        let Some(page) = self
            .inner
            .borrow()
            .render_core_host
            .cockpit_surfaces
            .palette_page
        else {
            return;
        };
        if self.cockpit_bottom_is_blocking() {
            self.close_cockpit_overlay();
            return;
        }
        match effect {
            InputEffect::None => {}
            InputEffect::Close if page != PalettePage::Commands => {
                self.restore_cockpit_theme();
                self.open_cockpit_palette(PalettePage::Commands);
            }
            InputEffect::Close => self.close_cockpit_overlay(),
            InputEffect::Preview(Some(Action::SelectTheme(name)))
                if page == PalettePage::Themes =>
            {
                if let Some(theme) = self.resolve_cockpit_theme(&name) {
                    let mut inner = self.inner.borrow_mut();
                    inner
                        .render_core_host
                        .cockpit_surfaces
                        .preview_original
                        .get_or_insert_with(|| ThemePreview {
                            theme: kiana_tui::theme::current_theme()
                                .unwrap_or_else(|| Arc::clone(&theme)),
                            name: kiana_tui::theme::current_theme_name(),
                        });
                    kiana_tui::theme::set_theme_instance(theme);
                    inner.ui.invalidate();
                }
            }
            InputEffect::Preview(None) if page == PalettePage::Themes => {
                self.restore_cockpit_theme()
            }
            InputEffect::Preview(_) => {}
            InputEffect::Run(Action::OpenModels) => self.open_cockpit_palette(PalettePage::Models),
            InputEffect::Run(Action::OpenThemes) => self.open_cockpit_palette(PalettePage::Themes),
            InputEffect::Run(action) => {
                self.close_cockpit_overlay();
                self.run_cockpit_action(action);
            }
        }
        self.request_render();
    }

    fn restore_cockpit_theme(&mut self) {
        let mut inner = self.inner.borrow_mut();
        if let Some(original) = inner
            .render_core_host
            .cockpit_surfaces
            .preview_original
            .take()
        {
            if !original.name.is_some_and(|name| {
                name != "<in-memory>" && kiana_tui::theme::set_theme(&name, true).success
            }) {
                kiana_tui::theme::set_theme_instance(original.theme);
            }
            inner.ui.invalidate();
        }
    }

    pub(in crate::interactive_mode) fn close_cockpit_overlay(&mut self) {
        self.detach_cockpit_overlay();
        self.leave_cockpit_screen_if_idle();
        self.request_render();
    }

    fn detach_cockpit_overlay(&mut self) {
        self.restore_cockpit_theme();
        let mut handle = {
            let mut inner = self.inner.borrow_mut();
            let surfaces = &mut inner.render_core_host.cockpit_surfaces;
            surfaces.palette_page = None;
            surfaces.palette = None;
            surfaces.document = None;
            surfaces.overlay.take()
        };
        if let Some(handle) = handle.as_mut() {
            handle.hide();
        }
    }

    pub(in crate::interactive_mode) fn show_cockpit_document(
        &mut self,
        text: &str,
        title: MessageKey,
    ) {
        let text = text.to_owned();
        self.show_cockpit_document_with(move |_| text.clone(), title);
    }

    pub(in crate::interactive_mode) fn show_cockpit_document_with(
        &mut self,
        build: impl Fn(usize) -> String + 'static,
        title: MessageKey,
    ) {
        let has_overlay = self
            .inner
            .borrow()
            .render_core_host
            .cockpit_surfaces
            .overlay
            .is_some();
        if has_overlay || !self.enter_cockpit_screen() {
            self.show_panel_text(&build(self.cockpit_size().0));
            return;
        }
        let (_, rows) = self.cockpit_size();
        let view = Rc::new(RefCell::new(DocumentView::new(
            build,
            self.cockpit_locale(),
            title,
            rows,
            self.downgrade(),
        )));
        let mut inner = self.inner.borrow_mut();
        let overlay = inner.ui.show_overlay(
            Box::new(crate::tui_renderer::SharedComponentProxy::new(shared(
                &view,
            ))),
            OverlayOptions {
                width: Some(SizeValue::Percent(100.0)),
                max_height: Some(SizeValue::Percent(100.0)),
                ..Default::default()
            },
        );
        let surfaces = &mut inner.render_core_host.cockpit_surfaces;
        surfaces.inspector_focused.set(false);
        surfaces.document = Some(view);
        surfaces.overlay = Some(overlay);
    }
}

fn growing() -> StackEntryOptions {
    StackEntryOptions {
        basis: Some(0.0),
        grow: Some(1.0),
        min_size: Some(1.0),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use kiana_config::keybindings::{KeyIdList, KeybindingsConfig, KeybindingsManager};

    use super::super::super::InteractiveModeOptions;
    use super::super::super::test_common as common;
    use super::shortcuts::resolve_cockpit_shortcut;
    use super::*;

    #[test]
    fn composer_keeps_typing_and_navigation_keys_while_inspector_is_open() {
        let kb = KeybindingsManager::new(KeybindingsConfig::new(), None);
        for input in [
            "s", "a", "\x1b[D", "\x1b[C", "\x1b[A", "\x1b[B", "\x1b[5~", "\x1b[6~", "\r", "\x1b",
        ] {
            assert_eq!(
                resolve_cockpit_shortcut(input, &kb, true, false, true),
                None,
                "composer input {input:?} must not be hijacked while inspector is unfocused"
            );
        }
        assert_eq!(
            resolve_cockpit_shortcut("\x1bs", &kb, true, false, true),
            Some(Shortcut::Steer)
        );
        assert_eq!(
            resolve_cockpit_shortcut("\x1bo", &kb, true, false, true),
            Some(Shortcut::Expand)
        );
        assert_eq!(
            resolve_cockpit_shortcut("\x1bw", &kb, true, false, false),
            Some(Shortcut::FocusInspector)
        );
        assert_eq!(
            resolve_cockpit_shortcut("\x1bw", &kb, false, false, false),
            None,
            "focus toggle must not intercept alt+w while inspector is closed"
        );
    }

    #[test]
    fn focused_inspector_handles_navigation_without_stealing_bare_s() {
        let kb = KeybindingsManager::new(KeybindingsConfig::new(), None);
        for input in ["\x1b[D", "\x1b[C", "\x1b[A", "\x1b[B", "\x1b[5~", "\x1b[6~"] {
            assert_eq!(
                resolve_cockpit_shortcut(input, &kb, true, true, false),
                Some(Shortcut::Drawer),
                "focused inspector should consume {input:?}"
            );
        }
        assert_eq!(
            resolve_cockpit_shortcut("\r", &kb, true, true, true),
            Some(Shortcut::Drawer)
        );
        assert_eq!(resolve_cockpit_shortcut("\r", &kb, true, true, false), None);
        assert_eq!(
            resolve_cockpit_shortcut("\x1b", &kb, true, true, false),
            Some(Shortcut::Unfocus)
        );
        assert_eq!(resolve_cockpit_shortcut("s", &kb, true, true, false), None);
        assert_eq!(
            resolve_cockpit_shortcut("\x1bs", &kb, true, true, false),
            Some(Shortcut::Steer)
        );
    }

    #[test]
    fn cockpit_shortcuts_follow_keybindings_manager_overrides() {
        let mut overrides = KeybindingsConfig::new();
        overrides.insert(
            "app.cockpit.inspector".to_string(),
            KeyIdList::One("alt+g".to_string()),
        );
        overrides.insert("app.cockpit.palette".to_string(), KeyIdList::Many(vec![]));
        let kb = KeybindingsManager::new(overrides, None);

        assert_eq!(
            resolve_cockpit_shortcut("\x02", &kb, false, false, false),
            None
        );
        assert_eq!(
            resolve_cockpit_shortcut("\x1bg", &kb, false, false, false),
            Some(Shortcut::Inspector)
        );
        assert_eq!(
            resolve_cockpit_shortcut("\x0b", &kb, false, false, false),
            None
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn opening_inspector_leaves_composer_focused_in_interactive_mode() {
        kiana_tui::theme::init_theme(Some("dark"), false);
        common::run_local(async {
            let host = common::runtime_host(common::RuntimeHostOptions::default()).await;
            let terminal = common::TestTerminal::with_size(120, 26);
            let mut mode = InteractiveMode::new(
                host.runtime,
                InteractiveModeOptions {
                    terminal: Some(Box::new(terminal)),
                    ..Default::default()
                },
            );
            mode.init().await;
            mode.open_cockpit_inspector(None);
            assert!(mode.cockpit_inspector_open());
            assert!(!mode.cockpit_inspector_focused());

            for key in ["s", "\x1b[D", "\x1b[C", "\x1b[A", "\x1b[B", "\r", "\x1b"] {
                assert_eq!(
                    mode.cockpit_shortcut(key),
                    None,
                    "open unfocused inspector must not consume {key:?}"
                );
            }
            mode.test_ui_handle_input("s");
            common::yield_tasks(5).await;
            assert_eq!(mode.test_editor_text(), "s");
            assert_eq!(
                mode.cockpit_shortcut("\x1bw"),
                Some(Shortcut::FocusInspector)
            );
            mode.handle_cockpit_shortcut(Shortcut::FocusInspector, None);
            assert!(mode.cockpit_inspector_focused());
            assert_eq!(mode.cockpit_shortcut("\x1b[C"), Some(Shortcut::Drawer));
            assert_eq!(mode.cockpit_shortcut("s"), None);
            mode.handle_cockpit_shortcut(Shortcut::Unfocus, None);
            assert!(!mode.cockpit_inspector_focused());
            assert_eq!(mode.cockpit_shortcut("\x1b[C"), None);
        })
        .await;
    }
}
