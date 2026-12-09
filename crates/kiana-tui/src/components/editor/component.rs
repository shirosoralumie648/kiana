//! 构造多行编辑器及其初始状态。
//! 实现宿主使用的组件、焦点和编辑器接口。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::autocomplete::AutocompleteProvider;
use crate::editor_component::{AutocompleteProviderObject, EditorBorderColor, EditorComponent};
use crate::text::{KillRing, UndoStack};
use crate::tui::{Focusable, TuiMouseEvent, TuiMouseEventResult};

use super::autocomplete_request::monotonic_clock;
use super::{
    Component, DEFAULT_AUTOCOMPLETE_MAX_VISIBLE, DEFAULT_AUTOCOMPLETE_TRIGGER_CHARACTERS, Editor,
    EditorOptions, EditorState, EditorTextCallback, EditorTheme, EditorTui, NoopTimer,
    PasteCollapseConfig,
};

impl Editor {
    /// `constructor(tui, theme, options = {})`。
    ///
    /// 初始状态是单行空文本、光标 `(0, 0)`。`last_width` 先置 80（首次 render 之前的
    /// 光标移动/鼠标命中使用这个占位宽度），`rendered_visible_line_count` 置 1、
    /// `rendered_autocomplete_height` 置 0。选项归一化规则见 [`EditorOptions`]。
    pub fn new(tui: EditorTui, theme: EditorTheme, options: EditorOptions) -> Self {
        let padding_x = options
            .padding_x
            .map(|value| {
                if value.is_finite() {
                    value.max(0.0).floor() as usize
                } else {
                    0
                }
            })
            .unwrap_or(0);
        let autocomplete_max_visible = options
            .autocomplete_max_visible
            .map(|value| {
                if value.is_finite() {
                    let floored = value.floor();
                    floored.clamp(3.0, 20.0) as usize
                } else {
                    DEFAULT_AUTOCOMPLETE_MAX_VISIBLE
                }
            })
            .unwrap_or(DEFAULT_AUTOCOMPLETE_MAX_VISIBLE);
        let border_color = Arc::clone(&theme.border_color);
        Editor {
            state: EditorState {
                lines: vec![String::new()],
                cursor_line: 0,
                cursor_col: 0,
            },
            focused: false,
            tui,
            theme,
            padding_x,
            last_width: 80,
            rendered_visible_line_count: 1,
            rendered_autocomplete_height: 0,
            scroll_offset: 0,
            border_color,
            top_border_renderer: None,
            bottom_border_renderer: None,
            autocomplete_provider: Rc::new(RefCell::new(None)),
            autocomplete_trigger_characters: DEFAULT_AUTOCOMPLETE_TRIGGER_CHARACTERS.to_vec(),
            autocomplete_list: None,
            autocomplete_selected: Rc::new(RefCell::new(None)),
            autocomplete_state: None,
            autocomplete_prefix: String::new(),
            autocomplete_max_visible,
            autocomplete_controller: None,
            autocomplete_in_flight: None,
            autocomplete_pending_debounce: None,
            autocomplete_queued: None,
            autocomplete_deferred_force: None,
            autocomplete_start_token: 0,
            autocomplete_request_id: 0,
            pastes: BTreeMap::new(),
            paste_counter: 0,
            paste_collapse: PasteCollapseConfig::default(),
            paste_store: None,
            images: BTreeMap::new(),
            image_counter: 0,
            on_submit_with_images: None,
            bracketed_paste: Default::default(),
            history: Vec::new(),
            history_index: -1,
            history_draft: None,
            kill_ring: KillRing::new(),
            last_action: None,
            jump_mode: None,
            preferred_visual_col: None,
            snapped_from_cursor_col: None,
            undo_stack: UndoStack::new(),
            on_submit: None,
            on_change: None,
            disable_submit: false,
            clock: Rc::new(monotonic_clock),
            timer: Box::new(NoopTimer),
        }
    }
}

// ============================================================================
// trait 实现
// ============================================================================

impl Component for Editor {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.render_editor(width)
    }

    fn handle_input(&mut self, data: &str) {
        self.handle_input_data(data);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        self.handle_mouse_event(event)
    }

    fn invalidate(&mut self) {
        // 编辑器没有渲染缓存。
    }

    /// TS 的 `class Editor implements Component, Focusable`：`isFocusable()` 依据
    /// `"focused" in component` 判定为真，因此点击编辑器可以把焦点交给它。
    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

impl Focusable for Editor {
    fn focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        // 焦点只影响渲染时是否写 CURSOR_MARKER；键盘事件的路由由宿主完成，本实现不转发。
        self.focused = focused;
    }
}

// ============================================================================
// EditorComponent（TS 里 `class Editor implements Component, Focusable` 结构化满足
// `editor-component.ts` 的 `EditorComponent`；下游可把内置编辑器直接当接口用）
// ============================================================================

impl EditorComponent for Editor {
    fn get_text(&self) -> String {
        Editor::get_text(self)
    }

    fn set_text(&mut self, text: &str) {
        Editor::set_text(self, text);
    }

    fn set_on_submit(&mut self, callback: Option<EditorTextCallback>) {
        self.on_submit = callback;
    }

    fn set_on_change(&mut self, callback: Option<EditorTextCallback>) {
        self.on_change = callback;
    }

    fn add_to_history(&mut self, text: &str) {
        Editor::add_to_history(self, text);
    }

    fn insert_text_at_cursor(&mut self, text: &str) {
        Editor::insert_text_at_cursor(self, text);
    }

    fn get_expanded_text(&self) -> String {
        Editor::get_expanded_text(self)
    }

    fn set_padding_x(&mut self, padding: usize) {
        Editor::set_padding_x(self, padding as f64);
    }

    fn set_autocomplete_max_visible(&mut self, max_visible: usize) {
        Editor::set_autocomplete_max_visible(self, max_visible as f64);
    }

    fn set_autocomplete_provider(&mut self, provider: AutocompleteProviderObject) {
        // 载荷约定为 `Box<dyn AutocompleteProvider>`（见
        // [`crate::editor_component::AutocompleteProviderObject`]）；无法识别时忽略。
        // 注意：具体类型上的调用会命中同名 inherent 方法（接受 `Box<dyn AutocompleteProvider>`）。
        if let Ok(provider) = provider.downcast::<Box<dyn AutocompleteProvider>>() {
            Editor::set_autocomplete_provider(self, *provider);
        }
    }

    fn set_border_color(&mut self, color: Option<EditorBorderColor>) {
        // `None` 表示不设置颜色：恢复恒等着色（不加 ANSI）。
        self.border_color = match color {
            Some(color) => Arc::from(color),
            None => Arc::new(|text: &str| text.to_string()),
        };
    }

    fn border_color(&self, text: &str) -> String {
        (self.border_color)(text)
    }
}
