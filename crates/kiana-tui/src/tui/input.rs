//! Terminal input queue, listeners, and focused keyboard dispatch.

use super::{
    Component, FocusTarget, InputListenerId, OverlayBlockedFocusResume, OverlayFocusRestorePolicy,
    OverlayFocusRestoreState, TuiBase, TuiInputListener, with_component_mut_at_path,
};

impl TuiBase {
    /// 取出 `Terminal::start` 回调里排队的输入（宿主循环每轮调用），**不**分发。
    pub fn drain_pending_input(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.pending_input.borrow_mut())
    }

    /// 取出并逐条分发给 [`TuiBase::handle_terminal_input`]
    /// （`Terminal::start` 的 `onInput` → `handleTerminalInput` 等价物，宿主循环每轮调用）。
    ///
    /// 分发的每条输入都会在结束后刷新 overlay handle 可能挂起的 `focused` 标志。
    pub fn pump_pending_input(&mut self) {
        loop {
            let next = {
                let mut queue = self.pending_input.borrow_mut();
                if queue.is_empty() {
                    None
                } else {
                    Some(queue.remove(0))
                }
            };
            let Some(data) = next else { break };
            self.handle_terminal_input(&data);
            self.flush_pending_focus_sync();
        }
    }

    /// `addInputListener(listener)`。
    pub fn add_input_listener(&mut self, listener: TuiInputListener) -> InputListenerId {
        self.next_listener_id += 1;
        let id = InputListenerId(self.next_listener_id);
        self.input_listeners.push((id, listener));
        id
    }

    /// `removeInputListener(listener)`。
    pub fn remove_input_listener(&mut self, id: InputListenerId) {
        self.input_listeners
            .retain(|(listener_id, _)| *listener_id != id);
    }

    /// 兼容别名：[`TuiBase::query_cell_size`]（早期骨架里把"是否支持图片"的判断留给调用方）。
    pub fn request_cell_size(&mut self) {
        self.query_cell_size();
    }

    /// `handleTerminalInput(data)`——处理顺序固定（见 `docs/wiki/reference/spec/tui-core.md` §2.9.11）。
    pub fn handle_terminal_input(&mut self, data: &str) {
        // 0. overlay handle（`hide`/`setHidden`/`unfocus`…）改焦点时只写共享状态；TS 的 handle
        //    直接改组件属性，因此这里先把挂起的 `focused` 标志刷到真实组件（见
        //    [`TuiBase::flush_pending_focus_sync`]），保证本函数看到与 TS 相同的组件状态。
        self.flush_pending_focus_sync();

        // 1-2. 终端配色回复 / 明暗方案上报。
        if self.consume_terminal_color_response(data) {
            return;
        }
        if self.consume_terminal_color_scheme_report(data) {
            return;
        }

        // 3. 输入监听器（Set 插入顺序；consume 终止，data 替换当前输入）。
        let mut current = data.to_string();
        if !self.input_listeners.is_empty() {
            for (_, listener) in &mut self.input_listeners {
                let Some(result) = listener(&current) else {
                    continue;
                };
                if result.consume == Some(true) {
                    return;
                }
                if let Some(next) = result.data {
                    current = next;
                }
            }
            if current.is_empty() {
                return;
            }
        }

        // 4. 终端 cell 尺寸回复。
        if self.consume_cell_size_response(&current) {
            return;
        }

        // 5. 全局调试键（Shift+Ctrl+D）。
        if crate::keys::matches_key(&current, "shift+ctrl+d")
            && let Some(on_debug) = self.on_debug.as_mut()
        {
            on_debug();
            return;
        }

        // 6. 聚焦的 overlay 若已不可见（尺寸变化或 visible() 回调），改投最上层可见的
        //    捕获型 overlay（topmost_visible_overlay 跳过 non_capturing），没有则回到
        //    它的 preFocus（preserve：不清除恢复状态）。
        self.repair_invisible_focused_overlay();

        // 7. 焦点不在 overlay 上时，按**第 6 步之后**的恢复状态重新判定（TS 在这里重新调用
        //    `getVisibleOverlayFocusRestore()`，因此第 6 步刚改过的状态会被看到）。
        self.restore_overlay_focus_before_input();

        self.dispatch_input_to_focus(&current);
    }

    fn dispatch_input_to_focus(&mut self, current: &str) {
        // 8. 交给聚焦组件（含 Ctrl+C；组件自己决定怎么处理）。
        //
        // TS 的 `focusedComponent` 是引用：组件被 `removeChild`/`clear` 移出挂载树后仍然
        // 接收输入。Rust 把这种子树保留在 `detached_focus` 里，继续按引用语义投递。
        if self.detached_focus_active() {
            let mut handled = false;
            {
                let detached = self
                    .detached_focus
                    .as_mut()
                    .expect("detached_focus_active 保证存在");
                with_component_mut_at_path(
                    detached.component.as_mut(),
                    &detached.path,
                    &mut |component| {
                        if !component.handles_input() {
                            return;
                        }
                        if crate::keys::is_key_release(current) && !component.wants_key_release() {
                            return;
                        }
                        component.handle_input(current);
                        handled = true;
                    },
                );
            }
            if handled {
                self.request_immediate_render();
            }
            return;
        }
        let focused = self.core.borrow().focused();
        match focused {
            Some(FocusTarget::Overlay { id }) => {
                let Some(index) = self.core.borrow().overlay_index(id) else {
                    return;
                };
                // TS 的 `if (this.focusedComponent?.handleInput)`：没有输入处理器的聚焦组件
                // 既不消费输入，也不请求立即渲染。
                if !self.core.borrow().overlay_stack[index]
                    .component
                    .handles_input()
                {
                    return;
                }
                let wants_release = self.core.borrow().overlay_stack[index]
                    .component
                    .wants_key_release();
                if crate::keys::is_key_release(current) && !wants_release {
                    return;
                }
                self.core.borrow_mut().overlay_stack[index]
                    .component
                    .handle_input(current);
                // 键盘输入对延迟敏感：走立即路径，避开 16 ms 节流。
                self.request_immediate_render();
            }
            Some(
                target @ (FocusTarget::Component { .. }
                | FocusTarget::Path { .. }
                | FocusTarget::LayoutRoot { .. }),
            ) => {
                let mut handled = false;
                self.with_component_mut_of(target, &mut |component| {
                    if !component.handles_input() {
                        return;
                    }
                    if crate::keys::is_key_release(current) && !component.wants_key_release() {
                        return;
                    }
                    component.handle_input(current);
                    handled = true;
                });
                if !handled {
                    return;
                }
                self.request_immediate_render();
            }
            None => {}
        }
    }

    /// 按 [`FocusTarget`] 取出组件并对它执行回调（`Path`/`LayoutRoot` 会经
    /// [`Component::for_each_container_child_mut`] 递归下钻，因此能穿过 Stack/ScrollView 的
    /// 共享句柄代理）。
    fn with_component_mut_of(
        &mut self,
        target: FocusTarget,
        f: &mut dyn FnMut(&mut (dyn Component + 'static)),
    ) {
        match target {
            FocusTarget::Component { index } => {
                if let Some(child) = self.children.get_mut(index) {
                    f(child.as_mut());
                }
            }
            FocusTarget::Path { path } => {
                let indices = path.indices();
                if let Some((first, rest)) = indices.split_first()
                    && let Some(root) = self.children.get_mut(*first as usize)
                {
                    with_component_mut_at_path(root.as_mut(), rest, f);
                }
            }
            FocusTarget::LayoutRoot { path } => {
                if let Some(root) = self.layout_root.as_mut() {
                    with_component_mut_at_path(root.as_mut(), path.indices(), f);
                }
            }
            FocusTarget::Overlay { .. } => {}
        }
    }

    /// 输入处理第 6 步：聚焦的 overlay 不可见时退回最上层可见的捕获型 overlay
    /// （`topmost_visible_overlay` 跳过 `non_capturing`）或它的 `preFocus`。
    fn repair_invisible_focused_overlay(&mut self) {
        let focused = self.core.borrow().focused();
        let Some(FocusTarget::Overlay { id }) = focused else {
            return;
        };
        let focused_invisible = {
            let core = self.core.borrow();
            core.overlay_index(id)
                .is_some_and(|index| !core.is_overlay_visible(&core.overlay_stack[index]))
        };
        if !focused_invisible {
            return;
        }
        let mut core = self.core.borrow_mut();
        let top_visible = core.topmost_visible_overlay();
        let pre_focus = core
            .overlay_index(id)
            .and_then(|index| core.overlay_stack[index].pre_focus);
        let next = top_visible
            .map(|overlay| FocusTarget::Overlay { id: overlay })
            .or(pre_focus);
        core.set_focus_internal(next, OverlayFocusRestorePolicy::Preserve);
        drop(core);
        self.flush_pending_focus_sync();
    }

    /// 输入处理第 7 步：焦点不在 overlay 上时按**实时**恢复状态夺回焦点。
    fn restore_overlay_focus_before_input(&mut self) {
        let focused = self.core.borrow().focused();
        let focus_is_overlay = match focused {
            Some(FocusTarget::Overlay { id }) => self.core.borrow().overlay_index(id).is_some(),
            _ => false,
        };
        if focus_is_overlay {
            return;
        }
        let target = match self.core.borrow().visible_overlay_focus_restore() {
            OverlayFocusRestoreState::Eligible { overlay } => {
                Some(FocusTarget::Overlay { id: overlay })
            }
            OverlayFocusRestoreState::Blocked {
                overlay,
                blocked_by,
                resume,
            } => {
                if blocked_by == focused {
                    None
                } else {
                    match resume {
                        OverlayBlockedFocusResume::RestoreOverlay => {
                            Some(FocusTarget::Overlay { id: overlay })
                        }
                        OverlayBlockedFocusResume::FocusTarget { target } => {
                            // TS：`clearOverlayFocusRestore(); setFocus(restoreState.resume.target)`。
                            self.core.borrow_mut().clear_overlay_focus_restore();
                            target
                        }
                    }
                }
            }
            OverlayFocusRestoreState::Inactive => None,
        };
        if let Some(target) = target {
            self.set_focus(Some(target));
        }
    }

    /// `queryCellSize()`：仅在终端支持图片时发送 `CSI 16 t`（`tui.ts:996-1004`）。
    ///
    /// TS 判 `getCapabilities().images`；默认实现（[`TuiBase::new`]）就是
    /// `terminal_image::get_capabilities()`，与 TS 相同。宿主可用
    /// [`TuiBase::images_capability`] 覆盖（`None` 等价于 `images: null`，早退不发查询）。
    pub fn query_cell_size(&mut self) {
        let supported = self
            .images_capability
            .as_ref()
            .is_some_and(|capability| capability());
        if !supported {
            return;
        }
        self.terminal.borrow_mut().write("\x1b[16t");
    }

    /// `consumeCellSizeResponse(data)`（`tui.ts:1217-1242`）：`CSI 6;h;w t` → `setCellDimensions`。
    ///
    /// 无论是否有 `setCellDimensions` 的接收方，命中格式就**消费**掉这段输入
    /// （不会落到聚焦组件），随后失效全部组件并请求渲染；尺寸为 0 时消费但忽略。
    fn consume_cell_size_response(&mut self, data: &str) -> bool {
        let Some((height_px, width_px)) = parse_cell_size_response(data) else {
            return false;
        };
        if height_px == 0 || width_px == 0 {
            return true;
        }
        // TS 无条件调用 `setCellDimensions`；默认接收方即 `terminal_image::set_cell_dimensions`
        // （宿主可覆盖 `cell_size_handler` 观察/拦截，未设置时忽略尺寸）。
        if let Some(handler) = self.cell_size_handler.as_mut() {
            handler(width_px, height_px);
        }
        self.invalidate_all();
        self.request_render(false);
        true
    }
}

/// `/^\x1b\[6;(\d+);(\d+)t$/` → `(heightPx, widthPx)`。
///
/// JS 的 `parseInt` 对任意长度的数字串都成功（超出 i64 时得到大浮点数），因此这里**饱和**
/// 而不是拒绝：`usize::MAX` 是"极大的正数"在单元格尺寸语境下的等价物。
fn parse_cell_size_response(data: &str) -> Option<(usize, usize)> {
    let body = data.strip_prefix("\x1b[6;")?.strip_suffix('t')?;
    let (height, width) = body.split_once(';')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(height) || !digits(width) {
        return None;
    }
    let parse = |text: &str| -> usize {
        let mut value: usize = 0;
        for byte in text.bytes() {
            value = value
                .saturating_mul(10)
                .saturating_add(usize::from(byte - b'0'));
        }
        value
    };
    Some((parse(height), parse(width)))
}
