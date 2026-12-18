//! 工具调用和结果的终端渲染契约。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kiana_agent_core::AgentToolResult;
use kiana_ai::types::JsonValue;
use kiana_tui::theme::theme::Theme;
use kiana_tui::tui::Component;
use serde::{Deserialize, Serialize};

/// 渲染壳类型。
///
/// TS: `types.ts#ToolDefinition.renderShell`（`"default" | "self"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderShell {
    /// `"default"`：`ToolExecutionComponent` 画标准彩色外壳。
    #[serde(rename = "default")]
    Default,
    /// `"self"`：工具自己渲染框架（`outputPad` 由渲染器自行应用）。
    #[serde(rename = "self")]
    SelfRender,
}

/// 工具结果的渲染选项。TS: `types.ts#ToolRenderResultOptions`。
///
/// 由 UI 在调用 `render_result` 时按该工具行当前状态构造；渲染器只读，不负责维护状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolRenderResultOptions {
    /// 结果视图是否展开。
    pub expanded: bool,
    /// 是否是部分/流式结果。
    pub is_partial: bool,
}

/// 工具行的共享渲染状态。
///
/// TS 的 `ToolRenderContext.state` 是渲染器自定义的 `TState`（默认 `any`）。
/// Rust 侧 `ToolRenderContext` 不做泛型（要放在 trait 对象后面传递），因此固定为
/// `Arc<Mutex<JsonValue>>`；渲染器用 JSON 保存自己的状态。
///
/// 与 `RefCell` 相比，`Arc<Mutex<_>>` 是 `Send + Sync` 的共享单元格，可以跨线程共享；
/// 持锁范围与锁的粒度由渲染器自己决定，本类型不提供额外保证（std `Mutex` 不可重入，
/// 同一线程在未释放时再次 `lock()` 可能死锁）。
pub type RenderState = Arc<Mutex<JsonValue>>;

/// 传给工具渲染器的上下文。
///
/// TS: `types.ts#ToolRenderContext<TState = any, TArgs = any>`。Rust 侧**去掉泛型**：
/// `args` 固定为 [`JsonValue`]，`state` 固定为 [`RenderState`]（见
/// `docs/wiki/reference/ARCHITECTURE.md` §5.2 的偏离说明）。14 个字段名/顺序是当前稳定契约，改动需同步测试。
pub struct ToolRenderContext {
    /// 当前工具调用参数；同一 tool call 的 call/result 渲染共享。
    pub args: JsonValue,
    /// 本次工具执行的唯一 id；同一 tool call 的 call/result 渲染稳定。
    pub tool_call_id: String,
    /// 只重绘该工具执行组件。
    ///
    /// 类型要求 `Send + Sync`：实现可能被后台计时器（耗时文本刷新）从非 UI 线程调用，
    /// 调用方负责把重绘请求转回 UI 线程。
    pub invalidate: Arc<dyn Fn() + Send + Sync>,
    /// 该渲染槽上一次返回的组件。
    ///
    /// 调用方在重绘时把上一帧缓存的组件交回，渲染器可据其复用内部状态；首帧或上次渲染
    /// 未成功缓存时为 `None`。
    pub last_component: Option<Box<dyn Component>>,
    /// 该工具行共享的渲染状态。
    pub state: RenderState,
    /// 该次执行的 cwd（§5.2 草图：`PathBuf`；转换到 JS 时用字符串）。
    pub cwd: PathBuf,
    /// 执行是否已开始。
    pub execution_started: bool,
    /// 参数是否已完整。
    pub args_complete: bool,
    /// 结果是否流式中。
    pub is_partial: bool,
    /// 结果视图是否展开。
    pub expanded: bool,
    /// TUI 当前是否显示内嵌图片。
    pub show_images: bool,
    /// 当前结果是否错误。
    pub is_error: bool,
    /// 最终结果的耗时（毫秒）；运行中、未运行或旧记录为 `None`（TS `undefined`，省略键）。
    ///
    /// TS 类型是 `number`；契约冻结为 `u64`，与 [`crate::events::ToolExecutionEndEvent`] 的
    /// `duration_ms` 保持同一量纲（调用方从同一个测量值填充两处，无需转换）。
    pub duration_ms: Option<u64>,
    /// `outputPad` 设置的水平内缩；`renderShell: "self"` 的渲染器自行应用。
    pub output_pad: usize,
}

/// 工具渲染器集合（`Pick<ToolDefinition, "renderShell" | "renderCall" | "renderResult">`）。
///
/// TS: `types.ts#ToolRenderers`。
///
/// 三个字段都是可选的：解析链返回的集合**整体生效**，不会与 base 逐字段合并；缺省的
/// `render_shell` 由消费方按 [`RenderShell::Default`] 处理。
#[derive(Clone)]
pub struct ToolRenderers {
    /// 渲染壳类型。
    pub render_shell: Option<RenderShell>,
    /// 工具调用显示。
    pub render_call: Option<RenderCallFn>,
    /// 工具结果显示。
    pub render_result: Option<RenderResultFn>,
}

// 手写 Debug：闭包字段无法 Debug，只打印 `Option::is_some`；保留字段名以便日志定位。
impl std::fmt::Debug for ToolRenderers {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ToolRenderers")
            .field("render_shell", &self.render_shell)
            .field("render_call", &self.render_call.is_some())
            .field("render_result", &self.render_result.is_some())
            .finish()
    }
}

/// 工具调用渲染函数。
///
/// TS: `(args: Static<TParams>, theme: Theme, context: ToolRenderContext<TState, Static<TParams>>) => Component`。
///
/// 用 `Arc` 以便 [`ToolRenderers`] 可 Clone；闭包要求 `Send + Sync`。返回值是该次渲染生成的
/// 组件树，所有权交给调用方；调用方可能缓存旧组件并在下一帧通过
/// `ToolRenderContext::last_component` 交回。
pub type RenderCallFn =
    Arc<dyn Fn(&JsonValue, &Theme, &ToolRenderContext) -> Box<dyn Component> + Send + Sync>;

/// 工具结果渲染函数。
///
/// TS: `(result: AgentToolResult<TDetails>, options: ToolRenderResultOptions, theme: Theme,
/// context: ToolRenderContext<...>) => Component`。
///
/// 与 [`RenderCallFn`] 一样是 `Arc` + `Send + Sync`；`options` 描述当前视图的展开/流式状态。
pub type RenderResultFn = Arc<
    dyn Fn(
            &AgentToolResult<JsonValue>,
            &ToolRenderResultOptions,
            &Theme,
            &ToolRenderContext,
        ) -> Box<dyn Component>
        + Send
        + Sync,
>;

/// 取“剩余渲染器”的回调（TS `next()`）。
///
/// 这是一个**借用**回调，只在 resolver 被调用的同步栈帧内有效；resolver 不能把
/// `&NextToolRenderersFn` 存进长期结构。需要延迟调用时，应立刻取走 `next()` 的结果，或由
/// 宿主桥接层（`kiana-extensions` 的 JS 桥）自行保存续延。
pub type NextToolRenderersFn = dyn Fn() -> Option<ToolRenderers>;

/// 选择工具调用如何绘制的 resolver。
///
/// TS: `types.ts#ToolRendererResolver`
/// （`(toolName, next) => ToolRenderers | undefined`）。resolver 按扩展加载顺序运行；
/// `next()` 返回剩余 resolver（再是已注册工具）会用的渲染器。
///
/// 解析规则：第一个返回 `Some` 的 resolver 短路，后面的 resolver 与 base 都不再运行；
/// `next()` 是惰性的，resolver 不调用它时 base 不会被求值（`kiana-extensions` 的
/// `tests/tool_renderers.rs` 锁定这些行为）。
pub type ToolRendererResolver =
    Arc<dyn Fn(&str, &NextToolRenderersFn) -> Option<ToolRenderers> + Send + Sync>;
