use std::cell::RefCell;
use std::rc::Rc;

use super::{
    Component, FocusTarget, InputListenerId, OverlayHandle, OverlayOptions, TuiInputListener,
};

/// 渲染模式：主屏（正常屏幕缓冲区）或备用屏（全屏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TuiMode {
    /// 主屏模式（`TuiMainScreen`）。
    Regular,
    /// 全屏/备用屏模式（`TuiAltScreen`）。
    Fullscreen,
}

/// `stop()` 的选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TuiStopOptions {
    /// 把渲染输出留在终端上，供接管同一终端的下一个 TUI 使用。
    pub preserve_screen: bool,
}

/// `VIEWPORT_TUI` 符号的等价位（TS `Symbol.for("@earendil-works/kiana-tui/viewport")`）。
///
/// TS 把该 symbol 当作只读标记属性放在 `TuiAltScreen` 上；Rust 没有 symbol 属性，
/// 改用 [`Tui::is_viewport_tui`] 这个默认方法表达同一判定，并保留本常量作为
/// 协议标识字符串（跨语言日志/调试用）。
pub const VIEWPORT_TUI: &str = "@earendil-works/kiana-tui/viewport";

type TuiChildren = Vec<Box<dyn Component>>;

/// TUI 门面（TS `interface TUI extends Component`）。
///
/// 具体实现（`TuiMainScreen` / `TuiAltScreen`）在 `main_screen.rs` / `alt_screen.rs`。
/// 下游通过 `&mut dyn Tui` / `Rc<RefCell<dyn Tui>>` 使用它（见 `kiana-interactive` 的
/// `tui_renderer.rs`），因此所有方法都必须保持对象安全。
pub trait Tui: Component {
    /// A host adapter may share its renderer with the outer event loop.
    fn busy(&self) -> bool {
        false
    }

    /// 渲染模式（主屏 / 备用屏）。
    fn mode(&self) -> TuiMode;
    /// 顶层子组件列表。
    ///
    /// 裸改（`push`/`remove`/重排）可能绕过实现方的挂载快照、鼠标布局与焦点簿记；
    /// 结构化增删请优先用 [`Tui::add_child`] / [`Tui::remove_child`] /
    /// [`Tui::remove_child_at`]。
    fn children(&mut self) -> &mut Vec<Box<dyn Component>>;
    /// 顶层子项数量。
    ///
    /// 代理型 `Tui`（例如扩展宿主里的 `TuiArcAdapter`）无法穿过 `RefCell` 借出
    /// `&mut Vec`，但可以覆写本方法避免调用 [`Tui::children`] 的 panic 路径。
    fn children_len(&mut self) -> usize {
        self.children().len()
    }
    /// 在持有实现方内部借用的前提下访问顶层子项。
    ///
    /// 默认实现直接转发 [`Tui::children`]；代理实现覆写它，把回调交给真正的渲染器。
    /// 回调返回后借用必须结束，因此不要在回调里再次调用 `self` 的 `children` 类方法。
    fn with_children(&mut self, f: &mut dyn FnMut(&mut TuiChildren)) {
        f(self.children())
    }
    /// 追加顶层子组件；具体实现负责刷新挂载/焦点簿记。
    fn add_child(&mut self, child: Box<dyn Component>);
    /// 按组件身份移除；被删子树是否保活或继续持有焦点由实现决定（见各实现的文档）。
    fn remove_child(&mut self, child: &dyn Component);
    /// 按下标移除子项（[`Tui::remove_child`] 的下标等价物）。
    ///
    /// 扩展 UI 的 `tui.removeChild(component)` 只能按记录的身份找到下标，拿不到挂载组件的
    /// `&dyn Component`；具体渲染器覆写它，以便同步子项 id、鼠标布局与焦点状态。
    fn remove_child_at(&mut self, index: usize) -> Option<Box<dyn Component>> {
        let children = self.children();
        if index < children.len() {
            Some(children.remove(index))
        } else {
            None
        }
    }
    /// 尝试清空顶层子组件（TS `clear()`）；具体实现可能因焦点保留而提前停止，把尚未
    /// 移除的子项留在 `children` 里（如 `main_screen.rs` 的 `clear_children` 逐个调用
    /// `remove_child_at(0)`，遇到持焦子项返回 `None` 即结束）。焦点语义按实现处理
    /// （见各实现文档）。
    fn clear_children(&mut self);
    /// 当前键盘焦点目标（TS `getFocusedComponent`）。
    fn focus(&self) -> Option<FocusTarget>;
    /// 设置键盘焦点；`None` 请求清除焦点（TS `setFocus(component | null)`）。但若存在
    /// `Blocked` 且 `blocked_by` 正是当前焦点的恢复状态，[`TuiCore::set_focus_internal`](super::TuiCore::set_focus_internal)
    /// 可能先结算它，把焦点交回 overlay（测试
    /// `blocked_replacement_set_focus_null_resumes_the_visible_overlay`）。
    fn set_focus(&mut self, target: Option<FocusTarget>);
    /// 压入 overlay 并返回控制句柄；捕获型 overlay 在可见时立即获得焦点
    /// （TS `showOverlay`）。
    fn show_overlay(
        &mut self,
        component: Box<dyn Component>,
        options: OverlayOptions,
    ) -> Box<dyn OverlayHandle>;
    /// 移除最近压入的 overlay（TS `hideOverlay`）；若它正持有焦点，把焦点交给最上层
    /// 可见的捕获型 overlay（`topmost_visible_overlay` 跳过 `non_capturing`）或它的
    /// `preFocus`。
    fn hide_overlay(&mut self);
    /// 是否存在**可见** overlay（TS `hasOverlay`）；被隐藏的 overlay 不计入。
    fn has_overlay(&self) -> bool;
    /// 启动终端并按顺序执行生命周期钩子（TS `start()`）。
    fn start(&mut self);
    /// 停止终端；`options` 会传给生命周期钩子，是否保留屏幕由具体渲染器决定
    /// （TS `stop(options)`）。
    fn stop(&mut self, options: TuiStopOptions);
    /// 立即渲染一帧（TS `renderNow(force)`）；`force` 为真时先重置渲染器缓存。
    fn render_now(&mut self, force: bool);
    /// 请求渲染（TS `requestRender(force)`）；`force` 走"重置状态 + 立即"路径。
    fn request_render(&mut self, force: bool);
    /// Shared flag for requesting a render from a mounted component or async UI task.
    fn render_requested_handle(&self) -> Option<Rc<std::cell::Cell<bool>>> {
        None
    }
    /// 注册键盘输入监听器并返回注销用的 id；按注册顺序调用。
    fn add_input_listener(&mut self, listener: TuiInputListener) -> InputListenerId;
    /// 注销输入监听器（TS `removeInputListener`）；未知 id 为 no-op。
    fn remove_input_listener(&mut self, id: InputListenerId);
    /// 查询终端前景/背景/调色板（OSC 10/11/4 + DA1）。
    ///
    /// TS 返回 Promise；超时后 resolve 为已收到的部分（可能为空）。Rust 用 boxed future，
    /// 借 `&mut self` 直到完成。
    fn query_terminal_colors(
        &mut self,
        timeout_ms: u64,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = crate::terminal_colors::TerminalColors> + '_>,
    >;

    /// 是否为"视口 TUI"（TS `isViewportTUI(tui)`：`tui[VIEWPORT_TUI] === true`）。
    ///
    /// 只有备用屏渲染器（`TuiAltScreen`）返回 `true`；主屏渲染器保持默认 `false`。
    /// 取代 TS 的 symbol 标记属性（见 [`VIEWPORT_TUI`]）。
    fn is_viewport_tui(&self) -> bool {
        false
    }
}

type PendingTuiUpdate = Box<dyn FnOnce(&mut dyn Tui)>;

/// Shared extension access to a UI-thread renderer.
pub struct ExtensionTui {
    scheduled: std::cell::Cell<bool>,
    renderer: RefCell<Box<dyn Tui>>,
    pending: RefCell<std::collections::VecDeque<PendingTuiUpdate>>,
}

impl ExtensionTui {
    pub fn new(renderer: impl Tui + 'static) -> Self {
        Self {
            renderer: RefCell::new(Box::new(renderer)),
            scheduled: Default::default(),
            pending: RefCell::new(Default::default()),
        }
    }

    pub fn read<R>(&self, f: impl FnOnce(&dyn Tui) -> R) -> Option<R> {
        let tui = self.renderer.try_borrow().ok()?;
        (!tui.busy()).then(|| f(&**tui))
    }

    pub fn try_update<R>(&self, f: impl FnOnce(&mut dyn Tui) -> R) -> Option<R> {
        let mut tui = self.renderer.try_borrow_mut().ok()?;
        if tui.busy() {
            return None;
        }
        let result = f(&mut **tui);
        loop {
            let Some(next) = self.pending.borrow_mut().pop_front() else {
                break;
            };
            next(&mut **tui);
        }
        Some(result)
    }

    pub fn update(self: &std::sync::Arc<Self>, f: impl FnOnce(&mut dyn Tui) + 'static) {
        self.pending.borrow_mut().push_back(Box::new(f));
        if self.try_update(|_| ()).is_none()
            && self.renderer.try_borrow().is_ok()
            && !self.scheduled.replace(true)
        {
            let handle = std::sync::Arc::clone(self);
            tokio::task::spawn_local(async move {
                handle.scheduled.set(false);
                handle.try_update(|_| ());
            });
        }
    }
}

/// `isViewportTUI(tui)`：判定某个 TUI 是否为视口 TUI（备用屏）。
pub fn is_viewport_tui(tui: &dyn Tui) -> bool {
    tui.is_viewport_tui()
}

/// 带布局根的 TUI（TS `interface ViewportTUI extends TUI`）。
///
/// 只有备用屏渲染器实现它：`render(width)` 变为 `layoutRoot?.render(width) ?? super.render(width)`，
/// 且 `getMountedRoots()` 只返回 `layoutRoot`。`TuiAltScreen`（`alt_screen.rs`）实现本 trait
/// 的同时把 [`Tui::is_viewport_tui`] 覆写为 `true`。
pub trait ViewportTui: Tui {
    /// 设置布局根（`setLayoutRoot(component)`；TS 的 `undefined` 对应 `None`）。
    fn set_layout_root(&mut self, component: Option<Box<dyn Component>>);
}
