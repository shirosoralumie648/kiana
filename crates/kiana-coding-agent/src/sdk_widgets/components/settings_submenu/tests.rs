use super::*;

fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| kiana_tui::theme::init_theme(Some("dark"), false));
}

fn item(value: &str, label: &str) -> SelectItem {
    SelectItem::with_label(value, label)
}

#[test]
fn select_submenu_preselects_but_filter_resets_to_first() {
    init();
    let selected = Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = Rc::clone(&selected);
    let submenu = SelectSubmenu::with_callbacks(
        "Pick",
        "Description",
        vec![item("a", "Alpha"), item("b", "Beta")],
        "b",
        Rc::new(move |value| sink.borrow_mut().push(value.to_string())),
        Rc::new(|| {}),
        None,
        SelectSubmenuOptions {
            searchable: Some(true),
            ..Default::default()
        },
    );
    assert_eq!(submenu.selected_index(), 1);
    assert_eq!(submenu.search_value(), "");
}

#[test]
fn select_submenu_searchable_filter_resets_selection_and_reports_value() {
    init();
    let selected = Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = Rc::clone(&selected);
    let mut submenu = SelectSubmenu::with_callbacks(
        "Pick",
        "Description",
        vec![item("alpha", "Alpha"), item("beta", "Beta")],
        "beta",
        Rc::new(move |value| sink.borrow_mut().push(value.to_string())),
        Rc::new(|| {}),
        None,
        SelectSubmenuOptions {
            searchable: Some(true),
            ..Default::default()
        },
    );
    assert_eq!(submenu.selected_index(), 1);
    submenu.handle_input("b");
    submenu.handle_input("e");
    // 过滤后 preselect 传空串 → 选中回到第一项（beta 是唯一命中项）。
    assert_eq!(submenu.selected_index(), 0);
    assert_eq!(submenu.search_value(), "be");
    submenu.handle_input("\r");
    assert_eq!(*selected.borrow(), vec!["beta".to_string()]);
}

#[test]
fn select_submenu_retains_translated_empty_message_after_filtering() {
    init();
    let translator =
        kiana_selectors::render_core::i18n::LocaleLoader::new("", "").load_translator("zh");
    let mut submenu = SelectSubmenu::with_callbacks(
        "Pick",
        "",
        vec![item("alpha", "Alpha")],
        "alpha",
        Rc::new(|_| {}),
        Rc::new(|| {}),
        None,
        SelectSubmenuOptions {
            searchable: Some(true),
            ..Default::default()
        },
    )
    .with_translated_hint(&translator);

    submenu.handle_input("z");
    let rendered = submenu.render(80).join("\n");
    assert!(rendered.contains("没有匹配的选项"), "{rendered}");
}

#[test]
fn stepped_submenu_prepends_step_label_to_description() {
    init();
    let steps = vec![
        SteppedSubmenuStep::new(
            "one",
            "First title",
            "First description",
            Rc::new(|_| vec![item("x", "X")]),
        ),
        SteppedSubmenuStep::new(
            "two",
            "Second title",
            "Second description",
            Rc::new(|_| vec![item("y", "Y")]),
        ),
    ];
    let mut submenu = SteppedSubmenu::new(
        steps,
        Rc::new(|_| {}),
        Rc::new(|| {}),
        SteppedSubmenuOptions::default(),
    );
    let rendered = submenu.render(80).join("\n");
    assert!(rendered.contains("First title"));
    assert!(rendered.contains("Step 1/2 \u{b7} First description"));
    submenu.handle_input("\r");
    let rendered = submenu.render(80).join("\n");
    assert!(rendered.contains("Second title"));
    assert!(rendered.contains("Step 2/2 \u{b7} Second description"));
}

#[test]
fn stepped_submenu_completes_and_cancels_without_loop() {
    init();
    let completed = Rc::new(RefCell::new(Vec::<IndexMap<String, String>>::new()));
    let cancelled = Rc::new(RefCell::new(0usize));
    let completed_sink = Rc::clone(&completed);
    let cancelled_sink = Rc::clone(&cancelled);
    let steps = vec![SteppedSubmenuStep::new(
        "k",
        "T",
        "D",
        Rc::new(|_| vec![item("v", "V")]),
    )];
    let mut submenu = SteppedSubmenu::new(
        steps,
        Rc::new(move |context| completed_sink.borrow_mut().push(context.clone())),
        Rc::new(move || *cancelled_sink.borrow_mut() += 1),
        SteppedSubmenuOptions::default(),
    );
    submenu.handle_input("\r");
    assert_eq!(completed.borrow().len(), 1);
    assert_eq!(
        completed.borrow()[0].get("k").map(String::as_str),
        Some("v")
    );
    // 非 loop：完成最后一步后**还会**调用 onCancel（TS 的实际行为）。
    assert_eq!(*cancelled.borrow(), 1);
}

#[test]
fn stepped_submenu_loop_clears_context_and_returns_to_first_step() {
    init();
    let completed = Rc::new(RefCell::new(Vec::<IndexMap<String, String>>::new()));
    let completed_sink = Rc::clone(&completed);
    let cancelled = Rc::new(RefCell::new(0usize));
    let cancelled_sink = Rc::clone(&cancelled);
    let steps = vec![SteppedSubmenuStep::new(
        "k",
        "T",
        "D",
        Rc::new(|_| vec![item("v", "V")]),
    )];
    let mut submenu = SteppedSubmenu::new(
        steps,
        Rc::new(move |context| completed_sink.borrow_mut().push(context.clone())),
        Rc::new(move || *cancelled_sink.borrow_mut() += 1),
        SteppedSubmenuOptions {
            looping: true,
            ..Default::default()
        },
    );
    submenu.handle_input("\r");
    assert_eq!(completed.borrow().len(), 1);
    assert_eq!(*cancelled.borrow(), 0);
    assert!(submenu.context().is_empty());
}

#[test]
fn stepped_submenu_escape_goes_back_one_step() {
    init();
    let steps = vec![
        SteppedSubmenuStep::new("a", "A", "DA", Rc::new(|_| vec![item("a1", "A1")])),
        SteppedSubmenuStep::new("b", "B", "DB", Rc::new(|_| vec![item("b1", "B1")])),
    ];
    let mut submenu = SteppedSubmenu::new(
        steps,
        Rc::new(|_| {}),
        Rc::new(|| {}),
        SteppedSubmenuOptions::default(),
    );
    submenu.handle_input("\r");
    assert!(submenu.render(80).join("\n").contains("Step 2/2"));
    submenu.handle_input("\x1b");
    assert!(submenu.render(80).join("\n").contains("Step 1/2"));
    // Esc 只删除**当前步**的键：第 0 步已经写入的 "a" 保留。
    assert_eq!(submenu.context().get("a").map(String::as_str), Some("a1"));
    assert!(!submenu.context().contains_key("b"));
}
