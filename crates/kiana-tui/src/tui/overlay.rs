use std::cell::RefCell;
use std::rc::Rc;

use super::{
    Component, FocusTarget, OverlayBlockedFocusResume, OverlayFocusRestoreState, TuiBase, TuiCore,
};

/// overlay 锚点（TS `OverlayAnchor`）。
///
/// 只在没有显式 `row`/`col` 时参与定位：锚点在"终端尺寸减去 `margin`"得到的可用区域内
/// 摆放 overlay，之后叠加 `offset_x`/`offset_y`，最终位置仍会被夹回边距内。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum OverlayAnchor {
    /// 水平与垂直都居中（默认）。
    #[default]
    Center,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    TopCenter,
    BottomCenter,
    LeftCenter,
    RightCenter,
}

/// overlay 四边留白。
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OverlayMargin {
    /// 上边距（单元格）；`None` 视为 0，负值在布局时夹到 0。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top: Option<f64>,
    /// 右边距（单元格）；`None` 视为 0，负值在布局时夹到 0。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<f64>,
    /// 下边距（单元格）；`None` 视为 0，负值在布局时夹到 0。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bottom: Option<f64>,
    /// 左边距（单元格）；`None` 视为 0，负值在布局时夹到 0。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<f64>,
}

/// 每边的留白值；TS 的 `margin` 允许直接用数字（四边相同）。
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum OverlayMarginValue {
    /// 四边使用同一个数值（TS `margin: 2`）。
    All(f64),
    /// 逐边指定（TS `margin: { top, right, bottom, left }`）。
    Sides(OverlayMargin),
}

/// 绝对值或百分比（TS 模板字符串 `"50%"`）。
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum SizeValue {
    /// 绝对值（单元格或行）。
    Absolute(f64),
    /// 参考尺寸的百分比：`50.0` 表示 50%，[`SizeValue::resolve`] 时向下取整。
    Percent(f64),
}

impl SizeValue {
    /// `parseSizeValue`：按参考尺寸求绝对值，百分比向下取整（`Math.floor`）。
    pub fn resolve(self, reference: f64) -> f64 {
        match self {
            SizeValue::Absolute(v) => v,
            SizeValue::Percent(p) => (reference * p / 100.0).floor(),
        }
    }
}

/// overlay 的定位与尺寸选项（TS `OverlayOptions`）。
///
/// `visible` 是回调，因此本结构**不实现** `Clone`/`PartialEq`；需要复制时由实现显式逐字段复制。
#[derive(Default)]
pub struct OverlayOptions {
    /// overlay 宽度；百分比按终端宽度解析。`None` 时取 `min(80, 可用宽度)`。
    pub width: Option<SizeValue>,
    /// 宽度下限；在 `width` 解析之后、最终夹取到 `[1, 可用宽度]` 之前应用。
    pub min_width: Option<f64>,
    /// 最大高度；百分比按终端高度解析并夹到 `[1, 可用高度]`，渲染出的行数再按
    /// `Array.prototype.slice` 的语义截断（向零取整）。
    pub max_height: Option<SizeValue>,
    /// 未指定 `row`/`col` 时的锚点（默认 [`OverlayAnchor::Center`]）。
    pub anchor: Option<OverlayAnchor>,
    /// 在 `row`/`col` 定位之后叠加的列偏移（可为负），最终仍被夹回左右边距内。
    pub offset_x: Option<f64>,
    /// 在 `row`/`col` 定位之后叠加的行偏移（可为负），最终仍被夹回上下边距内。
    pub offset_y: Option<f64>,
    /// 纵向定位；百分比相对可用高度（0% 靠上，100% 靠下），按 TS 的
    /// `maxRow * (percent / 100)` 顺序计算后向下取整。
    pub row: Option<SizeValue>,
    /// 横向定位；百分比相对可用宽度（0% 靠左，100% 靠右），计算方式同 [`OverlayOptions::row`]。
    pub col: Option<SizeValue>,
    /// 四边留白；负值在布局时夹到 0。
    pub margin: Option<OverlayMarginValue>,
    /// 仅在返回 true 时渲染；每次渲染都会以当前终端尺寸调用。
    pub visible: Option<Box<dyn Fn(usize, usize) -> bool + Send + Sync>>,
    /// 不抢占键盘焦点。
    pub non_capturing: Option<bool>,
}

/// `unfocus` 的选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OverlayUnfocusOptions {
    /// 显式指定释放后聚焦的对象；`Some` 时以 `target` 为准，`target: None` 请求清除
    /// 焦点（测试 `explicit_null_unfocus_target_clears_focus_without_restoring_overlays`）。
    /// 正常释放路径下，只有 `options` 整体为 `None` 才走"最上层可见的捕获型 overlay →
    /// 打开前焦点"的回退链。
    pub target: Option<FocusTarget>,
}

/// 最近一次渲染出的、相对终端的 overlay 矩形。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OverlayBounds {
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub height: usize,
}

/// `showOverlay` 返回的句柄（TS `OverlayHandle`）。
///
/// 由具体 TUI 实现提供结构体；本 trait 只固定调用面。
pub trait OverlayHandle {
    /// 永久移除（不能再次显示）。
    fn hide(&mut self);
    /// 临时隐藏/显示。
    ///
    /// 隐藏聚焦中的 overlay 会把焦点交给最上层可见的捕获型 overlay
    /// （[`TuiCore::topmost_visible_overlay`] 跳过 `non_capturing`；没有则回退 `preFocus`）；
    /// 显示一个可见的捕获型 overlay 会把它重新聚焦并置于视觉最前。
    fn set_hidden(&mut self, hidden: bool);
    /// 是否被 [`OverlayHandle::set_hidden`] 临时隐藏（与 `visible` 回调无关）。
    fn is_hidden(&self) -> bool;
    /// 聚焦并置于视觉最前；overlay 不存在或不可见时为 no-op。
    fn focus(&mut self);
    /// 释放焦点。
    ///
    /// 仅当本 overlay 正持有焦点、或它还有挂起的恢复状态时才生效；两者都不成立时是
    /// no-op（测试 `unfocus_when_overlay_does_not_have_focus_is_a_no_op`）。
    ///
    /// 正常释放（本 overlay 正持有焦点，或调用方给了 `options`）时：`options` 为 `None`
    /// 表示交给最上层可见的捕获型 overlay（[`TuiCore::topmost_visible_overlay`] 跳过
    /// `non_capturing`，并排除自己），没有则回到打开前的焦点；`options` 为 `Some` 时以
    /// 显式 `target` 为准（`target: None` 表示清除焦点）。若焦点已被其他组件抢走（恢复
    /// 状态为 `Blocked`），本调用只改写或清除恢复策略，不立即改变焦点，等后续结算时生效。
    fn unfocus(&mut self, options: Option<OverlayUnfocusOptions>);
    /// 键盘焦点是否正指向这个 overlay（不检查它当前是否可见）。
    fn is_focused(&self) -> bool;
    /// 最近一次渲染的边界；overlay 不可见或尚未渲染过时为 `None`。
    fn bounds(&self) -> Option<OverlayBounds>;
}

/// overlay 栈项（TS `OverlayStackEntry`；`component` 由 [`TuiCore`] 持有）。
pub struct OverlayEntry {
    /// 稳定 id（TS 用对象引用作身份）。
    pub id: usize,
    /// overlay 组件（TS `component`）。
    pub component: Box<dyn Component>,
    /// 展示时的选项（`None` == TS 的 `options === undefined`）。
    pub options: Option<OverlayOptions>,
    /// 打开前的焦点（TS `preFocus`）。
    pub pre_focus: Option<FocusTarget>,
    /// 临时隐藏标志。
    pub hidden: bool,
    /// 视觉顺序（越大越靠前）。
    pub focus_order: u64,
    /// 最近一次渲染的边界。
    pub bounds: Option<OverlayBounds>,
}

/// 已渲染 overlay 的布局（TS `RenderedOverlayLayout`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderedOverlayLayout {
    /// overlay id。
    pub id: usize,
    /// 相对终端左上角的单元格行（已向零取整）。
    pub row: usize,
    /// 相对终端左上角的单元格列（已向零取整）。
    pub col: usize,
    /// 单元格宽度。
    pub width: usize,
    /// 单元格高度（截断后的实际渲染行数）。
    pub height: usize,
}

/// `showOverlay` 返回的句柄（TS 里捕获 `this` 的闭包对象）。
pub struct TuiOverlayHandle {
    core: Rc<RefCell<TuiCore>>,
    id: usize,
}

impl std::fmt::Debug for TuiOverlayHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TuiOverlayHandle")
            .field("id", &self.id)
            .finish()
    }
}

impl TuiOverlayHandle {
    fn exists(core: &TuiCore, id: usize) -> bool {
        core.overlay_index(id).is_some()
    }

    fn visible(core: &TuiCore, id: usize) -> bool {
        core.overlay_index(id)
            .is_some_and(|index| core.is_overlay_visible(&core.overlay_stack[index]))
    }
}

impl OverlayHandle for TuiOverlayHandle {
    fn hide(&mut self) {
        let mut core = self.core.borrow_mut();
        let id = self.id;
        if core.overlay_index(id).is_none() {
            return;
        }
        // 顺序与 TuiBase::hide_overlay 一致：先清本 overlay 的恢复状态与其它 overlay 对它的
        // `preFocus` 引用，再移除；若它正是焦点，交给最上层可见的捕获型 overlay
        // （topmost_visible_overlay 跳过 non_capturing），否则回退 preFocus。
        core.clear_overlay_focus_restore_for(id);
        core.retarget_overlay_pre_focus(id);
        let Some(entry) = core.remove_overlay(id) else {
            return;
        };
        if core.focused == Some(FocusTarget::Overlay { id }) {
            let next = core
                .topmost_visible_overlay()
                .map(|overlay| FocusTarget::Overlay { id: overlay })
                .or(entry.pre_focus);
            core.set_focus(next);
        }
        if core.overlay_stack.is_empty() {
            core.hide_terminal_cursor();
        }
        core.request_render();
    }

    fn set_hidden(&mut self, hidden: bool) {
        let mut core = self.core.borrow_mut();
        let id = self.id;
        let Some(index) = core.overlay_index(id) else {
            return;
        };
        if core.overlay_stack[index].hidden == hidden {
            return;
        }
        core.overlay_stack[index].hidden = hidden;
        let non_capturing = core.overlay_stack[index]
            .options
            .as_ref()
            .and_then(|options| options.non_capturing)
            == Some(true);
        if hidden {
            // 隐藏时先丢弃它的恢复状态；若它正持有焦点，改投最上层可见的捕获型 overlay
            // （topmost_visible_overlay 跳过 non_capturing）或 preFocus。
            core.clear_overlay_focus_restore_for(id);
            if core.focused == Some(FocusTarget::Overlay { id }) {
                let pre_focus = core.overlay_stack[index].pre_focus;
                let next = core
                    .topmost_visible_overlay()
                    .map(|overlay| FocusTarget::Overlay { id: overlay })
                    .or(pre_focus);
                core.set_focus(next);
            }
        } else if !non_capturing && TuiOverlayHandle::visible(&core, id) {
            // 重新显示：只有可见的捕获型 overlay 才抢焦点并置前；non-capturing 保持现状。
            core.bump_focus_order(id);
            core.set_focus(Some(FocusTarget::Overlay { id }));
        }
        core.request_render();
    }

    fn is_hidden(&self) -> bool {
        let core = self.core.borrow();
        core.overlay_index(self.id)
            .is_some_and(|index| core.overlay_stack[index].hidden)
    }

    fn focus(&mut self) {
        let mut core = self.core.borrow_mut();
        let id = self.id;
        if !TuiOverlayHandle::exists(&core, id) || !TuiOverlayHandle::visible(&core, id) {
            return;
        }
        core.bump_focus_order(id);
        core.set_focus(Some(FocusTarget::Overlay { id }));
        core.request_render();
    }

    fn unfocus(&mut self, options: Option<OverlayUnfocusOptions>) {
        let mut core = self.core.borrow_mut();
        let id = self.id;
        let is_focused = core.focused == Some(FocusTarget::Overlay { id });
        let restore_state = core.overlay_focus_restore;
        let has_pending_restore = restore_state.overlay() == Some(id);
        if !is_focused && !has_pending_restore {
            return;
        }
        // 焦点已被别的组件抢走（Blocked）：此时只改写恢复策略，不立即改焦点；给出的
        // target 可能为 None（表示将来清除焦点）。没有显式选项则直接清掉恢复状态。
        if let OverlayFocusRestoreState::Blocked {
            overlay,
            blocked_by,
            ..
        } = restore_state
            && overlay == id
            && core.focused == blocked_by
        {
            if let Some(unfocus_options) = options {
                core.overlay_focus_restore = OverlayFocusRestoreState::Blocked {
                    overlay: id,
                    blocked_by,
                    resume: OverlayBlockedFocusResume::FocusTarget {
                        target: unfocus_options.target,
                    },
                };
            } else {
                core.clear_overlay_focus_restore();
            }
            core.request_render();
            return;
        }
        core.clear_overlay_focus_restore_for(id);
        // 正常释放：显式 target 优先；否则交回最上层可见的捕获型 overlay
        // （topmost_visible_overlay 跳过 non_capturing，并排除自己），没有则回到
        // 打开前的焦点。`is_focused || options.is_some()` 保证"仅 pending restore"时不误改焦点。
        if is_focused || options.is_some() {
            let pre_focus = core
                .overlay_index(id)
                .and_then(|index| core.overlay_stack[index].pre_focus);
            let fallback = match core.topmost_visible_overlay() {
                Some(overlay) if overlay != id => Some(FocusTarget::Overlay { id: overlay }),
                _ => pre_focus,
            };
            let next = match options {
                Some(unfocus_options) => unfocus_options.target,
                None => fallback,
            };
            core.set_focus(next);
        }
        core.request_render();
    }

    fn is_focused(&self) -> bool {
        self.core.borrow().focused == Some(FocusTarget::Overlay { id: self.id })
    }

    fn bounds(&self) -> Option<OverlayBounds> {
        self.core.borrow().overlay_bounds(self.id)
    }
}

impl TuiBase {
    /// `showOverlay(component, options?)`。Rust 的 `options` 必填；没有选项时传
    /// `OverlayOptions::default()`（与 TS 的 `undefined` 语义相同）。
    pub fn show_overlay(
        &mut self,
        component: Box<dyn Component>,
        options: OverlayOptions,
    ) -> Box<dyn OverlayHandle> {
        self.refresh_mount_state();
        let non_capturing = options.non_capturing == Some(true);
        let (id, visible) = {
            let mut core = self.core.borrow_mut();
            let id = core.push_overlay(component, Some(options));
            let index = core.overlay_index(id).expect("刚插入的 overlay 在栈中");
            (id, core.is_overlay_visible(&core.overlay_stack[index]))
        };
        if !non_capturing && visible {
            self.core
                .borrow_mut()
                .set_focus(Some(FocusTarget::Overlay { id }));
        }
        // `set_focus_internal` 置了脏位；handle 路径同样依赖这个统一刷新点。
        self.flush_pending_focus_sync();
        self.core.borrow().hide_terminal_cursor();
        self.request_render(false);
        Box::new(TuiOverlayHandle {
            core: Rc::clone(&self.core),
            id,
        })
    }

    /// `hideOverlay()`：隐藏栈顶并恢复焦点。
    pub fn hide_overlay(&mut self) {
        {
            let mut core = self.core.borrow_mut();
            let Some(entry_id) = core.overlay_stack.last().map(|entry| entry.id) else {
                return;
            };
            core.clear_overlay_focus_restore_for(entry_id);
            core.retarget_overlay_pre_focus(entry_id);
            let Some(entry) = core.remove_overlay(entry_id) else {
                return;
            };
            if core.focused == Some(FocusTarget::Overlay { id: entry_id }) {
                let next = core
                    .topmost_visible_overlay()
                    .map(|overlay| FocusTarget::Overlay { id: overlay })
                    .or(entry.pre_focus);
                core.set_focus(next);
            }
            if core.overlay_stack.is_empty() {
                core.hide_terminal_cursor();
            }
        }
        // `set_focus` 可能因 restore 状态改写了实际焦点，统一按脏位刷新。
        self.flush_pending_focus_sync();
        self.request_render(false);
    }

    /// `hasOverlay()`：存在可见 overlay。
    pub fn has_overlay(&self) -> bool {
        self.core.borrow().has_visible_overlay()
    }

    /// `isOverlayFocused()`。
    pub fn is_overlay_focused(&self) -> bool {
        self.core.borrow().is_overlay_focused()
    }
}
