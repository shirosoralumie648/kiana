//! 当前编辑器的适配层，以及渲染树中的共享编辑器代理。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use kiana_tui::autocomplete::AutocompleteProvider;
use kiana_tui::components::editor::EditorImageAttachment;
use kiana_tui::editor_component::EditorTextCallback;
use kiana_tui::tui::{Component, Focusable, TuiMouseEvent, TuiMouseEventResult};

use crate::components::custom_editor::CustomEditor;

use super::BorderColorFn;

/// 当前活动编辑器（TS `interface ActiveEditor extends EditorComponent`）。
///
/// 默认编辑器是 [`CustomEditor`]；扩展可以通过 `setEditorComponent` 换成任意
/// `Box<dyn EditorComponent>`。两种句柄都保留组件在容器里的**代理地址**，供
/// `setFocus(component)` 使用。
pub(crate) enum ActiveEditor {
    /// `this.defaultEditor`。
    Default {
        /// 默认编辑器（同时作为容器子项的共享句柄）。
        handle: Rc<RefCell<CustomEditor>>,
        /// 容器里代理组件的地址。
        address: usize,
    },
    /// 扩展提供的编辑器。
    Custom {
        /// 扩展编辑器（`Box` 共享句柄）。
        handle: Rc<RefCell<Box<dyn kiana_tui::editor_component::EditorComponent>>>,
        /// 容器里代理组件的地址。
        address: usize,
    },
}

impl ActiveEditor {
    /// 组件代理在渲染树里的地址（`setFocus(component)` 用）。
    pub(crate) fn address(&self) -> usize {
        match self {
            ActiveEditor::Default { address, .. } | ActiveEditor::Custom { address, .. } => {
                *address
            }
        }
    }

    /// `getText()`。
    pub(crate) fn get_text(&self) -> String {
        match self {
            ActiveEditor::Default { handle, .. } => handle.borrow().get_text(),
            ActiveEditor::Custom { handle, .. } => handle.borrow().get_text(),
        }
    }

    /// `setText(text)`。
    pub(crate) fn set_text(&self, text: &str) {
        match self {
            ActiveEditor::Default { handle, .. } => handle.borrow_mut().set_text(text),
            ActiveEditor::Custom { handle, .. } => handle.borrow_mut().set_text(text),
        }
    }

    /// `insertTextAtCursor(text)`。
    pub(crate) fn insert_text_at_cursor(&self, text: &str) {
        match self {
            ActiveEditor::Default { handle, .. } => handle.borrow_mut().insert_text_at_cursor(text),
            ActiveEditor::Custom { handle, .. } => handle.borrow_mut().insert_text_at_cursor(text),
        }
    }

    /// `getExpandedText()`。
    pub(crate) fn get_expanded_text(&self) -> String {
        match self {
            ActiveEditor::Default { handle, .. } => handle.borrow().get_expanded_text(),
            ActiveEditor::Custom { handle, .. } => handle.borrow().get_expanded_text(),
        }
    }

    pub(crate) fn with_attachment_editor<T>(
        &self,
        f: impl FnOnce(&mut CustomEditor) -> T,
    ) -> Option<T> {
        match self {
            Self::Default { handle, .. } => Some(f(&mut handle.borrow_mut())),
            Self::Custom { handle, .. } => handle
                .borrow_mut()
                .as_any_mut()?
                .downcast_mut::<CustomEditor>()
                .map(f),
        }
    }

    pub(crate) fn get_image_attachments(&self) -> Vec<EditorImageAttachment> {
        self.with_attachment_editor(|editor| editor.get_image_attachments())
            .unwrap_or_default()
    }

    /// `addToHistory(text)`。
    pub(crate) fn add_to_history(&self, text: &str) {
        match self {
            ActiveEditor::Default { handle, .. } => handle.borrow_mut().add_to_history(text),
            ActiveEditor::Custom { handle, .. } => handle.borrow_mut().add_to_history(text),
        }
    }

    /// `setAutocompleteProvider(provider)`。
    pub(crate) fn set_autocomplete_provider(&self, provider: Box<dyn AutocompleteProvider>) {
        match self {
            ActiveEditor::Default { handle, .. } => {
                handle.borrow_mut().set_autocomplete_provider(provider)
            }
            // TS 的 `this.editor.setAutocompleteProvider?.(provider)`：扩展编辑器实现
            // `EditorComponent::set_autocomplete_provider`（参数是 `Box<dyn Any>`），
            // `CustomEditor` 的 downcast 目标同样是 `Box<dyn AutocompleteProvider>`。
            ActiveEditor::Custom { handle, .. } => handle
                .borrow_mut()
                .set_autocomplete_provider(Box::new(provider)),
        }
    }

    /// `setPaddingX(padding)`。
    pub(crate) fn set_padding_x(&self, padding: usize) {
        match self {
            ActiveEditor::Default { handle, .. } => {
                handle.borrow_mut().set_padding_x(padding as f64)
            }
            ActiveEditor::Custom { handle, .. } => handle.borrow_mut().set_padding_x(padding),
        }
    }

    /// `setAutocompleteMaxVisible(n)`。
    pub(crate) fn set_autocomplete_max_visible(&self, max_visible: usize) {
        match self {
            ActiveEditor::Default { handle, .. } => handle
                .borrow_mut()
                .set_autocomplete_max_visible(max_visible as f64),
            ActiveEditor::Custom { handle, .. } => handle
                .borrow_mut()
                .set_autocomplete_max_visible(max_visible),
        }
    }

    /// `borderColor = fn`。
    pub(crate) fn set_border_color(&self, color: Option<BorderColorFn>) {
        match self {
            ActiveEditor::Default { handle, .. } => match color {
                Some(color) => handle.borrow_mut().set_border_color_fn(Arc::from(color)),
                None => handle
                    .borrow_mut()
                    .set_border_color_fn(Arc::new(|text: &str| text.to_string())),
            },
            ActiveEditor::Custom { handle, .. } => {
                let color: Option<kiana_tui::editor_component::EditorBorderColor> =
                    color.map(|color| color as kiana_tui::editor_component::EditorBorderColor);
                handle.borrow_mut().set_border_color(color)
            }
        }
    }

    /// `onSubmit = fn`。
    pub(crate) fn set_on_submit(&self, callback: Option<EditorTextCallback>) {
        match self {
            ActiveEditor::Default { handle, .. } => handle.borrow_mut().set_on_submit(callback),
            ActiveEditor::Custom { handle, .. } => handle.borrow_mut().set_on_submit(callback),
        }
    }

    /// `onChange = fn`。
    pub(crate) fn set_on_change(&self, callback: Option<EditorTextCallback>) {
        match self {
            ActiveEditor::Default { handle, .. } => handle.borrow_mut().set_on_change(callback),
            ActiveEditor::Custom { handle, .. } => handle.borrow_mut().set_on_change(callback),
        }
    }
}

/// `Rc<RefCell<Box<dyn EditorComponent>>>` 的容器代理。
pub(crate) struct EditorComponentProxy(
    pub(super) Rc<RefCell<Box<dyn kiana_tui::editor_component::EditorComponent>>>,
);

impl EditorComponentProxy {
    /// 装箱代理并返回它在渲染树里的组件地址。
    ///
    /// 地址必须取**装箱后**的 `Box` 值（`Box` 移动时堆地址不变）；在装箱前对栈上的
    /// 临时值取地址会得到一个已失效的地址，`ui.setFocus(editor)` 永远解析不到组件，
    /// 键盘输入全部丢失。返回的 `Box` 直接交给 `Container::add_child`。
    pub(crate) fn new(
        handle: Rc<RefCell<Box<dyn kiana_tui::editor_component::EditorComponent>>>,
    ) -> (Box<Self>, usize) {
        let boxed = Box::new(EditorComponentProxy(handle));
        let address = boxed.as_ref() as *const Self as *const () as usize;
        (boxed, address)
    }
}

impl Component for EditorComponentProxy {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.0.borrow_mut().render(width)
    }

    fn handle_input(&mut self, data: &str) {
        self.0.borrow_mut().handle_input(data);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        self.0.borrow_mut().handle_mouse(event)
    }

    fn wants_key_release(&self) -> bool {
        self.0.borrow().wants_key_release()
    }

    fn handles_input(&self) -> bool {
        self.0.borrow().handles_input()
    }

    fn invalidate(&mut self) {
        self.0.borrow_mut().invalidate();
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        let focusable = self
            .0
            .try_borrow_mut()
            .map(|mut component| component.as_focusable().is_some())
            .unwrap_or(false);
        focusable.then_some(self as &mut dyn Focusable)
    }
}

impl Focusable for EditorComponentProxy {
    fn focused(&self) -> bool {
        self.0
            .borrow_mut()
            .as_focusable()
            .map(|focusable| focusable.focused())
            .unwrap_or(false)
    }

    fn set_focused(&mut self, focused: bool) {
        if let Some(focusable) = self.0.borrow_mut().as_focusable() {
            focusable.set_focused(focused);
        }
    }
}

/// `defaultEditor` 的容器代理（与 [`EditorComponentProxy`] 相同，只是类型具体）。
pub(super) struct DefaultEditorProxy(pub(super) Rc<RefCell<CustomEditor>>);

impl DefaultEditorProxy {
    /// 装箱代理并返回它在渲染树里的组件地址（语义同 [`EditorComponentProxy::new`]）。
    pub(super) fn new(handle: Rc<RefCell<CustomEditor>>) -> (Box<Self>, usize) {
        let boxed = Box::new(DefaultEditorProxy(handle));
        let address = boxed.as_ref() as *const Self as *const () as usize;
        (boxed, address)
    }
}

impl Component for DefaultEditorProxy {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.0.borrow_mut().render(width)
    }

    fn handle_input(&mut self, data: &str) {
        self.0.borrow_mut().handle_input(data);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        self.0.borrow_mut().handle_mouse(event)
    }

    fn wants_key_release(&self) -> bool {
        self.0.borrow().wants_key_release()
    }

    fn handles_input(&self) -> bool {
        self.0.borrow().handles_input()
    }

    fn invalidate(&mut self) {
        self.0.borrow_mut().invalidate();
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        let focusable = self
            .0
            .try_borrow_mut()
            .map(|mut component| component.as_focusable().is_some())
            .unwrap_or(false);
        focusable.then_some(self as &mut dyn Focusable)
    }
}

impl Focusable for DefaultEditorProxy {
    fn focused(&self) -> bool {
        self.0
            .borrow_mut()
            .as_focusable()
            .map(|focusable| focusable.focused())
            .unwrap_or(false)
    }

    fn set_focused(&mut self, focused: bool) {
        if let Some(focusable) = self.0.borrow_mut().as_focusable() {
            focusable.set_focused(focused);
        }
    }
}
