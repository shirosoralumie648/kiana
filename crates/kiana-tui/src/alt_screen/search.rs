//! 管理搜索 overlay、匹配索引、当前匹配项、导航与高亮。
//! 输入与鼠标模块驱动搜索，渲染模块在帧内刷新匹配并应用高亮。

use super::*;

/// 搜索选择模式（TS `SearchSelectionMode`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchSelectionMode {
    Query,
    Retain,
    Next,
    Previous,
}

/// 活动搜索（TS `ActiveSearch`）。
pub(super) struct ActiveSearch {
    component: SharedComponent,
    index: AltScreenSearchIndex,
    pub(super) overlay: Option<Box<dyn OverlayHandle>>,
    query: String,
    matches: Rc<Vec<AltScreenSearchMatch>>,
    selected_index: isize,
    selected_key: Option<String>,
    anchor_row: usize,
    selection_mode: SearchSelectionMode,
}

/// 搜索高亮区间（TS `SearchHighlightRange`）。
#[derive(Debug, Clone, Copy)]
struct SearchHighlightRange {
    start_col: usize,
    end_col: usize,
    current: bool,
}

impl TuiAltScreen {
    /// `activeSearch?.overlay?.isFocused()`：没有活动搜索或 overlay 尚未创建时返回 `false`。
    pub(super) fn active_search_overlay_focused(&self) -> bool {
        let mut state = self.state.borrow_mut();
        let Some(search) = state.active_search.as_mut() else {
            return false;
        };
        let Some(overlay) = search.overlay.as_mut() else {
            return false;
        };
        overlay.is_focused()
    }

    /// `setHoveredNavigationDirection(direction)`（无搜索时返回 false）。
    ///
    /// 返回值 = 搜索组件的 hover 状态是否发生变化；组件类型不符（向下转型失败）按无变化处理。
    pub(super) fn set_search_hovered_direction(&mut self, direction: Option<i8>) -> bool {
        let mut state = self.state.borrow_mut();
        let Some(search) = state.active_search.as_mut() else {
            return false;
        };
        with_search_component(&search.component, |component| {
            component.set_hovered_navigation_direction(direction)
        })
        .unwrap_or(false)
    }

    // -- 搜索 -------------------------------------------------------------

    /// `toggleSearch()`：已有搜索时关闭，否则创建搜索输入组件并在右上角显示 overlay
    /// （宽度 40%、最小 32 列、四周留 1 格边距）。
    ///
    /// 输入组件的查询回调通过 `Weak<RefCell<AltState>>` 只写 `pending_query`：回调发生在
    /// `TuiBase.handle_terminal_input` 期间，此时不能再借用 `TuiAltScreen`；查询会在输入
    /// 分发结束后由 [`TuiAltScreen::handle_terminal_input`] 应用。
    pub(super) fn toggle_search(&mut self) {
        if self.state.borrow().active_search.is_some() {
            self.close_search();
            return;
        }
        let state_weak: Weak<RefCell<AltState>> = Rc::downgrade(&self.state);
        let on_query_change: Box<dyn FnMut(&str)> = Box::new(move |query: &str| {
            if let Some(state) = state_weak.upgrade() {
                state.borrow_mut().pending_query = Some(query.to_string());
            }
        });
        let component: Rc<RefCell<AltScreenSearchComponent>> =
            Rc::new(RefCell::new(AltScreenSearchComponent::new(
                on_query_change,
                Some(Rc::clone(&self.search_navigation_button_style)),
            )));
        let component_shared: SharedComponent = component.clone();

        let anchor_row = self.primary_scroll_state().scroll_top();
        let mut state = self.state.borrow_mut();
        state.active_search = Some(ActiveSearch {
            component: Rc::clone(&component_shared),
            index: AltScreenSearchIndex::new(),
            overlay: None,
            query: String::new(),
            matches: Rc::new(Vec::new()),
            selected_index: -1,
            selected_key: None,
            anchor_row,
            selection_mode: SearchSelectionMode::Query,
        });
        drop(state);
        let overlay = self.base.show_overlay(
            Box::new(SharedProxy::new(component_shared)),
            OverlayOptions {
                anchor: Some(OverlayAnchor::TopRight),
                width: Some(SizeValue::Percent(40.0)),
                min_width: Some(32.0),
                margin: Some(OverlayMarginValue::All(1.0)),
                ..Default::default()
            },
        );
        if let Some(search) = self.state.borrow_mut().active_search.as_mut() {
            search.overlay = Some(overlay);
        }
    }

    /// `closeSearch()`：丢弃搜索状态、隐藏 overlay 并请求一帧；没有搜索时无操作。
    pub(super) fn close_search(&mut self) {
        let search = self.state.borrow_mut().active_search.take();
        let Some(mut search) = search else {
            return;
        };
        if let Some(mut overlay) = search.overlay.take() {
            overlay.hide();
        }
        self.request_render(false);
    }

    /// `updateSearchQuery(query)`：记录新查询并重置选择模式；真正的匹配与选中项在下一帧
    /// 的 `refresh_search` 里计算。
    ///
    /// 查询未变化时直接返回。`anchor_row` 取当前选中匹配的首行（若有），否则取主滚动视图
    /// 当前顶部——它决定 `Query` 模式下选中"离视口最近的下一个匹配"。
    pub(super) fn update_search_query(&mut self, query: &str) {
        let primary_top = self.primary_scroll_state().scroll_top();
        let mut state = self.state.borrow_mut();
        let Some(search) = state.active_search.as_mut() else {
            return;
        };
        if query == search.query {
            return;
        }
        let selected_row = if search.selected_index >= 0 {
            search
                .matches
                .get(search.selected_index as usize)
                .and_then(|match_| match_.segments.first())
                .map(|segment| segment.row)
        } else {
            None
        };
        search.anchor_row = selected_row.unwrap_or(primary_top);
        search.query = query.to_string();
        search.selection_mode = SearchSelectionMode::Query;
        let component = Rc::clone(&search.component);
        with_search_component(&component, |component| component.set_result(-1, 0));
        drop(state);
        self.request_render(false);
    }

    /// `navigateSearch(direction)`：只记录 Next/Previous 模式并请求一帧；实际选中项的
    /// 循环移动在下一帧的 `refresh_search` 里完成（查询为空时无操作）。
    pub(super) fn navigate_search(&mut self, direction: i8) {
        let mut state = self.state.borrow_mut();
        let Some(search) = state.active_search.as_mut() else {
            return;
        };
        if search.query.is_empty() {
            return;
        }
        search.selection_mode = if direction < 0 {
            SearchSelectionMode::Previous
        } else {
            SearchSelectionMode::Next
        };
        drop(state);
        self.request_render(false);
    }

    /// `getSearchNavigationDirectionAt(x, y)`：指针在搜索 overlay 的当前 bounds 内时，把坐标
    /// 转成 overlay 局部行列交给搜索组件判断命中哪个导航按钮（-1 上一个 / 1 下一个）。
    /// overlay 未渲染（`bounds()` 为 `None`）或指针在外时返回 `None`。
    fn get_search_navigation_direction_at(&mut self, x: isize, y: isize) -> Option<i8> {
        let mut state = self.state.borrow_mut();
        let search = state.active_search.as_mut()?;
        let bounds = search
            .overlay
            .as_mut()
            .and_then(|overlay| overlay.bounds())?;
        if x < bounds.col as isize
            || x >= (bounds.col + bounds.width) as isize
            || y < bounds.row as isize
            || y >= (bounds.row + bounds.height) as isize
        {
            return None;
        }
        let row = y - bounds.row as isize;
        let column = x - bounds.col as isize;
        if row < 0 || column < 0 {
            return None;
        }
        with_search_component(&search.component, |component| {
            component.get_navigation_direction_at(row as usize, column as usize)
        })
        .flatten()
    }

    /// `handleSearchMouseEvent(event)`。
    ///
    /// 先按指针位置更新导航按钮的 hover（变化时请求一帧，即使只是移动），再决定是否导航：
    /// 只有左键按下且命中按钮才返回 `true`（事件被搜索消费）。
    pub(super) fn handle_search_mouse_event(&mut self, event: &SgrMouseEvent) -> bool {
        if self.state.borrow().active_search.is_none() {
            return false;
        }
        let direction = self.get_search_navigation_direction_at(event.x, event.y);
        if self.set_search_hovered_direction(direction) {
            self.request_render(false);
        }
        if direction.is_none() || event.release || event.button & 32 != 0 || event.button & 3 != 0 {
            return false;
        }
        self.navigate_search(direction.expect("checked above"));
        true
    }

    /// `refreshSearch(layout)` → 是否需要重新布局。
    ///
    /// 每次 `do_render` 在布局之后调用：把主滚动视图的内容行交给搜索索引，按当前
    /// `selection_mode` 决定选中项，写回搜索组件，并在 Query/Next/Previous 模式下把选中的
    /// 匹配滚进视口。
    ///
    /// 模式（`SearchSelectionMode`）：
    /// - `Query`：查询变化后的首次选择，选第一个首行 >= `anchor_row` 的匹配（没有则回绕到
    ///   第一个），即从当前视口附近开始找；
    /// - `Next` / `Previous`：从上次选中项（匹配数组变化时用 key 重新定位）循环移动一格；
    /// - `Retain`：保持/恢复上次选中的匹配（匹配数组变化时按 key 定位，找不到则夹取旧下标）；
    ///   内容与查询都未变时直接返回，不再重算。
    ///
    /// 返回值只表示"选中匹配导致滚动位置变化，需要重新布局一次"；`do_render` 据此重排
    /// 一次（不会循环重排）。
    pub(super) fn refresh_search(&mut self, layout: &LayoutFrame) -> bool {
        if self.state.borrow().active_search.is_none() {
            return false;
        }
        let scroll_view = layout
            .primary_scroll_view
            .clone()
            .unwrap_or_else(|| Rc::clone(&self.implicit_state));
        let box_ = get_scroll_view_box(layout, &scroll_view);
        // 搜索只索引主滚动视图的内容行；布局里拿不到内容行时清空结果。
        let lines = box_.and_then(|box_| box_.scroll_content_lines.clone());
        let mut state = self.state.borrow_mut();
        let Some(search) = state.active_search.as_mut() else {
            return false;
        };
        let Some(lines) = lines else {
            search.matches = Rc::new(Vec::new());
            search.selected_index = -1;
            search.selected_key = None;
            search.selection_mode = SearchSelectionMode::Retain;
            let component = Rc::clone(&search.component);
            with_search_component(&component, |component| component.set_result(-1, 0));
            return false;
        };
        if trim_js(&search.query).is_empty() {
            search.matches = Rc::new(Vec::new());
            search.selected_index = -1;
            search.selected_key = None;
            search.selection_mode = SearchSelectionMode::Retain;
            let component = Rc::clone(&search.component);
            with_search_component(&component, |component| component.set_result(-1, 0));
            return false;
        }

        // Retain 模式不强制把选中项滚进视口；其余模式在选中项确定后要 reveal。
        let should_reveal_selection = search.selection_mode != SearchSelectionMode::Retain;
        // `changed` = 内容行或规范化 query 变化；匹配数组未变且为 Retain 时无需任何重算。
        let result = search.index.search(&lines, &search.query);
        let matches = Rc::clone(&result.matches);
        search.matches = matches;
        if !result.changed && search.selection_mode == SearchSelectionMode::Retain {
            return false;
        }

        let matches = Rc::clone(&search.matches);
        // 匹配数组变化时用上次选中的 key 在新数组里重新定位（选中同一处匹配）；否则沿用
        // 旧下标。key 由匹配的首尾位置拼成，见 `get_alt_screen_search_match_key`。
        let exact_index: isize = if result.changed {
            match &search.selected_key {
                Some(key) => matches
                    .iter()
                    .position(|match_| &get_alt_screen_search_match_key(match_) == key)
                    .map(|index| index as isize)
                    .unwrap_or(-1),
                None => -1,
            }
        } else {
            search.selected_index
        };
        let mut selected_index: isize = -1;
        if !matches.is_empty() {
            let length = matches.len() as isize;
            // 匹配按行递增（索引按语料顺序生成），因此 Query 模式可以二分：
            // 找第一个"首段行号 >= anchor_row"的匹配；都更早时回绕到第一个。
            match search.selection_mode {
                SearchSelectionMode::Query => {
                    let mut low = 0isize;
                    let mut high = length;
                    while low < high {
                        let middle = low + (high - low) / 2;
                        let row = matches[middle as usize]
                            .segments
                            .first()
                            .map(|segment| segment.row)
                            .unwrap_or(0);
                        if row < search.anchor_row {
                            low = middle + 1;
                        } else {
                            high = middle;
                        }
                    }
                    selected_index = if low < length { low } else { 0 };
                }
                // Next/Previous 在匹配数组上循环移动（越界回绕）；Retain 优先保留 key 命中的
                // 下标，否则把旧下标夹取到 [0, len-1]。
                SearchSelectionMode::Next => {
                    let base = if exact_index >= 0 {
                        exact_index
                    } else {
                        search.selected_index.min(length - 1)
                    };
                    selected_index = if base < 0 { 0 } else { (base + 1) % length };
                }
                SearchSelectionMode::Previous => {
                    let base = if exact_index >= 0 {
                        exact_index
                    } else {
                        search.selected_index.min(length - 1)
                    };
                    selected_index = if base < 0 {
                        length - 1
                    } else {
                        (base - 1 + length) % length
                    };
                }
                SearchSelectionMode::Retain => {
                    selected_index = if exact_index >= 0 {
                        exact_index
                    } else {
                        search.selected_index.max(0).min(length - 1)
                    };
                }
            }
        }

        // 记录选中项并把 "第几个/共几个" 写回搜索组件；之后统一回到 Retain，避免每次渲染
        // 都重复执行 Query/Next/Previous 的选择策略。
        search.selected_index = selected_index;
        search.selected_key = if selected_index >= 0 {
            Some(get_alt_screen_search_match_key(
                &matches[selected_index as usize],
            ))
        } else {
            None
        };
        search.selection_mode = SearchSelectionMode::Retain;
        let component = Rc::clone(&search.component);
        with_search_component(&component, |component| {
            component.set_result(selected_index, matches.len())
        });
        if !should_reveal_selection {
            return false;
        }

        // 把选中匹配滚进视口：完全可见时保持不动；否则把首行放到距顶部 1/3 视口处，
        // 并传 `disable_follow = true`（即使目标恰为内容末尾也不重新启用 follow-end）。
        // 返回值 = 滚动位置是否真的变化（`do_render` 据此决定是否重排一次）。
        let selected = matches.get(selected_index.max(0) as usize);
        let first_segment = selected.and_then(|match_| match_.segments.first());
        let last_segment = selected.and_then(|match_| match_.segments.last());
        let (Some(first_segment), Some(last_segment)) = (first_segment, last_segment) else {
            return false;
        };
        if scroll_view.viewport_height() == 0 {
            return false;
        }
        let before = scroll_view.scroll_top();
        let visible_bottom = before + scroll_view.viewport_height() - 1;
        let mut target = before;
        if first_segment.row < before || last_segment.row > visible_bottom {
            target = first_segment
                .row
                .saturating_sub(scroll_view.viewport_height() / 3);
        }
        if let Some(control) = scroll_view.scroll_view_control() {
            control.scroll_to(target as f64, true);
        }
        scroll_view.scroll_top() != before
    }

    // -- 高亮与合成 -------------------------------------------------------

    /// `applySearchTextHighlight(text, current)`。
    ///
    /// 按 `current` 选择"当前匹配"或"普通匹配"样式函数，只给 ANSI 码之间的纯文本片段套样式，
    /// 原有 SGR 序列逐字保留。
    fn apply_search_text_highlight(&self, text: &str, current: bool) -> String {
        let style = if current {
            &self.search_current_match_style
        } else {
            &self.search_match_style
        };
        let mut result = String::new();
        let mut plain_start = 0usize;
        let mut index = 0usize;
        while index < text.len() {
            let Some(ansi) = extract_ansi_code(text, index) else {
                index += text[index..]
                    .chars()
                    .next()
                    .map(char::len_utf8)
                    .unwrap_or(1);
                continue;
            };
            if index > plain_start {
                result.push_str(&style(&text[plain_start..index]));
            }
            result.push_str(&ansi.code);
            index += ansi.length;
            plain_start = index;
        }
        if plain_start < text.len() {
            result.push_str(&style(&text[plain_start..]));
        }
        result
    }

    /// `applySearchHighlights(screen, layout)`。
    ///
    /// 只处理主滚动视图可见区域内的匹配：先用二分跳过完全在视口上方的匹配，再按内容行
    /// 映射回屏幕行、把每段列范围裁剪到视口与滚动条列，最后逐行从右往左重建高亮片段。
    /// 有选中项（`selected_index >= 0`）才工作，否则原样返回。
    pub(super) fn apply_search_highlights(
        &self,
        screen: Vec<String>,
        layout: &LayoutFrame,
    ) -> Vec<String> {
        let (selected_index, matches) = {
            let state = self.state.borrow();
            let Some(search) = state.active_search.as_ref() else {
                return screen;
            };
            if search.selected_index < 0 || search.matches.is_empty() {
                return screen;
            }
            (search.selected_index as usize, Rc::clone(&search.matches))
        };
        let scroll_view = layout
            .primary_scroll_view
            .clone()
            .unwrap_or_else(|| Rc::clone(&self.implicit_state));
        let Some(box_) = get_scroll_view_box(layout, &scroll_view) else {
            return screen;
        };

        // 可见窗口：屏幕行/列先与布局盒的 rect、clip 取交集；列方向再避开滚动条列。
        // 内容行由屏幕行减去盒子原点再加上 scrollTop 得到。
        let mut ranges_by_row: IndexMap<usize, Vec<SearchHighlightRange>> = IndexMap::new();
        let scrollbar_column = get_scrollbar_geometry(box_).map(|geometry| geometry.column);
        let min_row = 0isize.max(box_.rect.y).max(box_.clip.y);
        let max_row = (screen.len() as isize)
            .min(box_.rect.y + box_.rect.height as isize)
            .min(box_.clip.y + box_.clip.height as isize);
        let min_column = 0isize.max(box_.rect.x).max(box_.clip.x);
        let max_column = (self.terminal_columns() as isize)
            .min(box_.rect.x + box_.rect.width as isize)
            .min(box_.clip.x + box_.clip.width as isize)
            .min(scrollbar_column.unwrap_or(isize::MAX));
        let min_content_row = scroll_view.scroll_top() as isize + min_row - box_.rect.y;
        let max_content_row = scroll_view.scroll_top() as isize + max_row - box_.rect.y - 1;

        // 二分：第一个"最后一段行号 >= 视口首行"的匹配（完全在上方的匹配都跳过）。
        let mut low = 0usize;
        let mut high = matches.len();
        while low < high {
            let middle = low + (high - low) / 2;
            let last_row = matches[middle]
                .segments
                .last()
                .map(|segment| segment.row as isize)
                .unwrap_or(-1);
            if last_row < min_content_row {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        // 匹配按行递增：首行已越过视口底行就停止；每段裁剪到可见行列后按屏幕行收集。
        for (match_index, match_) in matches.iter().enumerate().skip(low) {
            let first_row = match_
                .segments
                .first()
                .map(|segment| segment.row as isize)
                .unwrap_or(0);
            if first_row > max_content_row {
                break;
            }
            for segment in &match_.segments {
                let row = box_.rect.y + segment.row as isize - scroll_view.scroll_top() as isize;
                if row < min_row || row >= max_row {
                    continue;
                }
                let start_col = min_column.max(box_.rect.x + segment.start_col as isize);
                let end_col = max_column.min(box_.rect.x + segment.end_col as isize);
                if end_col <= start_col {
                    continue;
                }
                ranges_by_row
                    .entry(row as usize)
                    .or_default()
                    .push(SearchHighlightRange {
                        start_col: start_col as usize,
                        end_col: end_col as usize,
                        current: match_index == selected_index,
                    });
            }
        }

        // 逐行应用：图片行不动；同一行的多个范围按 `start_col` 降序（从右往左）重建。
        let mut result = screen;
        for (row, mut ranges) in ranges_by_row {
            let Some(line) = result.get(row).cloned() else {
                continue;
            };
            if is_image_line(&line) {
                continue;
            }
            let line_width = visible_width(&line);
            let mut line = line;
            ranges.sort_by_key(|range| std::cmp::Reverse(range.start_col));
            for range in ranges {
                let start_col = range.start_col.min(line_width);
                let end_col = range.end_col.min(line_width);
                if end_col <= start_col {
                    continue;
                }
                let before = slice_by_column(&line, 0, start_col, true);
                let highlighted = slice_by_column(&line, start_col, end_col - start_col, true);
                let after =
                    slice_by_column(&line, end_col, line_width.saturating_sub(end_col), true);
                line = format!(
                    "{before}{}{after}",
                    self.apply_search_text_highlight(&highlighted, range.current)
                );
            }
            result[row] = line;
        }
        result
    }
}

// ---------------------------------------------------------------------------
// 自由函数
// ---------------------------------------------------------------------------

/// 在共享组件上执行 `AltScreenSearchComponent` 的方法（动态类型向下转型）。
///
/// 组件已被替换成别的类型时返回 `None`，调用方按"没有搜索组件"处理；借用期间不能再
/// 借用同一组件（`borrow_mut` 会 panic）。
fn with_search_component<R>(
    component: &SharedComponent,
    f: impl FnOnce(&mut AltScreenSearchComponent) -> R,
) -> Option<R> {
    let mut borrowed = component.borrow_mut();
    let any = borrowed.as_any_mut()?;
    any.downcast_mut::<AltScreenSearchComponent>().map(f)
}
