//! 多行编辑器的公开类型与入口，兼容 TypeScript 参考实现的编辑语义。
//! 输入、粘贴、光标导航、渲染和自动补全按职责分布在子模块。
//! UTF-16 偏移、宿主集成契约与状态不变量见 [`Editor`]。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::autocomplete::ApplyCompletionResult;
use crate::components::select_list::{SelectItem, SelectList, SelectListTheme};
use crate::terminal_colors::Terminal;
use crate::text::{KillRing, UndoStack};
use crate::tui::{CURSOR_MARKER, Component, Timer};

use self::autocomplete_request::{
    DeferredForceRequest, InFlightRequest, NoopTimer, PendingDebounce, ProviderCell, QueuedRequest,
};

mod autocomplete_menu;
mod autocomplete_request;
mod component;
mod editing;
mod history;
mod input;
mod navigation;
mod paste;
mod render;
mod segments;
mod undo;
mod utf16;
mod wrapping;

pub mod paste_store;

pub use paste_store::PasteStore;
pub use wrapping::word_wrap_line;

#[cfg(test)]
mod tests;

/// Collapse a paste when either threshold is exceeded. Characters are counted in UTF-16 units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasteCollapseConfig {
    pub enabled: bool,
    pub max_lines: i64,
    pub max_chars: u64,
}

impl Default for PasteCollapseConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_lines: 10,
            max_chars: 1000,
        }
    }
}

/// Image data corresponding to an editor attachment marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorImageAttachment {
    pub mime_type: String,
    pub data: String,
}

pub type EditorImageSubmitCallback = Box<dyn FnMut(&str, &[EditorImageAttachment])>;

/// 一个字素段：`segment` 是文本，`index` 是 UTF-16 偏移。
///
/// 起点来自 `Intl.Segmenter` 的等价实现；对有效的 paste marker，`merge_markers` 会把
/// 其覆盖的多个基础段合并成一个 `TextSegment`（`segment` 为 marker 全文），使光标移动
/// 与删除把它当作原子段（不会落进 marker 内部）；换行先按整段计算宽度，段宽超过
/// `max_width` 时 [`word_wrap_line`] 会递归切分该段、产出多个显示块（编辑上仍是原子）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSegment {
    /// 段文本。paste marker 段在这里是整个 marker 原文，而不是其中的各个字素。
    pub segment: String,
    /// UTF-16 偏移。
    pub index: usize,
}

/// 换行后的一个文本块；`start_index`/`end_index` 是原行中的 UTF-16 偏移。
///
/// 同一个 [`word_wrap_line`] 返回的块首尾相接：`chunks[i].end_index` 等于
/// `chunks[i + 1].start_index`，第一块从 0 开始，最后一块到原行的 UTF-16 长度结束。
/// 因此 `utf16_slice(line, chunk.start_index, chunk.end_index)` 能还原每块，按顺序拼接
/// 即得到原行（`tests/editor.rs` 的 `word_wrap_splits_*` 用例就是这样校验的）。
/// `text` 就是该切片的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextChunk {
    /// 块文本，等于 `utf16_slice(原行, start_index, end_index)`。
    pub text: String,
    /// 块首在原行中的 UTF-16 偏移（含）。
    pub start_index: usize,
    /// 块尾在原行中的 UTF-16 偏移（不含）。
    pub end_index: usize,
}

impl TextChunk {
    fn new(text: String, start_index: usize, end_index: usize) -> Self {
        TextChunk {
            text,
            start_index,
            end_index,
        }
    }
}

// ============================================================================
// 常量 / 类型
// ============================================================================

/// 默认触发字符（TS `DEFAULT_AUTOCOMPLETE_TRIGGER_CHARACTERS`）。
const DEFAULT_AUTOCOMPLETE_TRIGGER_CHARACTERS: [char; 2] = ['@', '#'];
/// 自动补全下拉默认最大可见行数。
const DEFAULT_AUTOCOMPLETE_MAX_VISIBLE: usize = 5;

/// 编辑器状态（TS `EditorState`）。
///
/// 不变量：`lines` 至少一行（构造函数、`set_text_internal`、提交后都保证）；
/// `cursor_line` 是 `lines` 的有效下标；`cursor_col` 是该行的 UTF-16 偏移，且不超过该行
/// 长度。整个结构会被 `EditorSnapshot` 克隆进撤销栈，所以任何改变文本或光标的操作都
/// 必须在改完后保持一致（不要只改一半）。这些不变量由内置 `CombinedAutocompleteProvider`
/// 与内部编辑路径维持；自定义 provider 返回的 `ApplyCompletionResult` 必须由 provider
/// 实现保证有效，编辑器原样写入、不做校验。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditorState {
    /// 逻辑行（不含换行符）；`get_text` 用 `\n` 把它们连起来。
    pub lines: Vec<String>,
    /// 光标所在行，是 `lines` 的下标。
    pub cursor_line: usize,
    /// UTF-16 码元偏移。
    pub cursor_col: usize,
}

/// 撤销快照：编辑器文本 + paste registry。
#[derive(Debug, Clone)]
struct EditorSnapshot {
    state: EditorState,
    pastes: BTreeMap<u64, paste::PasteContent>,
    paste_counter: u64,
    images: BTreeMap<u64, Rc<EditorImageAttachment>>,
    image_counter: u64,
}

/// 视觉行（`buildVisualLineMap` 的元素）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VisualLine {
    logical_line: usize,
    start_col: usize,
    length: usize,
}

/// 边框渲染回调（TS 的 `protected renderTopBorder/renderBottomBorder` 覆写点）。
///
/// 参数：`width`、隐藏行数、边框着色函数、**默认实现已着色好的边框**（即基类渲染结果，
/// 可直接返回或在其基础上拼接）。
pub type BorderRenderFn =
    Arc<dyn Fn(usize, usize, &dyn Fn(&str) -> String, &str) -> String + Send + Sync>;

/// 文本回调（TS `onSubmit` / `onChange` 的 `(text: string) => void`）。
///
/// 同步调用：编辑器在回调返回后才继续当前操作。没有 `Send` 约束，与 [`Editor`] 一样只能
/// 在创建它的线程上使用。
pub type EditorTextCallback = Box<dyn FnMut(&str)>;

/// 编辑器主题（TS `EditorTheme`）。
#[derive(Clone)]
pub struct EditorTheme {
    /// 边框着色：接收整条边框文本，返回带 ANSI 的字符串。[`EditorTheme::plain`] 使用恒等
    /// 函数（不加颜色）。
    pub border_color: Arc<dyn Fn(&str) -> String>,
    /// 补全下拉列表的主题（选中行高亮等），见 [`SelectListTheme`]。
    pub select_list: SelectListTheme,
}

impl EditorTheme {
    /// 恒等主题：边框不加 ANSI，列表用 [`SelectListTheme::plain`]。
    pub fn plain() -> Self {
        EditorTheme {
            border_color: Arc::new(|text: &str| text.to_string()),
            select_list: SelectListTheme::plain(),
        }
    }
}

impl std::fmt::Debug for EditorTheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorTheme")
            .field("border_color", &"<fn>")
            .field("select_list", &"<select list theme>")
            .finish()
    }
}

/// 编辑器选项（TS `EditorOptions`）。
///
/// 两个字段都在 [`Editor::new`] 里归一化；`None` 与非法值（NaN/∞）都落回默认值，不会
/// panic。对应的 setter 使用同一套规则。
#[derive(Debug, Clone, Default)]
pub struct EditorOptions {
    /// 水平内边距（列）。构造时 `max(0, floor(v))`；渲染时再限制为不超过
    /// `(width - 1) / 2`，避免两侧 padding 占满整行。
    pub padding_x: Option<f64>,
    /// 补全下拉的最大可见行数。构造时 `floor(v)` 后夹到 `[3, 20]`；`None`/非有限值用 5。
    pub autocomplete_max_visible: Option<f64>,
}

/// Editor 对 TUI 的最小依赖（TS `TUI` 中 Editor 只用 `terminal.rows` 与 `requestRender()`）。
#[derive(Clone)]
pub struct EditorTui {
    /// 终端句柄；编辑器只调用它的 `rows()`（可见行数上限与翻页大小）。
    pub terminal: Rc<RefCell<Box<dyn Terminal>>>,
    /// 请求宿主重绘；编辑器不会自己渲染，只在状态需要重新绘制时调用它。
    pub request_render: Rc<dyn Fn()>,
}

impl EditorTui {
    /// 显式提供终端与重绘回调。
    ///
    /// 两个成员都是 `Rc`，因此 [`Editor`]（持有本结构）不是 `Send`，只能在单个线程内使用。
    pub fn new(terminal: Rc<RefCell<Box<dyn Terminal>>>, request_render: Rc<dyn Fn()>) -> Self {
        EditorTui {
            terminal,
            request_render,
        }
    }

    /// 只给终端；重绘回调为 no-op（纯测试/一次性渲染场景）。
    ///
    /// 注意依赖 `requestRender` 的路径（设置 padding/最大可见数、补全结果落地）不会触发
    /// 重绘，宿主需要自行安排渲染。
    pub fn from_terminal(terminal: Rc<RefCell<Box<dyn Terminal>>>) -> Self {
        EditorTui {
            terminal,
            request_render: Rc::new(|| {}),
        }
    }

    fn rows(&self) -> usize {
        self.terminal.borrow().rows()
    }

    fn request_render(&self) {
        (self.request_render)();
    }
}

impl std::fmt::Debug for EditorTui {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorTui").finish_non_exhaustive()
    }
}

/// 撤销合并状态（TS `lastAction`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastAction {
    Kill,
    Yank,
    TypeWord,
}

/// 字符跳转方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JumpDirection {
    Forward,
    Backward,
}

/// 自动补全状态（TS `autocompleteState`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutocompleteState {
    Regular,
    Force,
}

// ============================================================================
// Editor
// ============================================================================

/// 多行编辑器（TS `class Editor implements Component, Focusable`）。
///
/// 支持词感知换行、括号粘贴（大粘贴折叠为 `[paste #N …]` 标记）、历史浏览、
/// Emacs 风格 kill ring、撤销栈、字符跳转、粘性列、自动补全（防抖 + 快照校验 + 串行化）、
/// 上下滚动指示边框与鼠标命中。
///
/// ## 与 TS 的表示差异
///
/// 1. **UTF-16 偏移**：TS 里 `cursorCol`、`TextChunk.startIndex/endIndex`、paste marker
///    区间、`line.length`/`slice` 全是 UTF-16 码元。本模块内部一律沿用 UTF-16 偏移，
///    用 `utf16_slice` 系列辅助函数复刻 JS 的 `slice` 语义；落在代理对中间的切片用
///    `U+FFFD` 代替孤立代理项（与 `crate::text` 的 `units_to_string` 约定一致）。
/// 2. **TUI 依赖**：[`EditorTui`] 只携带 Editor 真正用到的两件事——终端句柄
///    （`rows`）与重绘回调（`requestRender`）。TS 的 `this.tui` 是完整 TUI 对象，但 Editor
///    从不调用它的其它成员。
/// 3. **异步补全**：TS 的 provider 调用是 Promise。Rust 侧 [`Component`] 是同步 trait，
///    因此请求在编辑器内以**可轮询 future** 的形式持有：`render` 开头与 [`Editor::tick`]
///    会 pump 一次。TS 的 `startAutocompleteRequest` 总是 `await previousTask`（至少让出一个
///    微任务），因此同一同步批次里的多次 `handleInput` 只有最后一次会真正调用 provider；
///    Rust 用 `QueuedRequest` 复刻：`request_autocomplete` 只排队，provider 调用推迟到
///    宿主处理完这一批输入后的 pump（帧边界）。future 就绪时结果立即按 TS 的快照校验规则
///    应用；`getSuggestions` 尚未就绪时由宿主在下一次 tick/render 继续轮询。防抖（20ms）
///    记录为绝对截止时间（[`Editor::autocomplete_deadline_ms`]），宿主据此安排唤醒
///    （[`Editor::has_pending_autocomplete_work`] 表示是否还需要继续 tick）；宿主也可用
///    [`Editor::set_timer`] 注入定时器，让到期的防抖自行请求重绘（TS 的 `setTimeout`）；
///    测试可安装假时钟（[`Editor::set_clock`]）。
///
///    **宿主集成契约**（与 `Loader`/`TuiBase::set_timer` 相同）：组件内不持有异步运行时，
///    20ms 防抖与在飞 future 都需要宿主驱动——要么在处理完输入后调用 [`Editor::tick`]
///    （或渲染，[`Editor::render`] 开头会 pump），要么用 [`Editor::set_timer`] 注入真实定时器
///    让到期的防抖请求一次重绘。默认 [`NoopTimer`] 不调度（`docs/wiki/reference/spec/tui-components.md` §8.2
///    明确建议“把防抖实现为 deadline、由外部渲染循环推进”）；若宿主既不 tick 也不注入
///    定时器，`@`/`#` 防抖补全永远不会调用 provider。
///
///    与 TS 的一处时序差异：TS 的 `render()` 从不推进补全状态，结果总在微任务里应用；
///    Rust 的同步 `Component` 没有微任务边界，`render` 开头会 pump，因此 provider 的 future
///    若**立即就绪**，菜单可能在同一帧内出现（TS 要等一个微任务）。真实事件循环里微任务
///    先于下一帧排空，二者用户可见行为一致；仅同步测试的断言顺序会差一步。
/// 4. **provider 的临时移动**：TS 的 Promise 在 provider 上 `await`，期间 `applyCompletion`
///    仍可调用。Rust 里请求 future 需要独占 `&mut provider`，因此 provider 在请求在飞期间
///    被暂时移入 future（完成或被丢弃时由 `ProviderReturnGuard` 自动放回槽位）。在飞窗口内
///    需要同步调用 provider（应用候选、`shouldTriggerFileCompletion`）时，先丢弃在飞请求
///    取回 provider（`Editor::reclaim_provider`；丢失的结果本来也会被取消作废），因此
///    在飞窗口内的同步调用看到的是最新 provider 状态，交互结果不受影响。
/// 5. **可覆写边框**：TS 的 `protected renderTopBorder/renderBottomBorder` 在 Rust 用
///    [`Editor::set_top_border_renderer`]/[`Editor::set_bottom_border_renderer`] 安装回调
///    表达（`CustomEditor` 的继承覆写点）。
/// 6. **`wordWrapLine` 的单字素保护**：若一个**单个字素**（宽字符/emoji/tab）的可见宽度
///    大于 `maxWidth`，该不可拆分字素保留在独立块中；渲染器会按终端视口裁切，编辑器不崩溃。
/// 7. **paste registry 顺序**：`pastes` 用 `BTreeMap`（按 id 升序）。`getExpandedText` 的
///    替换顺序因此是 id 升序，而 TS 是 `Map` 的插入顺序——只有"某个粘贴内容里恰好含有
///    另一个有效 marker 的字面文本"时才有可观察差异；重编号路径要求升序，正好与此一致。
/// 8. **补全光标是无符号数**：`docs/wiki/reference/spec/tui-components.md` §5.1/§8.2 冻结的
///    [`ApplyCompletionResult`] 用 `cursor_col: usize`。TS 的 `applyCompletion` 测试辅助函数
///    会算出**负数** `cursorCol`（`cursorCol - prefix.length + item.value.length`），随后靠
///    JS 的负数 `slice` 语义回绕；Rust 的 provider 契约无法表达负数（同样的算术会下溢），
///    编辑器原样存储 provider 返回的 `usize`。自带 `CombinedAutocompleteProvider` 永远返回
///    `>= 0`，因此只有自定义 provider 才会碰到；要逐字复刻需把该冻结契约改成有符号数。
///
/// ## 一次按键的执行流程
///
/// 1. 宿主把终端输入解码成字符串，经 [`Component`] 的 `handle_input` 进入
///    [`Editor::handle_input_data`]。
/// 2. `handle_input_data` 按固定顺序分派（函数内 A–R 注释）。**多数分支命中后直接
///    return**，例如补全菜单可见时 Tab 先应用候选而不是重新触发补全；例外见 A（字符跳转
///    模式下遇到控制字符会清掉 `jump_mode` 后继续向下分派）与 E（`tui.select.confirm`
///    在补全前缀以 `/` 开头时继续落到提交分支；无选中项或无 provider 时也会穿出整个 E
///    分支）。方向键只有在首/末视觉行时才**可能**转入历史浏览（还有“编辑器为空 /
///    正在浏览历史 / 光标在行首”等额外条件）。
/// 3. 编辑操作在改完状态后调用 `emit_change`，由 `on_change` 把整段文本交给宿主；提交时
///    `submit_value` 先清空编辑器，再调用 `on_submit`（回调看到的是已清空的编辑器）。
/// 4. 自动补全只记录“排队项 / 防抖截止时间”，provider 的实际调用推迟到宿主下一次
///    [`Editor::tick`] 或 `render` 时的 [`Editor::pump_autocomplete`]。
///
/// ## 渲染流程
///
/// [`Editor::render_editor`] 依次：pump 补全 → 限制 padding 并计算内容宽度 → 用布局宽度
/// 生成视觉行（[`word_wrap_line`]）→ 调整 `scroll_offset` 让光标可见 → 输出顶边框、可见行
/// （可见行用 `render_fake_cursor` 标出光标；焦点在编辑器时再额外输出 [`CURSOR_MARKER`]）、
/// 底边框、补全列表。
/// 返回的文本行由“左 padding + 内容 + 空格填充到内容宽度 + 右 padding”拼成，边框行使用
/// 完整的 `width`；编辑器不再对结果做二次裁剪（自定义边框回调可以返回任意内容）。
///
/// ## 主要不变量
///
/// - `state.lines` 至少有一行（构造函数、`set_text_internal`、提交后都保证）；
///   `cursor_line` 是它的有效下标；`cursor_col` 是该行的 UTF-16 偏移，范围
///   `0..=utf16_len(line)`。文本编辑都先按 UTF-16 切出光标前后缀再拼接，避免拆开代理对。
///   该不变量由内置 `CombinedAutocompleteProvider` 与编辑器内部的编辑路径维持；自定义
///   provider 返回的 [`ApplyCompletionResult`] 必须由 provider 实现保证有效（`lines`
///   非空、`cursor_line`/`cursor_col` 在界内），`apply_completion` 原样写入、不做校验。
/// - 折叠粘贴标记对应 `pastes` 中的内容。`paste_counter` 是当前最大 id；删除标记同时调整
///   登记表、计数器和文本中的编号。撤销快照一起保存这些状态。
/// - `autocomplete_start_token` 只增不减：防抖/排队项携带发起时的值，pump 启动前比对，
///   过期项直接丢弃；`autocomplete_request_id` 则区分同一 token 下真正发出的请求。
/// - 请求在飞（`autocomplete_in_flight` 非空）时 provider 可能被 future 独占、槽位为
///   `None`；此时 `provider_available()` 仍为真，但任何同步调用 provider 的路径必须先
///   用内部的 `reclaim_provider` 取回（会丢弃该在飞请求）。
///
/// ## 失败模式
///
/// - 单个字素宽于 `max_width` 时会保留为超宽块，终端按视口裁切；编辑器仍可接受输入。
/// - 没有 provider 时所有补全入口静默返回，不报错；provider 的 future 若一直 `Pending`，
///   需要宿主持续 tick，否则菜单不会出现。
/// - 括号粘贴超时后会将已收到的内容作为一次粘贴插入，随后恢复普通按键处理。
pub struct Editor {
    state: EditorState,

    /// 获得焦点时在光标处输出 [`CURSOR_MARKER`]。
    focused: bool,

    tui: EditorTui,
    theme: EditorTheme,
    padding_x: usize,

    /// 最近一次 render 的布局宽度（光标导航与鼠标命中共用）。
    last_width: usize,
    rendered_visible_line_count: usize,
    rendered_autocomplete_height: usize,

    /// 垂直滚动偏移。
    scroll_offset: usize,

    /// 边框着色（TS `public borderColor`）。
    pub border_color: Arc<dyn Fn(&str) -> String>,
    /// TS `protected renderTopBorder` 的覆写点。
    top_border_renderer: Option<BorderRenderFn>,
    /// TS `protected renderBottomBorder` 的覆写点。
    bottom_border_renderer: Option<BorderRenderFn>,

    // --- 自动补全 ---
    autocomplete_provider: ProviderCell,
    autocomplete_trigger_characters: Vec<char>,
    autocomplete_list: Option<SelectList>,
    /// 下拉列表的 `onSelect` 回调无法借用 `&mut Editor`，因此先把选中项暂存在这里，
    /// 交互返回后由编辑器取走并应用（见 [`Editor::drain_autocomplete_selection`]）。
    autocomplete_selected: Rc<RefCell<Option<SelectItem>>>,
    autocomplete_state: Option<AutocompleteState>,
    autocomplete_prefix: String,
    autocomplete_max_visible: usize,
    autocomplete_controller: Option<CancellationToken>,
    autocomplete_in_flight: Option<InFlightRequest>,
    autocomplete_pending_debounce: Option<PendingDebounce>,
    autocomplete_queued: Option<QueuedRequest>,
    autocomplete_deferred_force: Option<DeferredForceRequest>,
    autocomplete_start_token: u64,
    autocomplete_request_id: u64,

    // --- paste 跟踪 ---
    pastes: BTreeMap<u64, paste::PasteContent>,
    paste_counter: u64,
    paste_collapse: PasteCollapseConfig,
    paste_store: Option<Rc<PasteStore>>,
    images: BTreeMap<u64, Rc<EditorImageAttachment>>,
    image_counter: u64,
    on_submit_with_images: Option<EditorImageSubmitCallback>,

    // --- 括号粘贴缓冲 ---
    bracketed_paste: crate::stdin::BracketedPaste,

    // --- prompt 历史 ---
    history: Vec<String>,
    /// -1 = 未浏览；0 = 最近一条。
    history_index: isize,
    history_draft: Option<EditorState>,

    // --- kill ring ---
    kill_ring: KillRing,
    last_action: Option<LastAction>,

    // --- 字符跳转 ---
    jump_mode: Option<JumpDirection>,

    /// 垂直移动的粘性列。
    preferred_visual_col: Option<usize>,
    /// 吸附前的 UTF-16 偏移与字素内部的显示列偏移。
    snapped_from_cursor_col: Option<(usize, usize)>,

    // --- 撤销 ---
    undo_stack: UndoStack<EditorSnapshot>,

    /// 提交回调（TS `onSubmit`）。
    pub on_submit: Option<EditorTextCallback>,
    /// 文本变化回调（TS `onChange`）。
    pub on_change: Option<EditorTextCallback>,
    /// 禁止提交（TS `public disableSubmit`）。
    pub disable_submit: bool,

    /// 时间源（毫秒，单调）。防抖截止时间用它计算；测试可安装假时钟。
    clock: Rc<dyn Fn() -> f64>,

    /// 防抖定时器（TS 的 `setTimeout`）。默认 [`NoopTimer`]：不调度，由宿主用
    /// [`Editor::autocomplete_deadline_ms`] + [`Editor::tick`] 驱动；宿主也可
    /// [`Editor::set_timer`] 注入实现，让到期的防抖主动请求一次重绘。
    timer: Box<dyn Timer>,
}

impl Editor {
    /// 当前文本（`getText()`）。
    ///
    /// 用 `\n` 连接逻辑行；paste marker 保持字面形式，展开请用
    /// [`Editor::get_expanded_text`]。
    pub fn get_text(&self) -> String {
        self.state.lines.join("\n")
    }

    /// 行副本（`getLines()`）；修改返回值不影响编辑器。
    pub fn get_lines(&self) -> Vec<String> {
        self.state.lines.clone()
    }

    /// 当前光标位置（`getCursor()`）；`col` 是 UTF-16 偏移。
    pub fn get_cursor(&self) -> (usize, usize) {
        (self.state.cursor_line, self.state.cursor_col)
    }

    /// 当前滚动偏移（测试/宿主用）。
    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// 最近一次 render 的可见行数（测试/宿主用）。
    pub fn rendered_visible_line_count(&self) -> usize {
        self.rendered_visible_line_count
    }

    /// 最近一次 render 的自动补全高度（测试/宿主用）。
    pub fn rendered_autocomplete_height(&self) -> usize {
        self.rendered_autocomplete_height
    }

    /// 当前布局宽度（`lastWidth`）。
    ///
    /// 这是视觉行使用的宽度，不是 `render(width)` 的入参：有 padding 时等于内容宽度，
    /// 无 padding 时还会再减 1 列给行尾光标（见 [`Editor::render_editor`]）。鼠标命中与
    /// 上下移动都按它重建视觉行，所以首次 render 之前是构造时的占位值 80。
    pub fn last_width(&self) -> usize {
        self.last_width
    }
}
