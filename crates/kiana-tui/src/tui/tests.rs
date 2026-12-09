use super::*;
use crate::terminal_colors::{RgbColor, TerminalColors};

struct Fixed(Vec<String>);

impl Component for Fixed {
    fn render(&mut self, _width: usize) -> Vec<String> {
        self.0.clone()
    }
}

#[test]
fn zero_sized_component_types_have_distinct_keys() {
    struct Empty<const N: usize>;
    impl<const N: usize> Component for Empty<N> {
        fn render(&mut self, _: usize) -> Vec<String> {
            vec![]
        }
    }
    let first = Box::new(Empty::<1>);
    let second = Box::new(Empty::<2>);
    let a = component_key(&*first);
    let b = component_key(&*second);
    assert_eq!(a.0, b.0);
    assert_ne!(a, b);
}

#[test]
fn container_stacks_children_and_routes_mouse_by_height() {
    let mut container = Container::new();
    container.add_child(Box::new(Fixed(vec!["a".into(), "b".into()])));
    container.add_child(Box::new(Fixed(vec!["c".into()])));
    assert_eq!(container.render(10), vec!["a", "b", "c"]);
    // 缓存项是稳定的子项 id（1、2），不是下标；见 `Container` 的文档。
    assert_eq!(
        container.mouse_layout.as_ref().unwrap().1,
        vec![(1, 2), (2, 1)]
    );
}

#[test]
fn size_value_percent_floors() {
    assert_eq!(SizeValue::Percent(50.0).resolve(7.0), 3.0);
    assert_eq!(SizeValue::Absolute(4.0).resolve(7.0), 4.0);
}

// ------------------------------------------------------------------
// 回归测试：见各测试的注释（对应 review 报告里 tui.rs 的偏差项）。
// ------------------------------------------------------------------

/// 只够驱动 `TuiBase` 的终端桩：记录写入，固定尺寸，Kitty 协议始终激活。
struct StubTerminal {
    columns: usize,
    rows: usize,
    output: Rc<RefCell<String>>,
    stdin: Rc<RefCell<Option<crate::stdin::StdinBuffer>>>,
}

impl StubTerminal {
    fn new(columns: usize, rows: usize) -> Self {
        StubTerminal {
            columns,
            rows,
            output: Rc::new(RefCell::new(String::new())),
            stdin: Rc::default(),
        }
    }
}

impl Terminal for StubTerminal {
    fn start(&mut self, _on_input: Box<dyn FnMut(&str)>, _on_resize: Box<dyn FnMut()>) {
        self.stdin
            .replace(Some(crate::stdin::StdinBuffer::default()));
    }
    fn stop(&mut self) {}
    fn drain_input(
        &mut self,
        _max_ms: u64,
        _idle_ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'static>> {
        Box::pin(async {})
    }
    fn write(&mut self, data: &str) {
        self.output.borrow_mut().push_str(data);
    }
    fn columns(&self) -> usize {
        self.columns
    }
    fn rows(&self) -> usize {
        self.rows
    }
    fn kitty_protocol_active(&self) -> bool {
        true
    }
    fn move_by(&mut self, _lines: isize) {}
    fn hide_cursor(&mut self) {}
    fn show_cursor(&mut self) {}
    fn clear_line(&mut self) {}
    fn clear_from_cursor(&mut self) {}
    fn clear_screen(&mut self) {}
    fn set_title(&mut self, _title: &str) {}
    fn set_progress(&mut self, _active: bool) {}
    fn set_program_status(&mut self, _status: &crate::terminal_colors::ProgramStatus) {}
}

#[test]
fn idle_renderer_schedules_a_wakeup_for_bracketed_paste_recovery() {
    use std::time::{Duration, Instant};

    let terminal = StubTerminal::new(80, 24);
    let stdin = Rc::clone(&terminal.stdin);
    let mut base = TuiBase::new(Box::new(terminal), None, None);
    base.start();
    base.begin_render_now(false);
    assert_eq!(base.render_decision(), RenderDecision::Idle);

    let mut stdin = stdin.borrow_mut();
    let stdin = stdin.as_mut().unwrap();
    let now = Instant::now();
    assert!(stdin.process_str_at(now, "\x1b[200~内容").is_empty());
    let RenderDecision::Wait(delay) = base.render_decision() else {
        panic!("an incomplete paste must wake an idle renderer");
    };
    assert!((0.0..=2000.0).contains(&delay));
    assert_eq!(
        stdin.poll_timeout(now + Duration::from_secs(2)),
        [crate::stdin::StdinEvent::Paste("内容".into())]
    );
    assert_eq!(base.render_decision(), RenderDecision::Idle);
}

#[test]
fn shared_rendering_applies_color_policy_and_accessible_cursor() {
    let mut base = TuiBase::new(Box::new(StubTerminal::new(10, 2)), Some(false), None);
    base.render_color_mode = crate::accessibility::RenderColorMode::Monochrome;
    base.prefer_hardware_cursor = true;
    let line = format!("\x1b[31;1m{CURSOR_MARKER}{FAKE_CURSOR_START}中{FAKE_CURSOR_END}");
    let mut lines = base.resolve_fake_cursors(vec![line]);
    assert_eq!(base.extract_cursor_position(&mut lines, 2), Some((0, 0)));
    assert_eq!(
        base.apply_line_resets(lines),
        [format!("\x1b[1m中{SEGMENT_RESET}")]
    );
    assert!(base.get_show_hardware_cursor());
}

/// `focused` 标志的共享句柄。
type FocusFlag = Rc<std::cell::Cell<bool>>;
/// 输入记录（`handle_input` 收到的原始数据）。
type InputLog = Rc<RefCell<Vec<String>>>;

/// 可聚焦的探针：渲染一行、记录输入、鼠标按下即请求焦点。
struct FocusProbe {
    focused: FocusFlag,
    inputs: InputLog,
}

impl FocusProbe {
    fn new() -> (Self, FocusFlag, InputLog) {
        let focused = Rc::new(std::cell::Cell::new(false));
        let inputs = Rc::new(RefCell::new(Vec::new()));
        (
            FocusProbe {
                focused: Rc::clone(&focused),
                inputs: Rc::clone(&inputs),
            },
            focused,
            inputs,
        )
    }
}

impl Component for FocusProbe {
    fn render(&mut self, _width: usize) -> Vec<String> {
        vec!["probe".to_string()]
    }
    fn handle_input(&mut self, data: &str) {
        self.inputs.borrow_mut().push(data.to_string());
    }
    fn handle_mouse(&mut self, _event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        Some(TuiMouseEventResult {
            focus: Some(true),
            ..TuiMouseEventResult::default()
        })
    }
    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

impl Focusable for FocusProbe {
    fn focused(&self) -> bool {
        self.focused.get()
    }
    fn set_focused(&mut self, focused: bool) {
        self.focused.set(focused);
    }
}

/// 模拟 components 单元的 `Stack`/`ScrollView`：包装一个 [`Container`]，用
/// [`Component::container_children`] 暴露它的子项（TS 里它们 `extends Container`）。
struct ContainerWrapper {
    container: Container,
}

impl Component for ContainerWrapper {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.container.render(width)
    }
    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        self.container.handle_mouse(event)
    }
    fn handles_input(&self) -> bool {
        // TS 的 Stack/ScrollView 没有 `handleInput`。
        false
    }
    fn container_children(&self) -> Option<&[Box<dyn Component>]> {
        Some(&self.container.children)
    }
    fn container_children_mut(&mut self) -> Option<&mut Vec<Box<dyn Component>>> {
        Some(&mut self.container.children)
    }
}

fn press_at(y: isize) -> TuiMouseEvent {
    TuiMouseEvent {
        event_type: TuiMouseEventType::Press,
        button: TuiMouseButton::Left,
        x: 0,
        y,
        screen_x: 0,
        screen_y: y,
        width: 10,
        height: 5,
        shift: false,
        alt: false,
        ctrl: false,
        wheel_delta: None,
        click_count: None,
    }
}

/// Review 报告（critical）：TS 的 `Container` 没有 `handleInput`，`Container.handleMouse`
/// 返回的结果里 `focusTarget` 是**命中的子控件**（`tui.ts:383-403`），`applyMouseDispatchResult`
/// 用 `result.target.component` 聚焦它。此前 Rust 的 `Container::handles_input` 继承了默认
/// `true`，把焦点收给了容器本身（其 `handle_input` 是空实现，按键被吞掉）。
#[test]
fn container_mouse_focus_goes_to_the_hit_child_not_the_container() {
    let (probe, focused, inputs) = FocusProbe::new();
    let mut container = Container::new();
    container.add_child(Box::new(probe));
    let child_address =
        container.children[0].as_ref() as *const dyn Component as *const () as usize;
    assert!(
        !container.handles_input(),
        "TS 的 Container 没有 handleInput"
    );

    let result = container.handle_mouse(&press_at(0)).expect("命中子控件");
    assert_eq!(result.focus, Some(true));
    assert_eq!(
        result.focus_target,
        Some(MouseFocusTarget::Address(child_address)),
        "focusTarget 必须是命中的子控件，而不是 Container"
    );

    let mut base = TuiBase::new(Box::new(StubTerminal::new(80, 24)), None, None);
    base.add_child(Box::new(container));
    // 备用屏渲染器传的 fallback 是分发起点（Container 本身）；真正的目标来自结果里的地址。
    let changed = base.apply_mouse_focus_result(&result, FocusTarget::Component { index: 0 });
    assert!(changed);
    assert_eq!(
        base.focused_component(),
        Some(FocusTarget::Path {
            path: FocusPath::new(&[0, 0]).expect("非空路径")
        })
    );
    assert!(focused.get(), "子控件应拿到 focused 标志");
    base.handle_terminal_input("x");
    assert_eq!(
        *inputs.borrow(),
        vec!["x".to_string()],
        "按键必须到达子控件"
    );
}

/// Review 报告（major）：TS 的 row/col 百分比先除后乘
/// （`margin + Math.floor(maxRow * (parseFloat(p) / 100))`，`tui.ts:1272-1275`），
/// 与 `parseSizeValue` 的"先乘后除"不同。`50 * 0.58` 在 JS 里是 28.999999999999996。
#[test]
fn overlay_percent_position_divides_before_multiplying_like_js() {
    let options = OverlayOptions {
        row: Some(SizeValue::Percent(58.0)),
        ..OverlayOptions::default()
    };
    let layout = resolve_overlay_layout(Some(&options), 1, 100, 51);
    assert_eq!(layout.row, 28.0, "Math.floor(50 * (58 / 100)) === 28");

    let options = OverlayOptions {
        width: Some(SizeValue::Absolute(1.0)),
        col: Some(SizeValue::Percent(29.0)),
        ..OverlayOptions::default()
    };
    let layout = resolve_overlay_layout(Some(&options), 1, 101, 40);
    assert_eq!(layout.col, 28.0, "Math.floor(100 * (29 / 100)) === 28");

    // `parseSizeValue` 仍然是先乘后除：91 * 70 / 100 === 63.7 → 63。
    let options = OverlayOptions {
        max_height: Some(SizeValue::Percent(70.0)),
        ..OverlayOptions::default()
    };
    let layout = resolve_overlay_layout(Some(&options), 1, 100, 91);
    assert_eq!(layout.max_height, Some(63.0));
}

/// Review 报告（major）：TS 里 `TuiBase`/`Stack`/`ScrollView` 都继承 `Container`，
/// 所以 `setLayoutRoot(new VStack([...editor...]))` 之后 `setFocus(editor)` 仍能收到按键
/// （`test/tui-alt-screen.test.ts:780-810`）。Rust 之前既不能表达布局根内的目标，也不能
/// 穿过 `Stack`/`ScrollView`（不是具体 `Container`）。
#[test]
fn focus_reaches_components_inside_the_layout_root_through_wrappers() {
    let (probe, focused, inputs) = FocusProbe::new();
    let mut wrapper = ContainerWrapper {
        container: Container::new(),
    };
    wrapper.container.add_child(Box::new(probe));

    let mut base = TuiBase::new(Box::new(StubTerminal::new(80, 24)), None, None);
    base.set_layout_root(Some(Box::new(wrapper)));
    let target = FocusTarget::LayoutRoot {
        path: FocusPath::new(&[0]).expect("非空路径"),
    };
    base.set_focus(Some(target));
    assert_eq!(base.focused_component(), Some(target));
    assert!(focused.get(), "布局根内的组件应拿到 focused 标志");

    base.handle_terminal_input("x");
    assert_eq!(
        *inputs.borrow(),
        vec!["x".to_string()],
        "按键必须到达布局根内的组件"
    );

    // 地址 → 目标的解析（鼠标分发用）也要能回到 LayoutRoot 路径。
    let address = base
        .layout_root
        .as_ref()
        .expect("已设置布局根")
        .container_children()
        .expect("包装器暴露子项")[0]
        .as_ref() as *const dyn Component as *const () as usize;
    assert_eq!(base.focus_target_of_address(address), Some(target));

    // 布局根本身（空路径）也可以聚焦。
    let root_target = FocusTarget::LayoutRoot {
        path: FocusPath::root(),
    };
    base.set_focus(Some(root_target));
    assert_eq!(base.focused_component(), Some(root_target));
}

/// Review 报告（minor）：TS 的 overlay handle 直接调用 `setFocus`，组件的 `focused` 属性
/// 在 `hide()`/`unfocus()`/`setHidden(false)` 返回时已经是新值；Rust 的 handle 只写共享
/// 状态，必须在下一次宿主入口（输入/渲染）刷新标志。这里验证渲染与输入入口都会刷新。
#[test]
fn render_and_input_entries_flush_focus_flags_from_overlay_handles() {
    let (probe, focused, inputs) = FocusProbe::new();
    let mut base = TuiBase::new(Box::new(StubTerminal::new(80, 24)), None, None);
    base.add_child(Box::new(probe));
    base.set_focus(Some(FocusTarget::Component { index: 0 }));
    assert!(focused.get());

    let (overlay_probe, overlay_focused, _) = FocusProbe::new();
    let mut handle = base.show_overlay(Box::new(overlay_probe), OverlayOptions::default());
    assert!(overlay_focused.get(), "捕获型 overlay 获得焦点");
    assert!(!focused.get(), "基础组件失去焦点");

    handle.hide();
    // hide() 恢复焦点到基础组件；渲染入口必须把标志同步过来（TS 里 hide() 内同步完成）。
    base.composite_overlays(Vec::new(), 80, 24);
    assert!(focused.get(), "渲染入口应刷新恢复后的 focused 标志");

    let (overlay_probe, overlay_focused, _) = FocusProbe::new();
    let mut handle = base.show_overlay(Box::new(overlay_probe), OverlayOptions::default());
    assert!(overlay_focused.get());
    handle.hide();
    base.handle_terminal_input("y");
    assert!(focused.get(), "输入入口应刷新恢复后的 focused 标志");
    assert_eq!(*inputs.borrow(), vec!["y".to_string()]);
}

/// Review 报告（minor）：TS 的 `setTimeout` 在 `queryTerminalColors` 调用时就创建，
/// 超时从**调用**时刻算起；此前 Rust 的 `tokio::time::timeout` 在 future 第一次被 poll
/// 时才启动，晚 await 会把截止后才到达的回复当成正常结果。
#[tokio::test]
async fn color_query_timeout_counts_from_the_call_not_from_the_await() {
    let mut base = TuiBase::new(Box::new(StubTerminal::new(80, 24)), None, None);
    let late: Rc<RefCell<Vec<TerminalColors>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&late);
    let query = base.query_terminal_colors_with_late_reply(
        20,
        Some(Box::new(move |colors| sink.borrow_mut().push(colors))),
    );

    // 截止时刻之后才到达回复，而且此前从未 poll 过 future。
    std::thread::sleep(std::time::Duration::from_millis(60));
    base.handle_terminal_input("\x1b]11;#ffffff\x07");

    // TS 的 promise 在 20ms 时已用**空**结果 resolve；白色是"迟到回复"。
    assert_eq!(query.await, TerminalColors::default());

    base.handle_terminal_input("\x1b[?62;22c");
    assert_eq!(
        *late.borrow(),
        vec![TerminalColors {
            foreground: None,
            background: Some(RgbColor {
                r: 255,
                g: 255,
                b: 255
            }),
            palette: None,
        }],
        "迟到回复应在 DA1 时交给 onLateReply"
    );
}

/// 同一修复的边界：截止后先到一条颜色回复（同步补做 TS 计时器回调、记下截止时刻快照），
/// 随后 DA1 把查询项移出队列，**之后**才 await —— TS 的 promise 在截止时刻已经以截止前
/// 的部分结果 resolve，不受查询项被移出的影响。
#[tokio::test]
async fn timed_out_color_query_keeps_its_deadline_snapshot_after_da1_removes_it() {
    let mut base = TuiBase::new(Box::new(StubTerminal::new(80, 24)), None, None);
    let query = base.query_terminal_colors_with_late_reply(20, None);

    // 截止前收到背景色（黑色）。
    base.handle_terminal_input("\x1b]11;#000000\x07");
    std::thread::sleep(std::time::Duration::from_millis(60));
    // 截止后的迟到回复（不记录），DA1 紧接着移出查询项。
    base.handle_terminal_input("\x1b]10;#ffffff\x07");
    base.handle_terminal_input("\x1b[?62;22c");

    assert_eq!(
        query.await,
        TerminalColors {
            foreground: None,
            background: Some(RgbColor { r: 0, g: 0, b: 0 }),
            palette: None,
        },
        "promise 必须以截止时刻（而非 DA1 时）的部分结果 resolve"
    );
}
