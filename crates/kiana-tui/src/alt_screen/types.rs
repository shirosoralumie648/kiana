//! 定义备用屏公开选项、样式与回调类型及剪贴板复制结果。
//! 备用屏模块重导出这些类型，供宿主配置界面和处理复制结果。

use super::*;
use crate::clipboard::ClipboardOutcome;

// ---------------------------------------------------------------------------
// 样式/回调类型
// ---------------------------------------------------------------------------

/// 文本样式函数（TS `(text: string) => string`）。
pub type AltStyleFn = Rc<dyn Fn(&str) -> String>;
/// 搜索导航按钮样式（TS `(text, hovered) => string`）。
pub type SearchNavigationButtonStyle = Rc<dyn Fn(&str, bool) -> String>;
/// 跳到底部指示器（TS `() => string`）。
pub type ScrollToEndIndicatorFn = Rc<dyn Fn() -> String>;
/// OSC 8 链接激活（TS `(url: string) => void`）。
pub type OpenUrlFn = Rc<dyn Fn(&str)>;
/// 右键粘贴（TS `() => void`）。
pub type RightClickPasteFn = Rc<dyn Fn()>;

/// `copySelection(text)` 的结果（TS `true | false | string`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopySelectionResult {
    /// `true`：复制成功。
    Ok,
    /// `false`：通用失败（显示 `Copy failed`）。
    Failed,
    /// 字符串：失败原因（原样 flash）。
    Error(String),
    /// Result from a clipboard writer that distinguishes terminal delivery from confirmation.
    Outcome(ClipboardOutcome),
}

/// `copySelection(text)` 的异步完成回调（TS `Promise<boolean | string>` 的 resolve）。
///
/// 宿主在剪贴板写入真正结束后调用一次；TuiAltScreen 随后按 TS 的
/// `await copySelection(text)` 语义 flash `Copied!`/错误消息并请求一帧。重复调用忽略。
pub type CopySelectionDone = Rc<dyn Fn(CopySelectionResult)>;

/// `copySelection(text)` 的返回（TS `Promise<boolean | string>` 的两种状态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopySelectionDispatch {
    /// 已经完成（等价于已 resolve 的 Promise）：`copyTextToClipboard` 立即 flash 并返回结果。
    Ready(CopySelectionResult),
    /// 已接管 [`CopySelectionDone`]，稍后调用（等价于 pending 的 Promise）；UI 不阻塞。
    Pending,
}

/// 复制回调（TS `(text) => Promise<boolean | string>`）。
///
/// Rust 的 TUI 是同步渲染器，没有执行器去 await Promise：宿主拿到 [`CopySelectionDone`]
/// 后可以自由地异步完成剪贴板写入，完成时调用它（flash 与重绘在那一刻发生，语义等同 TS
/// `await` 之后的行为）。同步实现的宿主直接返回 [`CopySelectionDispatch::Ready`]，不要
/// 同时调用 `done`。
pub type CopySelectionFn = Rc<dyn Fn(&str, CopySelectionDone) -> CopySelectionDispatch>;

/// `copyActiveSelectionToClipboard()` 的返回（TS `Promise<boolean>` 的同步快照）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopySelectionStatus {
    /// 已完成：`true` = 复制成功（TS 的 `await` 结果）。
    Complete(bool),
    /// 复制回调登记了异步完成，结果稍后通过 [`CopySelectionDone`] 交付。
    Pending,
}

impl CopySelectionStatus {
    /// 同步路径的结果；`Pending` 返回 `None`。
    pub fn complete(self) -> Option<bool> {
        match self {
            CopySelectionStatus::Complete(ok) => Some(ok),
            CopySelectionStatus::Pending => None,
        }
    }
}

// ---------------------------------------------------------------------------
// 选项（§2.13.2）
// ---------------------------------------------------------------------------

/// `TuiAltScreen` 的选项（TS `TuiAltScreenOptions`）。
///
/// 构造时对缺省值求值一次（TuiAltScreen 持有的是求值后的值，运行期改本结构不生效）。
#[derive(Clone, Default)]
pub struct TuiAltScreenOptions {
    /// 每个滚轮事件移动的逻辑行数（默认 1）；`WheelScrollLines::Auto` 按速度加速。
    /// 固定行数下加速参数不生效。
    pub wheel_scroll_lines: Option<WheelScrollLines>,
    /// 初始鼠标捕获状态（默认 true），可通过 [`TuiAltScreen::set_mouse_enabled`] 动态切换。
    pub mouse: Option<bool>,
    /// 非当前搜索匹配的样式（默认 `\x1b[4m…\x1b[24m`）。
    pub search_match_style: Option<AltStyleFn>,
    /// 当前搜索匹配的样式（默认 `\x1b[1;7m…\x1b[22;27m`）。
    pub search_current_match_style: Option<AltStyleFn>,
    /// 搜索导航按钮样式（默认恒等）。
    pub search_navigation_button_style: Option<SearchNavigationButtonStyle>,
    /// 跟随末尾的主滚动视图滚离末尾时，最后一行上的可点击标签。
    pub scroll_to_end_indicator: Option<ScrollToEndIndicatorFn>,
    /// 主键单击激活 OSC 8 超链接。
    pub open_url: Option<OpenUrlFn>,
    /// 未修饰的次键按下（仅 Windows 启用）。
    pub on_right_click_paste: Option<RightClickPasteFn>,
    /// 鼠标松开时自动复制选中文本（默认 true）。
    pub copy_on_select: Option<bool>,
    /// 复制选中文本（缺省时优先系统剪贴板，再尝试 OSC 52）。回调可以同步返回结果，也可以登记
    /// [`CopySelectionDone`] 异步完成（见模块文档第 3 条）。
    pub copy_selection: Option<CopySelectionFn>,
}

impl std::fmt::Debug for TuiAltScreenOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TuiAltScreenOptions")
            .field("wheel_scroll_lines", &self.wheel_scroll_lines)
            .field("mouse", &self.mouse)
            .field(
                "search_match_style",
                &self.search_match_style.as_ref().map(|_| "<fn>"),
            )
            .field(
                "search_current_match_style",
                &self.search_current_match_style.as_ref().map(|_| "<fn>"),
            )
            .field(
                "search_navigation_button_style",
                &self.search_navigation_button_style.as_ref().map(|_| "<fn>"),
            )
            .field(
                "scroll_to_end_indicator",
                &self.scroll_to_end_indicator.as_ref().map(|_| "<fn>"),
            )
            .field("open_url", &self.open_url.as_ref().map(|_| "<fn>"))
            .field(
                "on_right_click_paste",
                &self.on_right_click_paste.as_ref().map(|_| "<fn>"),
            )
            .field("copy_on_select", &self.copy_on_select)
            .field(
                "copy_selection",
                &self.copy_selection.as_ref().map(|_| "<fn>"),
            )
            .finish()
    }
}
