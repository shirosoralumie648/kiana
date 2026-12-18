//! Search input layout, navigation hit testing and event dispatch.

use super::*;

impl AltScreenSearchComponent {
    fn query_and_result(&mut self, inner_width: usize) -> String {
        // 结果计数：空 query 不显示；有 query 但无命中显示 `No matches`；否则 `序号/总数`。
        let query = self.input.get_value();
        let result = if query.is_empty() {
            String::new()
        } else if self.result_count == 0 {
            "No matches".to_string()
        } else {
            format!("{}/{}", self.result_index + 1, self.result_count)
        };
        // 结果文本最多占 inner_width - 3：两侧各 1 个空格之外，至少给输入框留 1 列。
        let result_space = inner_width.saturating_sub(3);
        let visible_result = truncate_to_width(&result, result_space, "", false);
        let result_text = if visible_result.is_empty() {
            String::new()
        } else {
            format!("\x1b[2m {visible_result} \x1b[22m")
        };
        // 输入框渲染到剩余宽度；不足部分补空格，把结果计数顶到右侧。
        let input_width = inner_width.saturating_sub(visible_width(&result_text));
        self.input_width = input_width;
        let input_line = truncate_to_width(
            self.input
                .render(input_width.max(1))
                .first()
                .cloned()
                .unwrap_or_default()
                .as_str(),
            input_width,
            "",
            false,
        );
        let input_padding = " ".repeat(input_width.saturating_sub(visible_width(&input_line)));
        format!("{input_line}{input_padding}{result_text}")
    }
}

impl Component for AltScreenSearchComponent {
    /// 把输入交给内部的 [`Input`]；只有文本真的变化时才回调宿主。
    ///
    /// 方向键、Home/End 等按键只移动光标（不改文本），因此不会触发搜索。
    fn handle_input(&mut self, data: &str) {
        let previous = self.input.get_value().to_string();
        self.input.handle_input(data);
        let query = self.input.get_value().to_string();
        if query != previous {
            (self.on_query_change)(&query);
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if event.y != 1 || event.x <= 0 || event.x as usize > self.input_width {
            return None;
        }
        let input_event = TuiMouseEvent {
            x: event.x - 1,
            y: 0,
            width: self.input_width,
            height: 1,
            ..event.clone()
        };
        self.input.handle_mouse(&input_event)
    }

    /// 转发给内部输入框；其 `invalidate` 目前是空操作（`Input` 没有可失效的渲染缓存）。
    fn invalidate(&mut self) {
        self.input.invalidate();
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }

    /// 渲染 3 行方框；宽度不足时导航按钮先退化为纯箭头，再整组隐藏。
    ///
    /// 布局同时更新导航按钮的命中框（相对组件左上角的 0 基行列），供
    /// [`AltScreenSearchComponent::get_navigation_direction_at`] 使用。
    fn render(&mut self, width: usize) -> Vec<String> {
        // 宽度至少按 1 处理；左右边框各占 1 列。
        let safe_width = width.max(1);
        let inner_width = safe_width.saturating_sub(2);

        // 按钮只显示每个动作的**第一个**绑定键，再按平台把 `alt` 显示成 `Option`。
        let keybindings = get_keybindings();
        let previous_keys = keybindings.get_keys("tui.altScreen.searchPrevious");
        let next_keys = keybindings.get_keys("tui.altScreen.searchNext");

        let content = self.query_and_result(inner_width);

        let ascii = is_ascii_only();
        let (up_arrow, down_arrow, full_separator) = if ascii {
            ("^", "v", " | ")
        } else {
            ("↑", "↓", " · ")
        };
        let (top_left, top_right, bottom_left, bottom_right, vertical, horizontal) = if ascii {
            ("+", "+", "+", "+", "|", "-")
        } else {
            ("┌", "┐", "└", "┘", "│", "─")
        };

        let mut previous_button = navigation_button(up_arrow, &previous_keys);
        let mut next_button = navigation_button(down_arrow, &next_keys);
        let mut separator = full_separator.to_string();
        let outer_gap_width = 1usize;
        // 底边可用宽度：inner_width 预留两端各 1 格间距，以及右侧 1 格 rule。
        let available_controls_width = inner_width.saturating_sub(outer_gap_width * 2 + 1);
        let mut controls_width = visible_width(&previous_button)
            + visible_width(&separator)
            + visible_width(&next_button);
        // 窄屏先退化成纯箭头（去掉快捷键文字）；仍然放不下就整组隐藏。
        if controls_width > available_controls_width {
            previous_button = up_arrow.to_string();
            next_button = down_arrow.to_string();
            separator = " ".to_string();
            controls_width = visible_width(&previous_button)
                + visible_width(&separator)
                + visible_width(&next_button);
        }
        let show_buttons = controls_width <= available_controls_width;
        // 命中框用未着色文本测量；样式回调只应追加 ANSI（见 NavigationButtonStyle 的宽度约束）。
        let rendered_buttons = if show_buttons {
            format!(
                "{}{}{}",
                (self.navigation_button_style)(
                    &previous_button,
                    self.hovered_navigation_direction == Some(-1)
                ),
                separator,
                (self.navigation_button_style)(
                    &next_button,
                    self.hovered_navigation_direction == Some(1)
                )
            )
        } else {
            String::new()
        };
        let outer_gaps_width = if show_buttons { outer_gap_width * 2 } else { 0 };
        // 右侧 rule 只在按钮绘制出来、且剩余宽度还分得出 1 列时保留。
        let right_rule_width =
            if !rendered_buttons.is_empty() && inner_width > controls_width + outer_gaps_width {
                1
            } else {
                0
            };
        let left_rule_width = inner_width
            .saturating_sub(if show_buttons { controls_width } else { 0 })
            .saturating_sub(outer_gaps_width)
            .saturating_sub(right_rule_width);
        // 命中框：列 0 是左边框 `└`/`+`，之后是 left rule，再隔一个 gap 才是第一个按钮。
        // 每次渲染都重算；按钮隐藏时写 -1 哨兵，get_navigation_direction_at 因此不会命中。
        let previous_start = 1 + left_rule_width + outer_gap_width;
        self.previous_button_start = if show_buttons {
            previous_start as isize
        } else {
            -1
        };
        self.previous_button_end = if show_buttons {
            (previous_start + visible_width(&previous_button)) as isize
        } else {
            -1
        };
        self.next_button_start = if show_buttons {
            self.previous_button_end + visible_width(&separator) as isize
        } else {
            -1
        };
        self.next_button_end = if show_buttons {
            self.next_button_start + visible_width(&next_button) as isize
        } else {
            -1
        };

        // 1 列宽的极端情况只画三个边框字符：正常路径的 `┌…┐` 至少 2 列，会超出给定宽度。
        if safe_width == 1 {
            return vec![
                top_left.to_string(),
                vertical.to_string(),
                bottom_left.to_string(),
            ];
        }
        let space_if_buttons = if rendered_buttons.is_empty() { "" } else { " " };
        // 底边布局：左下角 + 左 rule + 间距 + 按钮组 + 间距 + 右 rule + 右下角。
        vec![
            format!("{top_left}{}{top_right}", horizontal.repeat(inner_width)),
            format!("{vertical}{content}{vertical}"),
            format!(
                "{bottom_left}{}{space_if_buttons}{rendered_buttons}{space_if_buttons}{}{bottom_right}",
                horizontal.repeat(left_rule_width),
                horizontal.repeat(right_rule_width)
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::set_ascii_only_override;

    #[test]
    fn ascii_only_mode_renders_pure_ascii_search_box_and_preserves_hitboxes() {
        set_ascii_only_override(Some(true));
        let mut search = AltScreenSearchComponent::new(Box::new(|_| {}), None);
        search.set_result(0, 3);

        for width in [40usize, 10, 1] {
            let lines = search.render(width);
            assert_eq!(lines.len(), 3);
            for line in &lines {
                let plain = strip_terminal_sequences(line);
                assert!(
                    plain.is_ascii(),
                    "non-ASCII glyph in search box at width {width}: {plain:?}"
                );
                assert_eq!(visible_width(&plain), width);
            }
        }

        // Verify wide layout uses ASCII box borders and navigation arrows with valid hitboxes.
        let wide = search.render(40);
        let top = strip_terminal_sequences(&wide[0]);
        let bottom = strip_terminal_sequences(&wide[2]);
        assert!(top.starts_with('+') && top.ends_with('+'));
        assert!(bottom.contains('^') && bottom.contains('v') && bottom.contains(" | "));
        assert_eq!(
            search.get_navigation_direction_at(2, search.previous_button_start as usize),
            Some(-1)
        );
        assert_eq!(
            search.get_navigation_direction_at(2, search.next_button_start as usize),
            Some(1)
        );

        // Verify narrow layout degrades to `^` / `v` without Unicode arrows.
        let narrow = search.render(10);
        let narrow_bottom = strip_terminal_sequences(&narrow[2]);
        assert!(narrow_bottom.contains("^ v"));

        set_ascii_only_override(None);
    }
}
