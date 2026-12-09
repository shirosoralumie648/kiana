//! Applies the selected theme immediately and updates it from OSC colors and DEC 2031 reports.
//!
//! In the host's event loop, dispatch terminal input, call
//! [`InteractiveThemeController::pump`], and then render. Call `pump` on idle ticks as well so a
//! query can finish on timeout even when the terminal sends no input. Run those ticks inside the
//! single-thread Tokio runtime with its time driver enabled. The controller retains in-flight
//! queries and polls them without waiting or registering an event-loop wakeup.
//!
//! Host callbacks run while the TUI holds its mutable borrow. They can update the shared theme
//! state and request a frame, while `pump` starts any resulting query and invalidates the UI after
//! that borrow is released. A startup path can separately await colors when its host already
//! delivers terminal input independently. Otherwise it renders from the current colors or the
//! fallback palette and hands off pending queries to `pump`.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::io::IsTerminal;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::tui::TuiBase;
use crate::{TerminalColorScheme, TerminalColors};

use crate::theme::theme::{
    SYSTEM_THEME_NAME, Theme, ThemeResult, get_terminal_theme, init_theme,
    mark_terminal_colors_pending, parse_auto_theme_setting, resolve_theme_setting,
    set_terminal_color_scheme, set_terminal_colors, set_theme, set_theme_instance, terminal_colors,
    terminal_colors_pending,
};

/// `TERMINAL_QUERY_TIMEOUT_MS = 100`。
///
/// system 主题在终端回色之前保持灰阶的时间：终端会在颜色回复之后紧接着回 DA1，所以只有
/// 两者都不回的终端才会用满这个超时；更晚到达的回复仍然会生效。
///
/// 它是 `requestTerminalColors` 与控制器查询共用的固定值，调用方没有覆盖入口；host 从
/// 收到调用时开始计时，超时后以截止时刻的部分结果完成 future（迟到回复仍走 late-reply
/// 回调，见 [`ThemeHost::query_terminal_colors`]）。
pub const TERMINAL_QUERY_TIMEOUT_MS: u64 = 100;
// Keep a small window for replies to settings that changed while OSC was in flight.
const MAX_RETAINED_COLOR_QUERIES: usize = 8;

/// 控制器使用 host 的方式（TS: `TUI` 的六个成员）。
///
/// 之所以需要这个 trait：`crate::Tui` 只冻结了 `query_terminal_colors(timeout_ms)`（没有
/// `onLateReply`），明暗方案通知是 `TuiBase` 的固有方法；`TuiAltScreen` 也没有本模块内的
/// 实现（它已暴露 `base_mut()`，外部可自行适配）。实现见本模块末尾的 `TuiBase` /
/// `TuiMainScreen`。
///
/// trait 是对象安全的，控制器只持有 `&mut dyn ThemeHost`。[`ThemeHost::query_terminal_colors`]
/// 返回 `'static` future 而不是借用 host 的 future，这是硬约束：查询 future 会被存进控制器
/// 的 `pending_queries`，在后续任意一次驱动里轮询，那时 host 已经被调用方重新借用。实现者
/// 必须把查询需要的终端状态（`TuiBase` 用 `Rc<RefCell<…>>`）移进 future，不能捕获
/// `&mut self`。
pub trait ThemeHost {
    /// Whether this host can exchange OSC queries and replies with a terminal.
    /// Hosts backed by other transports can report their own capabilities.
    fn supports_terminal_color_queries(&self) -> bool {
        std::io::stdin().is_terminal()
            && std::io::stdout().is_terminal()
            && !std::env::var_os("TERM").is_some_and(|term| term == "dumb")
    }

    /// Whether terminal input continues to reach the query handler while the controller's future
    /// holds the host borrow. Return `true` only while an independent input dispatcher is active.
    fn can_wait_for_terminal_colors(&self) -> bool {
        false
    }

    /// TS: `ui.queryTerminalColors({ timeoutMs, onLateReply })`。
    ///
    /// 查询失败等同于「终端没有上报颜色」：返回默认（空）颜色。
    ///
    /// 超时语义（`TuiBase` 的实现如此，见其 `query_terminal_colors_with_late_reply`）：
    /// `timeout_ms` 从调用时刻起算，future 在截止时刻以已收集的部分结果完成；截止后到达的
    /// 回复通过 `on_late_reply` 再交付一次。调用方不能假设 future 完成后不再有回调——控制器
    /// 依赖迟到回复来补上超时后的颜色。
    fn query_terminal_colors(
        &mut self,
        timeout_ms: u64,
        on_late_reply: Option<Box<dyn FnMut(TerminalColors)>>,
    ) -> Pin<Box<dyn Future<Output = TerminalColors> + 'static>>;

    /// TS: `ui.setTerminalColorSchemeNotifications(enabled)`。
    ///
    /// 控制 host 是否向终端开启方案上报（`TuiBase` 写 `?2031h`/`?2031l`）；它不负责过滤
    /// 已注册的监听器。
    fn set_scheme_notifications(&mut self, enabled: bool);

    /// TS: `ui.onTerminalColorSchemeChange(listener)` → 取消用的 id。
    ///
    /// 回调在 host 收到终端上报时同步执行（`TuiBase` 在 `handle_terminal_input` 内部调用），
    /// 返回的 id 必须原样交给 [`ThemeHost::remove_scheme_listener`]。
    fn add_scheme_listener(&mut self, listener: Box<dyn FnMut(TerminalColorScheme)>) -> usize;

    /// TS: `unsubscribe()`。
    ///
    /// 传入 [`ThemeHost::add_scheme_listener`] 返回的 id；未知 id 应被忽略（`TuiBase` 用
    /// `retain` 实现）。
    fn remove_scheme_listener(&mut self, id: usize);

    /// TS: `ui.invalidate()`。
    ///
    /// 使已挂载组件失效（`TuiBase` 映射到 `invalidate_all`，即所有根与 overlay 组件）。
    fn invalidate(&mut self);

    /// TS: `ui.requestRender()`。
    ///
    /// 请求一次差分渲染；控制器从不请求强制全量渲染。
    fn request_render(&mut self);

    /// TS: `ui.requestRender()` 的**共享句柄**，可在 host 的回调栈里安全使用
    /// （`TuiBase::render_requested_handle()` 的等价物）。
    ///
    /// late reply / 明暗监听器由 host 在自己的 `&mut self` 方法里调用，控制器无法再借
    /// host；有了这个句柄，回调里的 `requestRender()` 可以像 TS 一样立即置位宿主的调度
    /// 标志（`invalidate()` 仍需下一次驱动补上，见模块文档）。默认没有句柄时退化为
    /// “下一次驱动时补一次 invalidate+requestRender”。
    ///
    /// 实现约定：返回的 `Cell` 必须就是 host 的 `request_render()` 所置位的那个标志，
    /// 否则回调路径的请求对宿主调度器不可见（`TuiBase` 正是如此）。
    fn render_requested_handle(&self) -> Option<Rc<std::cell::Cell<bool>>> {
        None
    }
}

/// TS: `requestTerminalColors(ui, apply)`。
///
/// 查询终端颜色，在完成或超时时调用 `apply`，超时后到达的回复也会再次调用。查询失败等同
/// 于终端不上报颜色（`apply({})`）。返回的 future 在第一次 `apply` 之后完成。
/// 非交互宿主直接以空结果完成，不发送 OSC。
///
/// `apply` 通过 `Rc<RefCell<…>>` 同时交给 late-reply 回调：如果迟到回复恰好发生在上面的
/// future 正在执行 `apply` 期间（`try_borrow_mut` 失败），这次迟到回复会被**丢弃**而不是
/// 排队。超时固定为 [`TERMINAL_QUERY_TIMEOUT_MS`]，调用方没有超时参数。
///
/// `kiana-coding-agent` 的启动横幅（`cli/startup_ui.rs`）用它单独查询颜色；控制器自己另有
/// 查询队列，不走这个函数。此 future 不借用宿主，可在宿主事件循环继续派发终端输入时驱动。
pub fn request_terminal_colors(
    host: &mut dyn ThemeHost,
    mut apply: Box<dyn FnMut(TerminalColors) + 'static>,
) -> Pin<Box<dyn Future<Output = ()> + 'static>> {
    if !host.supports_terminal_color_queries() {
        return Box::pin(async move { apply(TerminalColors::default()) });
    }
    let shared = Rc::new(RefCell::new(apply));
    let late = Rc::clone(&shared);
    let query = host.query_terminal_colors(
        TERMINAL_QUERY_TIMEOUT_MS,
        Some(Box::new(move |colors| {
            if let Ok(mut apply) = late.try_borrow_mut() {
                apply(colors);
            }
        })),
    );
    Box::pin(async move {
        let colors = query.await;
        if let Ok(mut apply) = shared.try_borrow_mut() {
            apply(colors);
        }
    })
}

/// TS: `InteractiveThemeController` 的选项。
///
/// 四个成员在构造时被移进控制器；闭包由控制器内部调用，因此可以捕获 `Rc`（不要求
/// `Send`/`Sync`）。宿主只需保证：`get_theme_setting` 返回当前设置、`show_error` 能展示
/// 完整文案、`on_changed` 在主题每次应用后刷新依赖主题的 UI 状态。
pub struct ThemeControllerOptions {
    /// TS: `getSettingsManager().getThemeSetting()`（只读，避免把 `kiana-config` 暴露进公开类型）。
    ///
    /// 只在控制器没有缓存设置时调用；返回值会交给 `resolve_theme_setting`（`"light/dark"`
    /// 会按终端明暗解析）。控制器**不会**写回设置管理器。
    pub get_theme_setting: Box<dyn Fn() -> Option<String>>,
    /// TS: `showError(message)`。
    ///
    /// 收到的是**已格式化**的完整消息（含 `Failed to load theme ...` 与回退说明两行）。
    pub show_error: Box<dyn Fn(&str)>,
    /// TS: `onChanged()`。
    ///
    /// 主题应用后调用（成功或失败都调用，因为失败会回退 `system`）；它只做 UI 状态刷新，
    /// 重绘由控制器自己的 `invalidate`/`requestRender` 负责。
    pub on_changed: Box<dyn Fn()>,
    /// TS: `initialThemeSetting`。
    ///
    /// 构造时作为 `current_theme_setting` 的初值；一旦有值就会遮蔽 `get_theme_setting`
    /// （测试 `uses_the_initial_theme_without_persisting_it` 锁定“不写回设置管理器”）。
    pub initial_theme_setting: Option<String>,
}

/// 控制器内部状态（`Rc<RefCell<…>>`：终端的 late reply / 明暗监听器需要同步更新它）。
///
/// 单独包成结构而不是控制器字段，是因为监听器闭包是 `'static` 的：它们持有
/// `Rc<RefCell<ControllerState>>`，在 host 的回调栈里也能更新状态（但拿不到 host）。
struct ControllerState {
    /// 设置读取闭包；只有缓存为空时才调用。
    get_theme_setting: Rc<dyn Fn() -> Option<String>>,
    /// 错误展示回调；只接收最终文案。
    show_error: Rc<dyn Fn(&str)>,
    /// 主题应用后的通知回调；不负责重绘。
    on_changed: Rc<dyn Fn()>,
    /// 缓存的主题设置；`Some` 时优先于 `get_theme_setting`。
    current_theme_setting: Option<String>,
    /// 最近一次应用的终端颜色（多次上报合并后的结果，不是单次上报）。
    terminal_colors: TerminalColors,
    /// 控制器认为已应用的主题名；`"<in-memory>"` 表示 `set_theme_instance()` 装入的实例。
    active_theme_name: Option<String>,
    /// 明暗方案通知是否开启（关闭时监听器回调直接返回）。
    auto_sync_enabled: bool,
    /// 当前注册的 host 监听器 id（rebind/dispose 时退订）。
    scheme_listener: Option<usize>,
    /// 监听器路径需要补一次 `invalidate()+requestRender()`。
    ui_dirty: bool,
    /// host 提供的共享渲染请求句柄（回调栈里立即 `requestRender()`）。
    render_requested: Option<Rc<std::cell::Cell<bool>>>,
    /// 明暗方案监听器请求了一次新的颜色查询（由 `wait_for_terminal_colors()` 发起）。
    query_requested: bool,
    /// Changes whenever a DEC report makes colors from the previous appearance stale.
    color_revision: u64,
}

/// host 的可选借用（监听器路径没有 host）。
///
/// `Host` 只在方法体执行期间存在；`None` 表示当前处于 host 的回调栈（late reply / 明暗
/// 监听器），此时任何需要 host 的动作都要记进状态，由下一次驱动补做。
enum HostRef<'a> {
    Host(&'a mut dyn ThemeHost),
    None,
}

impl HostRef<'_> {
    /// TS 的 `ui.invalidate(); ui.requestRender();`。
    ///
    /// 在 host 回调路径（late reply / 明暗监听器）里拿不到 host：记下 `ui_dirty`，由下一次
    /// [`flush_ui`] 补上。TS 在这里是立即重绘；见模块文档的「集成缺口」。
    fn invalidate_and_render(&mut self, state: &Rc<RefCell<ControllerState>>) {
        match self {
            HostRef::Host(host) => {
                host.invalidate();
                host.request_render();
            }
            HostRef::None => {
                state.borrow_mut().ui_dirty = true;
                // `requestRender()` 不必等下一次驱动：把宿主的调度标志直接置位（TS 在回调
                // 里同步调用它）。`invalidate()` 只能由下一次 `flush_ui()` 补上。
                let handle = state.borrow().render_requested.clone();
                if let Some(handle) = handle {
                    handle.set(true);
                }
            }
        }
    }
}

fn theme_setting(state: &Rc<RefCell<ControllerState>>) -> Option<String> {
    let (current, getter) = {
        let state = state.borrow();
        (
            state.current_theme_setting.clone(),
            Rc::clone(&state.get_theme_setting),
        )
    };
    // 缓存优先；并且调用 getter 时不持有 `state` 的借用（先克隆 `Rc`），避免 getter 内部
    // 重入控制器时触发 RefCell 双重借用 panic。
    current.or_else(|| getter())
}

/// TS: `resolveThemeName()` —— 没有设置时用 system。
///
/// `resolve_theme_setting()` 对非 auto 且含 `/` 的设置返回 `None`，这里统一回退
/// [`SYSTEM_THEME_NAME`]。
fn resolve_theme_name(state: &Rc<RefCell<ControllerState>>) -> String {
    resolve_theme_setting(theme_setting(state).as_deref(), get_terminal_theme())
        .unwrap_or_else(|| SYSTEM_THEME_NAME.to_string())
}

/// 主题应用后的统一通知：先让 host 失效组件（回调路径则记 `ui_dirty`），再调用 `on_changed`。
///
/// 这里**不**调用 `request_render`：需要重绘的路径（颜色应用）自己调用
/// `invalidate_and_render`。
fn notify_changed(state: &Rc<RefCell<ControllerState>>, host: &mut HostRef<'_>) {
    match host {
        HostRef::Host(host) => host.invalidate(),
        HostRef::None => state.borrow_mut().ui_dirty = true,
    }
    let callback = Rc::clone(&state.borrow().on_changed);
    callback();
}

/// 应用一个具体主题名并同步控制器状态。
///
/// 顺序：
/// 1. `set_theme(name, true)` 换全局主题并启动主题文件 watcher（失败时 `set_theme` 自己
///    回退 `system`）；
/// 2. 记录 `active_theme_name`：成功用原名，失败记 `system`；
/// 3. 让宿主的组件失效并触发 `on_changed`；
/// 4. 只有 `show_error`（设置里显式指定了主题）才把失败文案交给宿主，自动回退保持静默。
fn apply_theme_name(
    state: &Rc<RefCell<ControllerState>>,
    host: &mut HostRef<'_>,
    theme_name: &str,
    show_error: bool,
) -> ThemeResult {
    let result = set_theme(theme_name, true);
    let active_theme_name = if result.success {
        theme_name.to_string()
    } else {
        SYSTEM_THEME_NAME.to_string()
    };
    state.borrow_mut().active_theme_name = Some(active_theme_name);
    notify_changed(state, host);
    if !result.success && show_error {
        let message = format!(
            "Failed to load theme \"{theme_name}\": {}\nFell back to the system theme.",
            result.error.as_deref().unwrap_or_default()
        );
        let show_error = Rc::clone(&state.borrow().show_error);
        show_error(&message);
    }
    result
}

/// TS: `reapplyForTerminal()` —— 终端颜色或外观变化后重新应用设置。
///
/// 触发条件（两者满足其一）：
/// - 解析出的主题名是 `system`：它由终端颜色生成，颜色一变就必须重建；
/// - 解析出的名字与 `active_theme_name` 不同：例如 `light/dark` 设置随明暗切换选边。
///
/// `"<in-memory>"` 实例由用户显式装入，不参与终端的重新应用。这里不展示错误
/// （`show_error = false`），因为名字来自设置而非一次用户操作。
fn reapply_for_terminal(state: &Rc<RefCell<ControllerState>>, host: &mut HostRef<'_>) {
    if state.borrow().active_theme_name.as_deref() == Some("<in-memory>") {
        return;
    }
    let theme_name = resolve_theme_name(state);
    let active_theme_name = state.borrow().active_theme_name.clone();
    // system 无条件重建；其它主题仅在名字变化时重建，避免每次颜色上报都重载文件。
    if theme_name == SYSTEM_THEME_NAME || Some(theme_name.clone()) != active_theme_name {
        apply_theme_name(state, host, &theme_name, false);
    }
}

/// TS: `applyTerminalColors(reported)`。
///
/// `reported` 是**一次**上报（可能是超时时的部分结果）：逐字段与上一次合并——缺的字段保留
/// 旧值，避免超时把已知颜色抹掉。合并结果与旧值完全相同时直接返回（重新渲染会重建全部
/// 组件，代价高）；`palette` 按元素顺序与长度比较。等待期间即使收到空结果，也会清掉灰阶状态。
fn apply_terminal_colors(
    state: &Rc<RefCell<ControllerState>>,
    host: &mut HostRef<'_>,
    revision: u64,
    reported: TerminalColors,
) {
    if revision != state.borrow().color_revision {
        return;
    }
    let previous = state.borrow().terminal_colors.clone();
    let next = TerminalColors {
        foreground: reported.foreground.or(previous.foreground),
        background: reported.background.or(previous.background),
        palette: reported.palette.or_else(|| previous.palette.clone()),
    };
    if previous == next && !terminal_colors_pending() {
        return;
    }
    state.borrow_mut().terminal_colors = next.clone();
    // 写入全局：`get_terminal_theme()` 与 system 主题生成器都从这里读颜色；同时清 pending。
    set_terminal_colors(&next);
    // system 主题要按新颜色重建；`light/dark` 设置可能要换边。
    reapply_for_terminal(state, host);
    host.invalidate_and_render(state);
}

/// A changed DEC appearance takes effect before the next OSC query completes. A previous
/// appearance's cached colors and in-flight replies cannot override the new report.
fn apply_terminal_color_scheme_change(
    state: &Rc<RefCell<ControllerState>>,
    terminal_theme: TerminalColorScheme,
) {
    if !state.borrow().auto_sync_enabled {
        return;
    }
    let appearance_changed = get_terminal_theme() != terminal_theme;
    set_terminal_color_scheme(Some(terminal_theme));
    if appearance_changed {
        let colors = TerminalColors::default();
        {
            let mut state = state.borrow_mut();
            state.color_revision += 1;
            state.terminal_colors = colors.clone();
        }
        set_terminal_colors(&colors);
        let mut host = HostRef::None;
        reapply_for_terminal(state, &mut host);
        host.invalidate_and_render(state);
    }
    state.borrow_mut().query_requested = true;
}

/// 若 host 路径留下过 `ui_dirty`，补一次 `invalidate()+requestRender()`。
///
/// 只在能拿到 host 的驱动路径调用；标志先清零，再调用 host。
fn flush_ui(state: &Rc<RefCell<ControllerState>>, host: &mut dyn ThemeHost) {
    let dirty = state.borrow().ui_dirty;
    if dirty {
        state.borrow_mut().ui_dirty = false;
        host.invalidate();
        host.request_render();
    }
}

struct PendingColorQuery {
    revision: u64,
    response: Pin<Box<dyn Future<Output = TerminalColors>>>,
}

impl PendingColorQuery {
    fn poll(&mut self) -> Poll<TerminalColors> {
        self.response
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    }
}

/// Applies a theme and keeps it synchronized with terminal input via [`Self::pump`].
pub struct InteractiveThemeController {
    state: Rc<RefCell<ControllerState>>,
    latest_query: Option<PendingColorQuery>,
    previous_queries: VecDeque<PendingColorQuery>,
}

impl InteractiveThemeController {
    /// TS: `constructor(ui, options)`。
    ///
    /// 构造会立即产生可观察副作用：解析并应用初始主题（`init_theme(..., true)`，同时启动
    /// 主题文件 watcher），并注册明暗方案监听器。会等待查询的宿主在此期间使用灰阶。
    /// 此时 `auto_sync_enabled` 仍为 `false`，要等
    /// `apply_from_settings()` 依据设置调用 `set_auto_sync()` 后，host 才开启终端上报。
    ///
    /// `init_theme` 没有返回值：初始主题加载失败时会静默回退 `system`，错误不会经过
    /// `show_error`（与 TS 的构造器一致）。
    pub fn new(host: &mut dyn ThemeHost, options: ThemeControllerOptions) -> Self {
        let state = Rc::new(RefCell::new(ControllerState {
            get_theme_setting: Rc::from(options.get_theme_setting),
            show_error: Rc::from(options.show_error),
            on_changed: Rc::from(options.on_changed),
            current_theme_setting: options.initial_theme_setting,
            terminal_colors: (*terminal_colors()).clone(),
            active_theme_name: None,
            auto_sync_enabled: false,
            scheme_listener: None,
            ui_dirty: false,
            render_requested: host.render_requested_handle(),
            query_requested: false,
            color_revision: 0,
        }));
        let active_theme_name = resolve_theme_name(&state);
        state.borrow_mut().active_theme_name = Some(active_theme_name.clone());
        if host.supports_terminal_color_queries() && host.can_wait_for_terminal_colors() {
            mark_terminal_colors_pending();
        } else if terminal_colors_pending() {
            set_terminal_colors(&terminal_colors());
        }
        init_theme(Some(&active_theme_name), true);
        let controller = InteractiveThemeController {
            state,
            latest_query: None,
            previous_queries: VecDeque::new(),
        };
        controller.bind_terminal_color_scheme_listener(host);
        controller
    }

    /// TS: `rebindTui()` —— 换一个 TUI 实例时重新绑定监听器与通知开关。
    ///
    /// 先退订旧 id（若有），再向新 host 注册新监听器并重新获取渲染句柄；通知开关按当前
    /// `auto_sync_enabled` 重新同步。控制器保留已应用主题与合并后的终端颜色，因此换屏不会
    /// 触发重新查询。
    pub fn rebind_tui(&mut self, host: &mut dyn ThemeHost) {
        let previous = self.state.borrow_mut().scheme_listener.take();
        if let Some(id) = previous {
            host.remove_scheme_listener(id);
        }
        let render_requested = host.render_requested_handle();
        self.state.borrow_mut().render_requested = render_requested;
        let listener_state = Rc::clone(&self.state);
        let id = host.add_scheme_listener(Box::new(move |terminal_theme| {
            apply_terminal_color_scheme_change(&listener_state, terminal_theme);
        }));
        self.state.borrow_mut().scheme_listener = Some(id);
        let auto_sync = self.state.borrow().auto_sync_enabled;
        if host.supports_terminal_color_queries() {
            host.set_scheme_notifications(auto_sync);
        }
    }

    /// Applies the selected theme and starts color probing synchronously. Ready results are
    /// applied immediately in Tokio. Call [`Self::pump`] for pending results whenever the
    /// returned future is dropped or the host does not drive input independently.
    pub fn apply_from_settings<'a>(
        &'a mut self,
        host: &'a mut dyn ThemeHost,
    ) -> Pin<Box<dyn Future<Output = ()> + 'a>> {
        let theme_setting = theme_setting(&self.state);
        let theme_name = resolve_theme_name(&self.state);
        // auto 形式（`light/dark`）需要跟随终端明暗切换；system 主题本身由终端颜色生成，
        // 同样需要监听变化。固定主题名则关闭通知。
        let auto_sync = parse_auto_theme_setting(theme_setting.as_deref()).is_some()
            || theme_name == SYSTEM_THEME_NAME;
        self.set_auto_sync(host, auto_sync);
        {
            let mut host_ref = HostRef::Host(&mut *host);
            // 只有设置里显式指定了主题时才展示错误。
            apply_theme_name(
                &self.state,
                &mut host_ref,
                &theme_name,
                theme_setting.is_some(),
            );
        }
        self.start_query(host);
        self.wait_for_terminal_colors(host)
    }

    /// Advances callbacks and OSC queries without awaiting terminal input.
    /// Call after dispatching terminal input and before rendering, including on idle ticks
    /// inside Tokio. Pending work remains available on the next tick.
    pub fn pump(&mut self, host: &mut dyn ThemeHost) {
        self.begin_deferred(host);
        self.poll_queued_queries(host);
    }

    fn begin_deferred(&mut self, host: &mut dyn ThemeHost) {
        if self.state.borrow().query_requested {
            self.start_query(host);
        }
        flush_ui(&self.state, host);
    }

    /// Processes deferred work and waits for the latest OSC query only when the host can
    /// continue dispatching terminal input independently. Other hosts get a nonblocking poll.
    /// Call [`Self::pump`] on subsequent event-loop ticks to finish pending work.
    pub fn wait_for_terminal_colors<'a>(
        &'a mut self,
        host: &'a mut dyn ThemeHost,
    ) -> Pin<Box<dyn Future<Output = ()> + 'a>> {
        self.begin_deferred(host);
        Box::pin(async move {
            if host.supports_terminal_color_queries() && host.can_wait_for_terminal_colors() {
                self.drive_queued_queries(host).await;
            } else {
                self.poll_queued_queries(host);
            }
            flush_ui(&self.state, host);
        })
    }

    /// TS: `getThemeSelection()`。
    ///
    /// 回退链：缓存设置 → `get_theme_setting()` → `active_theme_name`。第三项在构造时已解析
    /// （通常是 `system`），因此正常使用中不会返回 `None`。
    pub fn get_theme_selection(&self) -> Option<String> {
        let current = self.state.borrow().current_theme_setting.clone();
        if current.is_some() {
            return current;
        }
        let setting = {
            let getter = Rc::clone(&self.state.borrow().get_theme_setting);
            getter()
        };
        setting.or_else(|| self.state.borrow().active_theme_name.clone())
    }

    /// TS: `setThemeName(themeName, showError = false)`。
    ///
    /// 先按 `themeName == "system"` 切换 auto-sync，再应用主题。**只有成功时**才把名字写入
    /// `current_theme_setting` 缓存；失败时缓存保持原值（全局主题已由 `set_theme` 回退
    /// `system`），因此下一次 `apply_from_settings()` 仍按缓存或 getter 的旧值解析。
    /// `show_error` 控制是否把失败文案交给宿主。
    pub fn set_theme_name(
        &mut self,
        host: &mut dyn ThemeHost,
        theme_name: &str,
        show_error: bool,
    ) -> ThemeResult {
        self.set_auto_sync(host, theme_name == SYSTEM_THEME_NAME);
        let result = {
            let mut host_ref = HostRef::Host(host);
            apply_theme_name(&self.state, &mut host_ref, theme_name, show_error)
        };
        if result.success {
            self.state.borrow_mut().current_theme_setting = Some(theme_name.to_string());
        }
        result
    }

    /// TS: `setThemeSetting(themeSetting)`。
    ///
    /// 先把新设置写进缓存（覆盖 `current_theme_setting`），再走 `apply_from_settings()`。
    /// 因为读设置缓存优先，从这次调用起 `get_theme_setting()` 的返回值不再影响本控制器。
    pub fn set_theme_setting<'a>(
        &'a mut self,
        host: &'a mut dyn ThemeHost,
        theme_setting: &str,
    ) -> Pin<Box<dyn Future<Output = ()> + 'a>> {
        self.state.borrow_mut().current_theme_setting = Some(theme_setting.to_string());
        self.apply_from_settings(host)
    }

    /// TS: `setThemeInstance(themeInstance)`。
    ///
    /// 关闭 auto-sync，装入内存主题，并把 `active_theme_name` 记为 `"<in-memory>"`；此后
    /// 终端颜色/明暗变化触发的 `reapply_for_terminal()` 会直接返回，不会覆盖该实例。
    /// 总是返回成功（`set_theme_instance` 本身没有失败路径）。
    pub fn set_theme_instance(
        &mut self,
        host: &mut dyn ThemeHost,
        theme_instance: std::sync::Arc<Theme>,
    ) -> ThemeResult {
        self.set_auto_sync(host, false);
        set_theme_instance(theme_instance);
        self.state.borrow_mut().active_theme_name = Some("<in-memory>".to_string());
        notify_changed(&self.state, &mut HostRef::Host(host));
        ThemeResult::ok()
    }

    /// TS: `preview(themeSettingOrName)`。
    ///
    /// 只切换**全局**主题用于预览：成功时立即 `invalidate()+requestRender()`，但不更新
    /// 控制器的 `active_theme_name` / `current_theme_setting`（之后
    /// `apply_from_settings()` 会按设置重新应用）。失败时 `set_theme` 已把全局主题回退
    /// `system`，这里不展示错误也不重绘。
    pub fn preview(&mut self, host: &mut dyn ThemeHost, theme_setting_or_name: &str) {
        let theme_name = resolve_theme_setting(Some(theme_setting_or_name), get_terminal_theme())
            .or_else(|| self.state.borrow().active_theme_name.clone());
        let Some(theme_name) = theme_name else {
            return;
        };
        if set_theme(&theme_name, true).success {
            host.invalidate();
            host.request_render();
        }
    }

    /// TS: `disableAutoSync()`。
    ///
    /// 只关闭终端明暗通知（host 的 `set_scheme_notifications(false)`），不注销监听器。
    pub fn disable_auto_sync(&mut self, host: &mut dyn ThemeHost) {
        self.set_auto_sync(host, false);
    }

    /// TS: `dispose()`。
    ///
    /// 关闭通知并退订监听器；可重复调用（第二次没有 id 可退）。不清理全局主题。
    ///
    /// 若不调用：host 仍持有监听器闭包（闭包共享 `ControllerState`）；只要 host 还派发
    /// 明暗上报，闭包就会继续更新全局终端明暗并可能重新应用主题，直到 host 本身被销毁。
    pub fn dispose(&mut self, host: &mut dyn ThemeHost) {
        self.set_auto_sync(host, false);
        let listener = self.state.borrow_mut().scheme_listener.take();
        if let Some(id) = listener {
            host.remove_scheme_listener(id);
        }
    }

    /// TS: `getTerminalTheme()`。
    ///
    /// 读取全局推导值（`theme::get_terminal_theme()`），与控制器缓存的
    /// `terminal_colors` 不是同一份数据：在首次颜色应用之前，全局值可能已由启动路径写入。
    pub fn get_terminal_theme(&self) -> TerminalColorScheme {
        get_terminal_theme()
    }

    /// 注册明暗方案监听器；闭包捕获共享状态而不是 `&mut self`，因此能在 host 回调栈里运行。
    fn bind_terminal_color_scheme_listener(&self, host: &mut dyn ThemeHost) {
        let listener_state = Rc::clone(&self.state);
        let id = host.add_scheme_listener(Box::new(move |terminal_theme| {
            apply_terminal_color_scheme_change(&listener_state, terminal_theme);
        }));
        self.state.borrow_mut().scheme_listener = Some(id);
    }

    fn start_query(&mut self, host: &mut dyn ThemeHost) {
        self.state.borrow_mut().query_requested = false;
        if !host.supports_terminal_color_queries() {
            return;
        }
        let state = Rc::clone(&self.state);
        let revision = state.borrow().color_revision;
        let late = Box::new(move |colors| {
            apply_terminal_colors(&state, &mut HostRef::None, revision, colors);
        });
        let response = host.query_terminal_colors(TERMINAL_QUERY_TIMEOUT_MS, Some(late));
        let replaced = self
            .latest_query
            .replace(PendingColorQuery { revision, response });
        if let Some(previous) = replaced {
            if self.previous_queries.len() == MAX_RETAINED_COLOR_QUERIES - 1 {
                self.previous_queries.pop_front();
            }
            self.previous_queries.push_back(previous);
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            self.poll_latest_query(host);
        }
    }

    fn poll_queued_queries(&mut self, host: &mut dyn ThemeHost) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        self.poll_previous_queries(host);
        self.poll_latest_query(host);
    }

    fn poll_latest_query(&mut self, host: &mut dyn ThemeHost) {
        if let Some(query) = self.latest_query.as_mut()
            && let Poll::Ready(colors) = query.poll()
        {
            let revision = query.revision;
            self.latest_query = None;
            apply_terminal_colors(&self.state, &mut HostRef::Host(host), revision, colors);
        }
    }

    fn poll_previous_queries(&mut self, host: &mut dyn ThemeHost) {
        for _ in 0..self.previous_queries.len() {
            let Some(mut query) = self.previous_queries.pop_front() else {
                break;
            };
            match query.poll() {
                Poll::Ready(colors) => {
                    apply_terminal_colors(
                        &self.state,
                        &mut HostRef::Host(host),
                        query.revision,
                        colors,
                    );
                }
                Poll::Pending => self.previous_queries.push_back(query),
            }
        }
    }

    async fn drive_queued_queries(&mut self, host: &mut dyn ThemeHost) {
        self.poll_previous_queries(host);
        if let Some(query) = self.latest_query.as_mut() {
            let colors = query.response.as_mut().await;
            let revision = query.revision;
            self.latest_query = None;
            apply_terminal_colors(&self.state, &mut HostRef::Host(host), revision, colors);
        }
        self.poll_previous_queries(host);
    }

    /// 切换 auto-sync 并同步 host 的通知开关；值没变时直接返回，不调用 host。
    fn set_auto_sync(&mut self, host: &mut dyn ThemeHost, enabled: bool) {
        if self.state.borrow().auto_sync_enabled == enabled {
            return;
        }
        self.state.borrow_mut().auto_sync_enabled = enabled;
        if host.supports_terminal_color_queries() {
            host.set_scheme_notifications(enabled);
        }
    }
}

// =============================================================================
// kiana-tui adapters
// =============================================================================

// 两个适配实现只做转发，映射关系：
// - query_terminal_colors → TuiBase::query_terminal_colors_with_late_reply（它返回不借用
//   TuiBase 的 'static future，恰好满足 ThemeHost 的存储要求）；
// - invalidate → invalidate_all（TS `ui.invalidate()` 的语义是所有根与 overlay 组件失效）；
// - request_render → request_render(false)（**非强制**：force=true 会先
//   `reset_render_state()` 再请求立即渲染，见 `TuiBase::request_render`；控制器只需要
//   “请求一帧”）。

/// `TuiBase` 的直接适配。
impl ThemeHost for TuiBase {
    fn query_terminal_colors(
        &mut self,
        timeout_ms: u64,
        on_late_reply: Option<Box<dyn FnMut(TerminalColors)>>,
    ) -> Pin<Box<dyn Future<Output = TerminalColors> + 'static>> {
        TuiBase::query_terminal_colors_with_late_reply(self, timeout_ms, on_late_reply)
    }

    fn set_scheme_notifications(&mut self, enabled: bool) {
        TuiBase::set_terminal_color_scheme_notifications(self, enabled);
    }

    fn add_scheme_listener(&mut self, listener: Box<dyn FnMut(TerminalColorScheme)>) -> usize {
        TuiBase::on_terminal_color_scheme_change(self, listener)
    }

    fn remove_scheme_listener(&mut self, id: usize) {
        TuiBase::remove_terminal_color_scheme_listener(self, id);
    }

    fn invalidate(&mut self) {
        TuiBase::invalidate_all(self);
    }

    fn request_render(&mut self) {
        TuiBase::request_render(self, false);
    }

    fn render_requested_handle(&self) -> Option<Rc<std::cell::Cell<bool>>> {
        Some(TuiBase::render_requested_handle(self))
    }
}

/// `TuiMainScreen` 的适配：所有调用转发到内部 `TuiBase`（`base_mut()`/`base()`）。
impl ThemeHost for crate::TuiMainScreen {
    fn query_terminal_colors(
        &mut self,
        timeout_ms: u64,
        on_late_reply: Option<Box<dyn FnMut(TerminalColors)>>,
    ) -> Pin<Box<dyn Future<Output = TerminalColors> + 'static>> {
        self.base_mut()
            .query_terminal_colors_with_late_reply(timeout_ms, on_late_reply)
    }

    fn set_scheme_notifications(&mut self, enabled: bool) {
        self.base_mut()
            .set_terminal_color_scheme_notifications(enabled);
    }

    fn add_scheme_listener(&mut self, listener: Box<dyn FnMut(TerminalColorScheme)>) -> usize {
        self.base_mut().on_terminal_color_scheme_change(listener)
    }

    fn remove_scheme_listener(&mut self, id: usize) {
        self.base_mut().remove_terminal_color_scheme_listener(id);
    }

    fn invalidate(&mut self) {
        self.base_mut().invalidate_all();
    }

    fn request_render(&mut self) {
        self.base_mut().request_render(false);
    }

    fn render_requested_handle(&self) -> Option<Rc<std::cell::Cell<bool>>> {
        Some(self.base().render_requested_handle())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RgbColor;

    #[test]
    fn request_terminal_colors_applies_the_result_and_late_replies() {
        use std::sync::mpsc;

        struct FakeHost {
            late: Option<Box<dyn FnMut(TerminalColors)>>,
        }
        impl ThemeHost for FakeHost {
            fn supports_terminal_color_queries(&self) -> bool {
                true
            }

            fn query_terminal_colors(
                &mut self,
                _timeout_ms: u64,
                on_late_reply: Option<Box<dyn FnMut(TerminalColors)>>,
            ) -> Pin<Box<dyn Future<Output = TerminalColors> + 'static>> {
                self.late = on_late_reply;
                Box::pin(async {
                    TerminalColors {
                        foreground: Some(RgbColor { r: 1, g: 2, b: 3 }),
                        ..TerminalColors::default()
                    }
                })
            }
            fn set_scheme_notifications(&mut self, _enabled: bool) {}
            fn add_scheme_listener(
                &mut self,
                _listener: Box<dyn FnMut(TerminalColorScheme)>,
            ) -> usize {
                1
            }
            fn remove_scheme_listener(&mut self, _id: usize) {}
            fn invalidate(&mut self) {}
            fn request_render(&mut self) {}
        }

        let mut host = FakeHost { late: None };
        let (sender, receiver) = mpsc::channel::<TerminalColors>();
        let future = request_terminal_colors(
            &mut host,
            Box::new(move |colors| {
                let _ = sender.send(colors);
            }),
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(future);
        let applied = receiver.recv().expect("query result applied");
        assert_eq!(applied.foreground, Some(RgbColor { r: 1, g: 2, b: 3 }));

        // 迟到的回复也走同一个 apply。
        let late = host.late.as_mut().expect("late reply handler");
        late(TerminalColors {
            background: Some(RgbColor { r: 9, g: 9, b: 9 }),
            ..TerminalColors::default()
        });
        let applied = receiver.recv().expect("late reply applied");
        assert_eq!(applied.background, Some(RgbColor { r: 9, g: 9, b: 9 }));
    }
}
