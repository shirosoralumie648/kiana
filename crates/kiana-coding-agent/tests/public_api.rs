//! Compile-time tests for standalone SDK widgets and their re-exports.

#![allow(clippy::let_underscore_untyped)]

use std::any::type_name;
use std::any::type_name_of_val;

// ---------------------------------------------------------------------------
// components/index.ts barrel 中的类型
// ---------------------------------------------------------------------------

#[test]
fn component_barrel_types_resolve_from_crate_root() {
    // 消息组件。
    let _: Option<kiana_coding_agent::sdk_widgets::AssistantMessageComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::BashExecutionComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::BranchSummaryMessageComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::CompactionSummaryMessageComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::CustomMessageComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::SkillInvocationMessageComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::UserMessageComponent> = None;

    // 选择器 / 面板。
    let _: Option<kiana_coding_agent::sdk_widgets::CustomEditor> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::CustomEditorOptions> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ExtensionEditorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ExtensionInputComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ExtensionSelectorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::FirstTimeSetupComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::FirstTimeSetupOptions> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::FirstTimeSetupResult> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::LoginDialogComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ModelSelectorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::OAuthSelectorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ScopedModelsSelectorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ModelsCallbacks> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ModelsConfig> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::SessionSelectorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ShowImagesSelectorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ThemeSelectorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ThinkingSelectorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ToolExecutionComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ToolExecutionOptions> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::TrustSelectorComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::UserMessageSelectorComponent> = None;

    // kiana-tui::ui_kit 的共用渲染小件（TS 文件在 components/ 下）。
    let _: Option<kiana_coding_agent::sdk_widgets::BorderedLoader> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::DynamicBorder> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::RenderDiffOptions> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::VisualTruncateResult> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::CountdownTimer> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ThemedText> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::VisualLinePreview> = None;

    // 基础设施 / 非 barrel 的公开件（§2.1 要求可访问，Rust 侧以 pub 暴露）。
    let _: Option<kiana_coding_agent::sdk_widgets::FooterComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::CustomEntryComponent> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::SelectSubmenu> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::SteppedSubmenu> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::AuthSelectorProvider> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::RadiusOption> = None;

    // StatusIndicator 层级。
    let _: Option<kiana_coding_agent::sdk_widgets::BaseStatusIndicator> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::WorkingStatusIndicator> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::RetryStatusIndicator> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::CompactionStatusIndicator> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::BranchSummaryStatusIndicator> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::IdleStatus> = None;
    // trait 不能放进 `Option<T>`（`?Sized`），用 trait object 引用即可。
    let _: Option<&dyn kiana_coding_agent::sdk_widgets::StatusIndicator> = None;

    // 会话搜索。
    let _: Option<kiana_coding_agent::sdk_widgets::SortMode> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::NameFilter> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::ParsedSearchQuery> = None;
    let _: Option<kiana_coding_agent::sdk_widgets::MatchResult> = None;
}

// ---------------------------------------------------------------------------
// 函数再导出（逐个按值引用，不做任何求值）
// ---------------------------------------------------------------------------

#[test]
fn exported_functions_resolve_from_crate_root() {
    // components/index.ts barrel 的函数。
    let _ = kiana_coding_agent::sdk_widgets::render_diff;
    let _ = kiana_coding_agent::sdk_widgets::key_hint;
    let _ = kiana_coding_agent::sdk_widgets::key_text;
    let _ = kiana_coding_agent::sdk_widgets::raw_key_hint;
    let _ = kiana_coding_agent::sdk_widgets::truncate_to_visual_lines;

    // kiana-logo / mermaid / markdown-transform。
    let _ = kiana_coding_agent::sdk_widgets::kiana_logo_lines;
    let _ = kiana_coding_agent::sdk_widgets::kiana_wordmark;
    let _ = kiana_coding_agent::sdk_widgets::supports_kiana_logo;
    let _ = kiana_coding_agent::sdk_widgets::create_mermaid_markdown_transformer;
    let _ = kiana_coding_agent::sdk_widgets::create_markdown_transform;

    // 选择器辅助函数。
    let _ = kiana_coding_agent::sdk_widgets::format_auth_selector_provider_type;
    let _ = kiana_coding_agent::sdk_widgets::format_auth_selector_provider_status;
    let _ = kiana_coding_agent::sdk_widgets::format_tokens;
    let _ = kiana_coding_agent::sdk_widgets::format_cwd_for_footer;

    // 会话搜索。
    let _ = kiana_coding_agent::sdk_widgets::parse_search_query;
    let _ = kiana_coding_agent::sdk_widgets::match_session;
    let _ = kiana_coding_agent::sdk_widgets::filter_and_sort_sessions;
    let _ = kiana_coding_agent::sdk_widgets::has_session_name;
}

#[tokio::test(start_paused = true)]
async fn local_timer_dispatches_from_the_interactive_task_set() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use kiana_coding_agent::sdk_widgets::components::local_timer::LocalTimer;
    use kiana_tui::tui::Timer;

    tokio::task::LocalSet::new()
        .run_until(async {
            let running = Rc::new(Cell::new(true));
            let mut timer = LocalTimer::new(Rc::clone(&running));
            let (sent, received) = tokio::sync::oneshot::channel();
            timer.set(1, Box::new(move || sent.send(()).expect("timer receiver")));
            tokio::time::timeout(Duration::from_secs(1), received)
                .await
                .expect("timer elapsed")
                .expect("timer callback delivered");
            assert!(running.get());
        })
        .await;
}

/// `create_login_menu_selector` 带 `impl FnMut` 参数，不能直接按 fn item 引用；
/// 用一个全具体类型的包装函数做同样的类型检查（包装函数不被调用）。
#[test]
fn create_login_menu_selector_signature_is_public() {
    fn wrapper<F, G>(
        request_render: kiana_tui::components::loader::RequestRenderCallback,
        title: &str,
        options: Vec<String>,
        radius_option: kiana_coding_agent::sdk_widgets::RadiusOption,
        on_select: F,
        on_cancel: G,
    ) -> kiana_coding_agent::sdk_widgets::components::radius_login_selector::RadiusLoginMenuComponent
    where
        F: FnMut(&str) + 'static,
        G: FnMut() + 'static,
    {
        kiana_coding_agent::sdk_widgets::create_login_menu_selector(
            request_render,
            title,
            options,
            radius_option,
            on_select,
            on_cancel,
        )
    }

    // 只实例化（不调用）：证明参数/返回类型与公开签名一致。
    let _ = wrapper::<fn(&str), fn()>;
}

// ---------------------------------------------------------------------------
// 同一性：barrel / crate 根 / 子模块指向同一个定义
// ---------------------------------------------------------------------------

#[test]
fn crate_root_reexports_are_the_same_items_as_the_submodules() {
    // components/index.ts 的成员。
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::components::index::AssistantMessageComponent>(),
        type_name::<kiana_coding_agent::sdk_widgets::components::assistant_message::AssistantMessageComponent>()
    );
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::components::index::CustomEditorOptions>(),
        type_name::<kiana_coding_agent::sdk_widgets::components::custom_editor::CustomEditorOptions>(
        )
    );
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::FirstTimeSetupResult>(),
        type_name::<
            kiana_coding_agent::sdk_widgets::components::first_time_setup::FirstTimeSetupResult,
        >()
    );
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::ToolExecutionOptions>(),
        type_name::<
            kiana_coding_agent::sdk_widgets::components::tool_execution::ToolExecutionOptions,
        >()
    );

    // kiana-tui::ui_kit 的 9 个共用小件：再导出即 kiana-tui::ui_kit 里的定义。
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::BorderedLoader>(),
        type_name::<kiana_tui::ui_kit::bordered_loader::BorderedLoader>()
    );
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::DynamicBorder>(),
        type_name::<kiana_tui::ui_kit::dynamic_border::DynamicBorder>()
    );
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::RenderDiffOptions>(),
        type_name::<kiana_tui::ui_kit::diff::RenderDiffOptions>()
    );
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::VisualTruncateResult>(),
        type_name::<kiana_tui::ui_kit::visual_truncate::VisualTruncateResult>()
    );
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::CountdownTimer>(),
        type_name::<kiana_tui::ui_kit::countdown_timer::CountdownTimer>()
    );
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::ThemedText>(),
        type_name::<kiana_tui::ui_kit::themed_text::ThemedText>()
    );
    assert_eq!(
        type_name::<kiana_coding_agent::sdk_widgets::VisualLinePreview>(),
        type_name::<kiana_tui::ui_kit::visual_truncate::VisualLinePreview>()
    );

    // 函数：根、barrel、源模块是同一个 fn item。
    assert_eq!(
        type_name_of_val(&kiana_coding_agent::sdk_widgets::render_diff),
        type_name_of_val(&kiana_tui::ui_kit::diff::render_diff)
    );
    assert_eq!(
        type_name_of_val(&kiana_coding_agent::sdk_widgets::components::index::key_hint),
        type_name_of_val(&kiana_tui::ui_kit::keybinding_hints::key_hint)
    );
    assert_eq!(
        type_name_of_val(&kiana_coding_agent::sdk_widgets::key_text),
        type_name_of_val(&kiana_tui::ui_kit::keybinding_hints::key_text)
    );
    assert_eq!(
        type_name_of_val(&kiana_coding_agent::sdk_widgets::raw_key_hint),
        type_name_of_val(&kiana_tui::ui_kit::keybinding_hints::raw_key_hint)
    );
    assert_eq!(
        type_name_of_val(&kiana_coding_agent::sdk_widgets::truncate_to_visual_lines),
        type_name_of_val(&kiana_tui::ui_kit::visual_truncate::truncate_to_visual_lines)
    );
    assert_eq!(
        type_name_of_val(&kiana_coding_agent::sdk_widgets::format_tokens),
        type_name_of_val(&kiana_coding_agent::sdk_widgets::components::footer::format_tokens)
    );
    assert_eq!(
        type_name_of_val(&kiana_coding_agent::sdk_widgets::parse_search_query),
        type_name_of_val(
            &kiana_coding_agent::sdk_widgets::components::session_selector_search::parse_search_query
        )
    );
}
