//! 管理自动补全菜单、候选选择与应用。
//! 识别斜杠命令和触发字符的上下文。

use std::rc::Rc;

use crate::autocomplete::{AutocompleteItem, AutocompleteProvider, AutocompleteSuggestions};
use crate::components::select_list::{SelectItem, SelectList, SelectListLayoutOptions};
use crate::text::{is_autocomplete_separator, is_js_whitespace, is_whitespace_char, trim_js};

use super::utf16::utf16_prefix;
use super::{
    ApplyCompletionResult, AutocompleteState, DEFAULT_AUTOCOMPLETE_MAX_VISIBLE,
    DEFAULT_AUTOCOMPLETE_TRIGGER_CHARACTERS, Editor,
};

/// 斜杠命令下拉的布局（TS `SLASH_COMMAND_SELECT_LIST_LAYOUT`）。
const SLASH_COMMAND_MIN_PRIMARY_COLUMN_WIDTH: f64 = 12.0;
/// 见 [`SLASH_COMMAND_MIN_PRIMARY_COLUMN_WIDTH`]。
const SLASH_COMMAND_MAX_PRIMARY_COLUMN_WIDTH: f64 = 32.0;

/// 自动补全结果（`applyCompletion` 的输入项）。
fn to_select_item(item: &AutocompleteItem) -> SelectItem {
    let mut select = SelectItem::with_label(item.value.clone(), item.label.clone());
    if let Some(description) = &item.description {
        select = select.with_description(description.clone());
    }
    select
}

/// `trimStart()`（JS 空白集合）。
fn trim_start_js(text: &str) -> &str {
    text.trim_start_matches(is_js_whitespace)
}

/// `autocompleteTriggerPattern.test(text)` / `autocompleteDebouncePattern.test(text)` 的
/// 等价判定（对应 TS 的 `buildTriggerPattern` / `buildDebouncePattern`，见
/// `docs/wiki/reference/spec/tui-components.md` §2.15.2）。
///
/// `debounce` 为 true 时用 debounce 正则的形态（`@` 单独成支，其它触发字符的字符类排除
/// `@`）；否则用 trigger 正则。
///
/// 语义：token 起点是行首或分隔符（JS 空白或 CJK 标点，见
/// [`is_autocomplete_separator`]）之后，允许紧跟 0..n 个 `(`、`[`、`{`、`<` 或反引号；
/// 随后是 `@"…"`（要求到文本末尾都没有第二个 `"`，即“尚未闭合的引号路径”）
/// **或**一个触发字符 + 0..n 个非分隔符字符。
/// 这里手写判定而不用 `regex`：分隔符集合在 [`crate::text`] 里已有单字符判定
/// （`is_autocomplete_separator`），直接复用可避免两套正则方言漂移；正确性由本文件的
/// `TRIGGER_PATTERN_GOLDEN` 金表与 `tests/fixtures/editor_trigger_patterns.json` 的
/// TS 差分测试锁定。
pub(super) fn autocomplete_pattern_matches(
    text: &str,
    trigger_chars: &[char],
    debounce: bool,
) -> bool {
    let chars: Vec<char> = text.chars().collect();

    // token 只能从行首或分隔符之后开始；starts 是全部候选起点（升序）。
    let mut starts: Vec<usize> = vec![0];
    for (index, ch) in chars.iter().enumerate() {
        if is_autocomplete_separator(*ch) {
            starts.push(index + 1);
        }
    }

    // `clean_after[i]` = `chars[i..]` 里没有分隔符。`suffix` 从触发字符的**下一个**字符
    // 开始匹配，所以判定用的是 `clean_after[k + 1]`（触发字符本身可能是分隔符——例如
    // 自定义触发字符是 CJK 标点 `，`，此时它正好落在 `run_end` 上，不能把它自己算进后缀）。
    let mut clean_after = vec![true; chars.len() + 1];
    for i in (0..chars.len()).rev() {
        clean_after[i] = clean_after[i + 1] && !is_autocomplete_separator(chars[i]);
    }

    for start in starts {
        // `[([{<`]*` 是**贪婪**量词：JS 正则引擎在后续分支匹配失败时会逐个交出括号字符
        // （回溯）。触发字符本身可能正是一个括号/反引号（例如自定义触发字符 `(`），
        // 此时必须允许回溯，否则 `"("`、`"x ("` 这类文本会被误判为不匹配。
        let mut run_end = start;
        while run_end < chars.len() && matches!(chars[run_end], '(' | '[' | '{' | '<' | '`') {
            run_end += 1;
        }

        for k in (start..=run_end).rev() {
            if k >= chars.len() {
                continue;
            }
            // 从最右端（离文本末尾最近）向左尝试，对应 JS 正则里贪婪 `[([{<`]*` 在
            // 后续分支失败时的回溯顺序。

            // `@"[^"]*`（引号包裹路径；内部允许空白与 CJK 标点）。
            if chars[k] == '@' && chars.get(k + 1) == Some(&'"') && !chars[k + 2..].contains(&'"') {
                return true;
            }

            if !clean_after[k + 1] {
                continue;
            }

            if debounce && chars[k] == '@' {
                // debounce 的 `@` 分支已在上面的引号形式里处理；这里只剩裸路径形式。
                return true;
            }

            // 非 debounce 时触发字符类里可以含 `@`；debounce 时 `@` 由上面的显式分支
            // 覆盖，不再进入“其它触发字符”类。
            if trigger_chars.contains(&chars[k]) && !(debounce && chars[k] == '@') {
                return true;
            }
        }
    }

    false
}

impl Editor {
    /// `getAutocompleteMaxVisible()`。
    pub fn get_autocomplete_max_visible(&self) -> usize {
        self.autocomplete_max_visible
    }

    /// `setAutocompleteMaxVisible(maxVisible)`。
    ///
    /// 与构造选项同一套归一化：非有限值回到 5，其余 `floor` 后夹到 `[3, 20]`；只有值变化
    /// 时才请求重绘。
    pub fn set_autocomplete_max_visible(&mut self, max_visible: f64) {
        let new_max_visible = if max_visible.is_finite() {
            max_visible.floor().clamp(3.0, 20.0) as usize
        } else {
            DEFAULT_AUTOCOMPLETE_MAX_VISIBLE
        };
        if self.autocomplete_max_visible != new_max_visible {
            self.autocomplete_max_visible = new_max_visible;
            self.tui.request_render();
        }
    }

    /// `setAutocompleteProvider(provider)`。
    ///
    /// 先取消现有补全并丢弃在飞请求（其 `ProviderReturnGuard` 会把旧 provider 放回槽位，
    /// 随后立即被新 provider 覆盖；旧结果即便到达也会因取消信号/请求 id 与快照校验作废）。
    /// 触发字符是**默认 `@`/`#` 与 `provider.trigger_characters()` 的并集**，不是替换；
    /// 过滤规则见 `set_autocomplete_trigger_characters`（拒绝 `/`、空白、非单个 UTF-16
    /// 码元的字符和重复项）。
    pub fn set_autocomplete_provider(&mut self, provider: Box<dyn AutocompleteProvider>) {
        self.cancel_autocomplete();
        // 旧 provider 可能还被在飞 future 独占；先丢弃该 future 把它取回来，
        // 否则它的 Drop guard 稍后会把旧 provider 写回槽位、覆盖新 provider。
        self.autocomplete_in_flight = None;
        let trigger_characters = provider.trigger_characters().unwrap_or_default();
        *self.autocomplete_provider.borrow_mut() = Some(provider);
        self.set_autocomplete_trigger_characters(&trigger_characters);
    }

    /// 是否显示自动补全下拉（`isShowingAutocomplete()`）。
    ///
    /// 纯查询：不会推进防抖/在飞请求。宿主要让到期的防抖定时器生效，
    /// 需调用 [`Editor::tick`]（或触发一次 `render`）。
    pub fn is_showing_autocomplete(&self) -> bool {
        self.autocomplete_state.is_some()
    }

    /// 渲染期内应用列表点击选中的条目（TS `onSelect`）。
    ///
    /// `SelectList` 的 `on_select` 回调拿不到 `&mut Editor`，只能把条目写进共享槽位；
    /// 本方法在 [`Editor::render_editor`] 末尾与鼠标处理之后取走槽位并应用。没有待处理项
    /// 时是 no-op。
    pub(super) fn drain_autocomplete_selection(&mut self) {
        let selected = self.autocomplete_selected.borrow_mut().take();
        let Some(selected) = selected else {
            return;
        };
        self.push_undo_snapshot();
        self.last_action = None;
        let prefix = self.autocomplete_prefix.clone();
        if self.apply_completion_select_item(&selected, &prefix) {
            self.cancel_autocomplete();
            self.emit_change();
        }
    }

    /// `applyCompletion`：返回是否真的应用。
    ///
    /// 先 `reclaim_provider`：若 provider 被在飞 future 独占就丢弃该请求取回。随后同步调用
    /// `provider.apply_completion` 并用返回值整体替换文本/光标。没有 provider 时返回 false。
    /// 本方法不 push 快照、不 `emit_change`、不取消补全——这些由调用方按场景决定。
    pub(super) fn apply_completion(&mut self, item: &AutocompleteItem, prefix: &str) -> bool {
        self.reclaim_provider();
        let result: ApplyCompletionResult = {
            let cell = self.autocomplete_provider.borrow();
            let Some(provider) = cell.as_ref() else {
                return false;
            };
            provider.apply_completion(
                &self.state.lines,
                self.state.cursor_line,
                self.state.cursor_col,
                item,
                prefix,
            )
        };
        self.state.lines = result.lines;
        self.state.cursor_line = result.cursor_line;
        self.set_cursor_col(result.cursor_col);
        true
    }

    /// 应用下拉列表里的选中项（`SelectItem` → `AutocompleteItem`）。
    pub(super) fn apply_completion_select_item(&mut self, item: &SelectItem, prefix: &str) -> bool {
        let autocomplete_item = AutocompleteItem {
            value: item.value.clone(),
            label: item.label.clone(),
            description: item.description.clone(),
        };
        self.apply_completion(&autocomplete_item, prefix)
    }

    /// `getBestAutocompleteMatchIndex(items, prefix)`。
    ///
    /// 优先返回 `value == prefix` 的精确匹配；否则返回第一个 `starts_with(prefix)` 的下标；
    /// `prefix` 为空或无匹配时返回 `None`。用于打开菜单时预选条目。
    fn get_best_autocomplete_match_index(
        &self,
        items: &[AutocompleteItem],
        prefix: &str,
    ) -> Option<usize> {
        if prefix.is_empty() {
            return None;
        }

        let mut first_prefix_index: Option<usize> = None;
        for (i, item) in items.iter().enumerate() {
            if item.value == prefix {
                return Some(i);
            }
            if first_prefix_index.is_none() && item.value.starts_with(prefix) {
                first_prefix_index = Some(i);
            }
        }

        first_prefix_index
    }

    /// `createAutocompleteList(prefix, items)`。
    ///
    /// 斜杠命令（prefix 以 `/` 开头）使用 12/32 列的主列宽布局，其余用默认布局。
    /// `on_select` 不能借用编辑器，因此只把选中项写进共享的 `autocomplete_selected`
    /// 槽位，由 `drain_autocomplete_selection` 在渲染/鼠标处理后取走应用。
    fn create_autocomplete_list(&self, prefix: &str, items: &[AutocompleteItem]) -> SelectList {
        let layout = if prefix.starts_with('/') {
            SelectListLayoutOptions {
                min_primary_column_width: Some(SLASH_COMMAND_MIN_PRIMARY_COLUMN_WIDTH),
                max_primary_column_width: Some(SLASH_COMMAND_MAX_PRIMARY_COLUMN_WIDTH),
                truncate_primary: None,
            }
        } else {
            SelectListLayoutOptions::default()
        };
        let select_items: Vec<SelectItem> = items.iter().map(to_select_item).collect();
        let mut list = SelectList::new(
            select_items,
            self.autocomplete_max_visible,
            self.theme.select_list.clone(),
            layout,
        );
        let selected = Rc::clone(&self.autocomplete_selected);
        list.on_select = Some(Box::new(move |item: &SelectItem| {
            *selected.borrow_mut() = Some(item.clone());
        }));
        list
    }

    /// `handleTabCompletion()`。
    ///
    /// Tab 在两种上下文里含义不同：光标位于第一行（`is_slash_menu_allowed()`）、光标前
    /// 文本经 `trim_start_js` 后以 `/` 开头**且不含 ASCII 空格**时，触发斜杠命令补全（普通
    /// 请求 + `explicit_tab`）；否则强制文件补全（`force`，会先问 provider 的
    /// `should_trigger_file_completion`）。没有可用 provider 时直接返回。
    pub(super) fn handle_tab_completion(&mut self) {
        if !self.provider_available() {
            return;
        }

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();
        let before_cursor = utf16_prefix(&current_line, self.state.cursor_col);

        if self.is_in_slash_command_context(&before_cursor)
            && !trim_start_js(&before_cursor).contains(' ')
        {
            self.handle_slash_command_completion();
        } else {
            self.force_file_autocomplete(true);
        }
    }

    /// `applyAutocompleteSuggestions(suggestions, state)`。
    ///
    /// 保存 provider 返回的 prefix，创建下拉列表，并用
    /// `get_best_autocomplete_match_index` 预选精确/前缀匹配项；最后把菜单状态设为
    /// `state`（`Force` 决定后续按键是否强制重新请求）。不请求重绘，由调用方负责。
    pub(super) fn apply_autocomplete_suggestions(
        &mut self,
        suggestions: AutocompleteSuggestions,
        state: AutocompleteState,
    ) {
        self.autocomplete_prefix = suggestions.prefix.clone();
        self.autocomplete_list =
            Some(self.create_autocomplete_list(&suggestions.prefix, &suggestions.items));

        if let Some(best_match_index) =
            self.get_best_autocomplete_match_index(&suggestions.items, &suggestions.prefix)
            && let Some(list) = &mut self.autocomplete_list
        {
            list.set_selected_index(best_match_index as isize);
        }

        self.autocomplete_state = Some(state);
    }

    /// `clearAutocompleteUi()`。
    ///
    /// 只清菜单状态/列表/prefix，不碰在飞请求与 token；文本不受影响。
    pub(super) fn clear_autocomplete_ui(&mut self) {
        self.autocomplete_state = None;
        self.autocomplete_list = None;
        self.autocomplete_prefix.clear();
    }

    /// `setAutocompleteTriggerCharacters(triggerCharacters)`。
    ///
    /// 从默认集合 `['@', '#']` 出发**追加**，不是替换：跳过 `/`（斜杠命令有独立入口）、
    /// JS 空白、UTF-16 长度不为 1 的字符（与 TS 的 `character.length !== 1` 过滤保持一致：
    /// TS 侧会跳过非单码元字符串）以及已存在的重复项。因此即使 provider 返回空列表，
    /// `@`/`#` 仍可触发。
    fn set_autocomplete_trigger_characters(&mut self, trigger_characters: &[char]) {
        let mut next: Vec<char> = DEFAULT_AUTOCOMPLETE_TRIGGER_CHARACTERS.to_vec();
        for &character in trigger_characters {
            let mut buffer = [0u8; 4];
            let encoded = character.encode_utf8(&mut buffer);
            if character.len_utf16() != 1
                || character == '/'
                || is_whitespace_char(encoded)
                || next.contains(&character)
            {
                continue;
            }
            next.push(character);
        }
        self.autocomplete_trigger_characters = next;
    }

    /// `autocompleteTriggerPattern.test(text)`（trigger 形态，见
    /// [`autocomplete_pattern_matches`]）。
    pub(super) fn matches_trigger_pattern(&self, text: &str) -> bool {
        autocomplete_pattern_matches(text, &self.autocomplete_trigger_characters, false)
    }

    /// `autocompleteDebouncePattern.test(text)`（debounce 形态：`@` 单独成支）。
    pub(super) fn matches_debounce_pattern(&self, text: &str) -> bool {
        autocomplete_pattern_matches(text, &self.autocomplete_trigger_characters, true)
    }

    /// `isSlashMenuAllowed()`：斜杠菜单只允许出现在第一行。
    ///
    /// 斜杠命令必须位于消息开头，因此后续行即使以 `/` 开头也不会弹出菜单。
    fn is_slash_menu_allowed(&self) -> bool {
        self.state.cursor_line == 0
    }

    /// `isAtStartOfMessage()`。
    ///
    /// 第一行且光标前（按 JS 空白 trim）为空或恰好是 `/`。`insert_character` 用它在输入
    /// 第一个 `/` 时立即触发斜杠菜单。
    pub(super) fn is_at_start_of_message(&self) -> bool {
        if !self.is_slash_menu_allowed() {
            return false;
        }
        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();
        let before_cursor = utf16_prefix(&current_line, self.state.cursor_col);
        let trimmed = trim_js(&before_cursor);
        trimmed.is_empty() || trimmed == "/"
    }

    /// `isInSlashCommandContext(textBeforeCursor)`。
    ///
    /// 第一行、且光标前文本 trim 掉前导空白后以 `/` 开头（不要求后面没有空格，参数补全也
    /// 属于该上下文）。
    pub(super) fn is_in_slash_command_context(&self, text_before_cursor: &str) -> bool {
        self.is_slash_menu_allowed() && trim_start_js(text_before_cursor).starts_with('/')
    }
}
