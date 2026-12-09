use super::{FocusTarget, TuiCore};

/// 焦点恢复策略（TS `OverlayFocusRestorePolicy`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayFocusRestorePolicy {
    /// `setFocus()`：显式设置焦点时清掉恢复状态。
    Clear,
    /// 输入处理里因 overlay 不可见而回退时保留。
    Preserve,
}

/// `OverlayBlockedFocusResume`：被阻塞的 overlay 焦点释放后如何恢复。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum OverlayBlockedFocusResume {
    /// 重新聚焦被阻塞的 overlay。
    RestoreOverlay,
    /// 交给显式目标。
    FocusTarget {
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<FocusTarget>,
    },
}

/// 焦点恢复状态（TS `OverlayFocusRestoreState` 的四态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum OverlayFocusRestoreState {
    /// 没有待恢复的 overlay 焦点。
    #[default]
    Inactive,
    /// 当前聚焦的 overlay 可恢复。
    Eligible { overlay: usize },
    /// 焦点被非 overlay 组件抢占；`resume` 说明释放后如何恢复。
    Blocked {
        overlay: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        blocked_by: Option<FocusTarget>,
        resume: OverlayBlockedFocusResume,
    },
}

impl OverlayFocusRestoreState {
    /// 该状态涉及的 overlay id。
    pub fn overlay(&self) -> Option<usize> {
        match self {
            OverlayFocusRestoreState::Inactive => None,
            OverlayFocusRestoreState::Eligible { overlay }
            | OverlayFocusRestoreState::Blocked { overlay, .. } => Some(*overlay),
        }
    }
}

impl TuiCore {
    /// 焦点变更后需要把 `focused` 标志刷到真实组件（见 [`TuiBase::flush_pending_focus_sync`](super::TuiBase::flush_pending_focus_sync)）。
    pub fn take_focus_dirty(&mut self) -> bool {
        std::mem::take(&mut self.focus_dirty)
    }

    /// `getFocusedComponent()`。
    pub fn focused(&self) -> Option<FocusTarget> {
        self.focused
    }

    /// 焦点代次：每次 [`TuiCore::set_focus_internal`] 自增；[`TuiBase`](super::TuiBase) 用它判断"已脱离
    /// 挂载树但仍有焦点"的子树是否仍然有效。
    pub fn focus_epoch(&self) -> u64 {
        self.focus_epoch
    }

    /// overlay 焦点恢复状态（只读；`TuiBase` 维护结构变化后的下标重映射时需要）。
    pub(crate) fn overlay_focus_restore_state(&self) -> OverlayFocusRestoreState {
        self.overlay_focus_restore
    }

    /// 把记录在案的所有焦点目标按 `mapping` 同时改指到同一组件的**新下标**。
    ///
    /// TS 的 `removeChild`/`clear` 不改 `focusedComponent`（引用不变）；Rust 的
    /// [`FocusTarget`] 是下标，删除前置兄弟后必须整体重映射（否则输入会投递给另一个组件，
    /// `blockedBy === previousFocus` 之类的**引用相等**判断也会失配）。映射一次性应用，
    /// 避免 `2→1` 之后再被 `1→0` 链式改写。这不触发 `setFocusInternal` 的任何副作用。
    pub(crate) fn apply_focus_target_mapping(&mut self, mapping: &[(FocusTarget, FocusTarget)]) {
        if mapping.is_empty() {
            return;
        }
        let lookup = |target: FocusTarget| -> Option<FocusTarget> {
            mapping
                .iter()
                .find(|(old, _)| *old == target)
                .map(|(_, new)| *new)
        };
        if let Some(current) = self.focused
            && let Some(new) = lookup(current)
        {
            self.focused = Some(new);
        }
        if let OverlayFocusRestoreState::Blocked {
            blocked_by, resume, ..
        } = &mut self.overlay_focus_restore
        {
            if let Some(current) = *blocked_by
                && let Some(new) = lookup(current)
            {
                *blocked_by = Some(new);
            }
            if let OverlayBlockedFocusResume::FocusTarget { target } = resume
                && let Some(current) = *target
                && let Some(new) = lookup(current)
            {
                *target = Some(new);
            }
        }
        for entry in &mut self.overlay_stack {
            if let Some(current) = entry.pre_focus
                && let Some(new) = lookup(current)
            {
                entry.pre_focus = Some(new);
            }
        }
        // 注意：重映射不是"重新设置焦点"（TS 的引用不变），因此不改 `focus_epoch`，
        // 已脱离挂载树的焦点（[`DetachedFocus`]）保持有效。
    }

    /// 当前焦点恢复状态（测试/调试用）。
    pub fn focus_restore_state(&self) -> OverlayFocusRestoreState {
        self.overlay_focus_restore
    }

    pub(super) fn clear_overlay_focus_restore(&mut self) {
        self.overlay_focus_restore = OverlayFocusRestoreState::Inactive;
    }

    pub(super) fn clear_overlay_focus_restore_for(&mut self, overlay: usize) {
        if self.overlay_focus_restore.overlay() == Some(overlay) {
            self.clear_overlay_focus_restore();
        }
    }

    /// 结算一个 `Blocked` 恢复状态并返回应恢复的焦点目标。
    ///
    /// `RestoreOverlay` → 回到被阻塞的 overlay；`FocusTarget` → 清除恢复状态并返回显式目标
    /// （target 本身可能是 `None`，表示清除焦点）。传入非 `Blocked` 状态时返回 `None`。
    fn resolve_blocked_overlay_focus_resume(
        &mut self,
        state: OverlayFocusRestoreState,
    ) -> Option<FocusTarget> {
        let OverlayFocusRestoreState::Blocked {
            overlay, resume, ..
        } = state
        else {
            return None;
        };
        match resume {
            OverlayBlockedFocusResume::RestoreOverlay => Some(FocusTarget::Overlay { id: overlay }),
            OverlayBlockedFocusResume::FocusTarget { target } => {
                self.clear_overlay_focus_restore();
                target
            }
        }
    }

    /// 把恢复状态按**当前可见性**过滤：目标 overlay 已被移除或不可见时视为 `Inactive`。
    ///
    /// TS 在输入处理与 `setFocusInternal` 里都会重新取可见的恢复状态，因此隐藏 overlay 或
    /// 终端尺寸变化导致 `visible()` 变假后，过期状态不会再把焦点拉回不可见的 overlay。
    pub(super) fn visible_overlay_focus_restore(&self) -> OverlayFocusRestoreState {
        match self.overlay_focus_restore {
            OverlayFocusRestoreState::Inactive => OverlayFocusRestoreState::Inactive,
            state => match state.overlay().and_then(|id| self.overlay_index(id)) {
                Some(index) if self.is_overlay_visible(&self.overlay_stack[index]) => state,
                _ => OverlayFocusRestoreState::Inactive,
            },
        }
    }

    /// `isOverlayFocusAncestor(entry, component)`：沿 `preFocus` 链上溯（带环检测）。
    ///
    /// 返回 true 表示 `target` 位于该 overlay 的 `preFocus` 链上，即"把焦点移到这里不算被
    /// 别的组件抢走"。链上的位置目标（`Component`/`Path`/`LayoutRoot`）还要核对
    /// [`MountState`]：同一槽位可能已经换成另一个组件，此时按 TS 的引用比较应返回 false。
    /// overlay 链遇到环时返回 false，避免 `preFocus` 互相引用导致死循环。
    fn is_overlay_focus_ancestor(&self, entry: usize, target: Option<FocusTarget>) -> bool {
        let mut visited: Vec<usize> = Vec::new();
        let mut current = self
            .overlay_index(entry)
            .and_then(|index| self.overlay_stack[index].pre_focus);
        while let Some(candidate) = current {
            match candidate {
                FocusTarget::Overlay { id } => {
                    if visited.contains(&id) {
                        return false;
                    }
                    visited.push(id);
                    if Some(candidate) == target {
                        return true;
                    }
                    current = self
                        .overlay_index(id)
                        .and_then(|index| self.overlay_stack[index].pre_focus);
                }
                FocusTarget::Component { .. }
                | FocusTarget::Path { .. }
                | FocusTarget::LayoutRoot { .. } => {
                    if Some(candidate) != target {
                        return false;
                    }
                    // 位置目标可能被**另一个组件**复用（例如编辑器槽里把编辑器换成扩展
                    // 对话框/选择器：下标相同、组件不同）。TS 比较组件引用；这里用"聚焦该
                    // 目标时记录的组件地址是否仍在挂载树里"复现同一判定。
                    let mount = self.mount.borrow();
                    return match mount.address_of(candidate) {
                        Some(address) => mount.is_address_mounted(address),
                        None => true,
                    };
                }
            }
        }
        false
    }

    /// `isComponentMounted(component)`：`getMountedRoots().some(root => containsComponent(root, c))`。
    ///
    /// 组件目标按**记录地址**（[`MountState`]）判定身份，复现 TS 的引用相等语义：子项被移除后
    /// 同一个下标可能指向另一个组件，那不算"仍然挂载"。overlay 目标看它是否还在栈里。
    fn is_component_mounted(&self, target: Option<FocusTarget>) -> bool {
        match target {
            None => false,
            Some(
                target @ (FocusTarget::Component { .. }
                | FocusTarget::Path { .. }
                | FocusTarget::LayoutRoot { .. }),
            ) => {
                let mount = self.mount.borrow();
                match mount.address_of(target) {
                    Some(address) => mount.is_address_mounted(address),
                    // 从未经 `TuiBase::set_focus` 记录过（例如直接构造的目标）：退回存在性判定。
                    None => true,
                }
            }
            Some(FocusTarget::Overlay { id }) => self.overlay_index(id).is_some(),
        }
    }

    /// `retargetOverlayPreFocus(removed)`。
    pub(super) fn retarget_overlay_pre_focus(&mut self, removed: usize) {
        let removed_pre_focus = self
            .overlay_index(removed)
            .and_then(|index| self.overlay_stack[index].pre_focus);
        for overlay in &mut self.overlay_stack {
            if overlay.id != removed
                && overlay.pre_focus == Some(FocusTarget::Overlay { id: removed })
            {
                overlay.pre_focus = removed_pre_focus;
            }
        }
    }

    /// `setFocusInternal({component, overlayFocusRestore})`——逐分支对应 TS。
    ///
    /// 焦点恢复状态（`overlay_focus_restore`）只有三种：
    /// - `Inactive`：没有待恢复的 overlay 焦点；
    /// - `Eligible { overlay }`：焦点停在一个可见 overlay 上，离开它可以被恢复；
    /// - `Blocked { overlay, blocked_by, resume }`：焦点被其他组件抢走，`resume` 说明释放
    ///   （例如 `unfocus`）后回到该 overlay 还是交给显式目标。
    ///
    /// 决策顺序：
    /// 1. 先按**当前可见性**过滤恢复状态（目标 overlay 不在栈里或不可见 → 视为 `Inactive`）；
    /// 2. 新目标是普通组件时，如果旧状态是 `Blocked` 且 `blocked_by` 正是当前焦点：
    ///    `resume` 为显式目标或 `blocked_by` 已不在挂载树 → 结算（可能把焦点改回 overlay）；
    ///    否则只把 `blocked_by` 更新为新目标；
    /// 3. 否则，若焦点刚从可见 overlay 离开、且新目标不在该 overlay 的 `preFocus` 链上，
    ///    记为 `Blocked { resume: RestoreOverlay }`；
    /// 4. 新目标为 `None` 时：`Blocked` 且 `blocked_by` 是当前焦点 → 结算；否则只有
    ///    `Clear` 策略会清除恢复状态（`Preserve` 留给输入处理里的临时回退）；
    /// 5. 写入 `focused`；若焦点落在**可见** overlay 上，状态改为 `Eligible`；
    /// 6. 置 `focus_dirty`（真实组件标志由 [`TuiBase::flush_pending_focus_sync`](super::TuiBase::flush_pending_focus_sync) 刷新）并
    ///    自增 [`TuiCore::focus_epoch`]。
    ///
    /// 注意：判断"新目标是 overlay"只看 id 是否还在栈里，**不检查可见性**；聚焦一个存在但
    /// 不可见的 overlay 会跳过上面的 Blocked 逻辑，且不会进入 `Eligible`。
    pub fn set_focus_internal(
        &mut self,
        target: Option<FocusTarget>,
        policy: OverlayFocusRestorePolicy,
    ) {
        let previous_focus = self.focused;
        let mut next_focus = target;
        let previous_focused_overlay = match previous_focus {
            Some(FocusTarget::Overlay { id }) => self
                .overlay_index(id)
                .filter(|&index| self.is_overlay_visible(&self.overlay_stack[index]))
                .map(|_| id),
            _ => None,
        };
        let next_focus_is_overlay = match next_focus {
            Some(FocusTarget::Overlay { id }) => self.overlay_index(id).is_some(),
            _ => false,
        };
        let restore_state = self.visible_overlay_focus_restore();

        if next_focus.is_some() && !next_focus_is_overlay {
            let blocked_state = match restore_state {
                OverlayFocusRestoreState::Blocked { blocked_by, .. }
                    if blocked_by == previous_focus =>
                {
                    Some(restore_state)
                }
                _ => None,
            };
            if let Some(blocked) = blocked_state {
                let OverlayFocusRestoreState::Blocked {
                    overlay,
                    blocked_by,
                    resume,
                } = blocked
                else {
                    unreachable!("blocked_state 只可能是 Blocked");
                };
                let resume_is_target =
                    matches!(resume, OverlayBlockedFocusResume::FocusTarget { .. });
                if resume_is_target || !self.is_component_mounted(blocked_by) {
                    next_focus = self.resolve_blocked_overlay_focus_resume(blocked);
                } else {
                    self.overlay_focus_restore = OverlayFocusRestoreState::Blocked {
                        overlay,
                        blocked_by: next_focus,
                        resume,
                    };
                }
            } else if let Some(previous_overlay) = previous_focused_overlay
                && !matches!(restore_state, OverlayFocusRestoreState::Inactive)
                && restore_state.overlay() == Some(previous_overlay)
                && !self.is_overlay_focus_ancestor(previous_overlay, next_focus)
            {
                self.overlay_focus_restore = OverlayFocusRestoreState::Blocked {
                    overlay: previous_overlay,
                    blocked_by: next_focus,
                    resume: OverlayBlockedFocusResume::RestoreOverlay,
                };
            }
        } else if next_focus.is_none() {
            let blocked_by_previous = matches!(
                restore_state,
                OverlayFocusRestoreState::Blocked { blocked_by, .. } if blocked_by == previous_focus
            );
            if blocked_by_previous {
                next_focus = self.resolve_blocked_overlay_focus_resume(restore_state);
            } else if policy == OverlayFocusRestorePolicy::Clear {
                self.clear_overlay_focus_restore();
            }
        }

        self.focused = next_focus;

        let focused_overlay = match next_focus {
            Some(FocusTarget::Overlay { id }) => self
                .overlay_index(id)
                .filter(|&index| self.is_overlay_visible(&self.overlay_stack[index]))
                .map(|_| id),
            _ => None,
        };
        if let Some(overlay) = focused_overlay {
            self.overlay_focus_restore = OverlayFocusRestoreState::Eligible { overlay };
        }
        // TS 在 `setFocusInternal` 里直接改新旧组件的 `focused` 属性；Rust 的 `TuiBase` 持有
        // 真实组件，无法从这里访问，因此置脏由 [`TuiBase::flush_pending_focus_sync`] 统一刷新。
        self.focus_dirty = true;
        self.focus_epoch = self.focus_epoch.wrapping_add(1);
    }

    /// 把 `focused` 标志写到 overlay 组件（TS 在 `setFocusInternal` 里直接改 `focused` 属性）。
    pub(super) fn apply_focus_flags_to_overlays(&mut self) {
        for entry in &mut self.overlay_stack {
            let should_focus = self.focused == Some(FocusTarget::Overlay { id: entry.id });
            if let Some(focusable) = entry.component.as_focusable() {
                focusable.set_focused(should_focus);
            }
        }
    }

    /// `setFocus(component)`：按 `Clear` 策略设置焦点，并立即把 `focused` 标志写到 overlay
    /// 组件；挂载树里的真实组件由 [`TuiBase::flush_pending_focus_sync`](super::TuiBase::flush_pending_focus_sync) 刷新。
    pub fn set_focus(&mut self, target: Option<FocusTarget>) {
        self.set_focus_internal(target, OverlayFocusRestorePolicy::Clear);
        self.apply_focus_flags_to_overlays();
    }

    /// `isOverlayFocused()`。
    pub fn is_overlay_focused(&self) -> bool {
        self.overlay_stack.iter().any(|entry| {
            self.focused == Some(FocusTarget::Overlay { id: entry.id })
                && self.is_overlay_visible(entry)
        })
    }

    /// `resolveMouseFocusTarget(component)`。
    ///
    /// TS 用 `containsComponent` 判断命中组件是否在某个 overlay 内；Rust 侧组件不可内省，
    /// 因此这里只在目标本身就是 overlay 组件时保持它（`TuiAltScreen` 负责先做盒→组件映射）。
    pub fn resolve_mouse_focus_target(&self, target: FocusTarget) -> FocusTarget {
        if let Some(entry) = self.overlay_stack.iter().rev().find(|entry| {
            self.is_overlay_visible(entry)
                && Some(FocusTarget::Overlay { id: entry.id }) == Some(target)
        }) {
            return FocusTarget::Overlay { id: entry.id };
        }
        target
    }
}
