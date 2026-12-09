//! 交互界面初始化、启动检查及按键绑定重载。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kiana_core::changelog::{
    get_changelog_path, get_new_entries, normalize_changelog_links, parse_changelog,
};
use kiana_core::config::{VERSION, get_agent_dir};
use kiana_core::tools_manager::{ToolStatus, ensure_tool};
use kiana_resources::package::{DefaultPackageManager, PackageManagerOptions};
use kiana_session::agent_session::ScopedModel;
use kiana_tui::components::spacer::Spacer;
use kiana_tui::components::text_component::Text;
use kiana_tui::set_keybindings;
use kiana_tui::theme::theme_tokens::ThemeColor;
use kiana_tui::ui_kit::keybinding_hints::{KeyTextFormatOptions, format_key_text};

use crate::chat_viewport::{ChatViewportOptions, create_chat_viewport};
use crate::install_telemetry::spawn_report_install;
use crate::tui_renderer::SharedComponentProxy;

use super::{
    BuiltInHeader, HEADER_ACCENT_WIDTHS, HeaderComponent, InteractiveMode, env_is_truthy, fg,
    reduced_motion, shared, thinking_level_literal,
};

/// 重绘请求（`onThemeChange` / `onBranchChange` 回调跨线程投递到 UI 线程）。
#[derive(Debug, Clone, Copy)]
enum RepaintRequest {
    Theme,
    Branch,
}

impl InteractiveMode {
    /// `init()`（spec §2.50.3 的 16 步，顺序敏感）。
    ///
    /// 幂等：`is_initialized` 为真时立即返回。该标志在 `ui.start()` 之后、扩展初始化与
    /// 初始消息渲染之前置 `true`，因此“已初始化”并不表示启动流程已全部完成。
    pub async fn init(&mut self) {
        if self.inner.borrow().is_initialized {
            return;
        }

        // 1. 信号处理器 + changelog
        self.register_signal_handlers();
        let changelog = self.get_changelog_for_display();
        self.inner.borrow_mut().changelog_markdown = changelog;
        spawn_report_install(&self.settings_manager(), VERSION);

        // Show the model scope on the terminal used by the model picker.
        let scoped_models: Vec<ScopedModel> = self.session().scoped_models();
        self.write_model_scope(&scoped_models);

        // 3. widgets + chat viewport + mount
        self.mount_startup_viewport();

        // 4. 启动期编辑器回调（只处理中断、退出与提交反馈）
        self.bind_startup_editor();

        // 5. 启动 UI
        self.inner.borrow_mut().ui.start();
        self.inner.borrow_mut().is_initialized = true;
        // 注意：`report()` 内部经 getter 读渲染器/会话名，但这些 getter 不再借
        // `self.inner`（见构造器），因此这里与 TS 一样可以在任意调用栈里上报。
        self.inner.borrow_mut().program_status.report();
        self.ensure_png_transcoder();

        // 6. 主题（header / 启动提示把颜色烘进文本，等待终端配色）
        self.apply_theme_from_settings();
        self.wait_for_terminal_colors().await;

        // 7. Header
        self.mount_startup_header();

        // 8. fd / rg（挂载 TUI 之后安装，避免慢下载看起来像启动卡死）
        self.install_managed_tools().await;

        // 9. 托管工具安装完成后才启用真正的按键处理
        self.setup_key_handlers();
        self.bind_cockpit_shortcuts();
        self.setup_editor_submit_handler();
        for diagnostic in self
            .settings_manager()
            .get_paste_settings_with_diagnostics()
            .1
        {
            self.show_warning(&diagnostic.message);
        }
        self.inner.borrow().composer_ready.set(true);
        self.inner.borrow_mut().ui.request_render(false);

        // 10. 先初始化扩展（loaded resources 显示在消息之前）
        self.rebind_current_session(false).await;

        // 11. 初始消息在 loaded resources 之后
        self.render_initial_messages();

        self.finish_startup();
    }

    fn write_model_scope(&self, scoped_models: &[ScopedModel]) {
        if !scoped_models.is_empty() && self.should_show_startup_details() {
            let model_list = scoped_models
                .iter()
                .map(|scoped| {
                    let thinking = scoped
                        .thinking_level
                        .map(|level| format!(":{}", thinking_level_literal(level)))
                        .unwrap_or_default();
                    format!("{}{thinking}", scoped.model.id)
                })
                .collect::<Vec<_>>()
                .join(", ");
            let cycle_keys = self
                .inner
                .borrow()
                .keybindings
                .get_keys("app.model.cycleForward");
            let cycle_hint = if cycle_keys.is_empty() {
                String::new()
            } else {
                let joined = cycle_keys
                    .iter()
                    .map(|key| key.as_str())
                    .collect::<Vec<_>>()
                    .join("/");
                fg(
                    ThemeColor::Muted,
                    &format!(
                        " ({} to cycle)",
                        format_key_text(&joined, KeyTextFormatOptions { capitalize: true })
                    ),
                )
            };
            let line = fg(
                ThemeColor::Dim,
                &format!("Model scope: {model_list}{cycle_hint}"),
            );
            self.inner
                .borrow()
                .ui
                .terminal()
                .borrow_mut()
                .write(&format!("{line}\n"));
        }
    }

    fn mount_startup_viewport(&mut self) {
        self.render_widgets();
        let (
            document_shared,
            pending_shared,
            status_shared,
            widgets_above_shared,
            editor_shared,
            widgets_below_shared,
            footer_shared,
        ) = {
            let inner = self.inner.borrow();
            (
                shared(&inner.document_container),
                shared(&inner.pending_messages_container),
                shared(&inner.status_container),
                shared(&inner.widget_container_above),
                shared(&inner.composer_container),
                shared(&inner.widget_container_below),
                shared(&inner.footer_container),
            )
        };
        let scrollbar = self.settings_manager().get_fullscreen_scrollbar();
        let viewport = create_chat_viewport(ChatViewportOptions {
            document: document_shared,
            pending_messages: pending_shared,
            status: status_shared,
            widgets_above: Some(widgets_above_shared),
            editor: editor_shared,
            widgets_below: Some(widgets_below_shared),
            footer: footer_shared,
            scrollbar: Some(scrollbar),
            scrollbar_track_style: Some(Arc::new(|text: &str| {
                fg(ThemeColor::ScrollbarTrack, text)
            })),
            scrollbar_thumb_style: Some(Arc::new(|text: &str| {
                fg(ThemeColor::ScrollbarThumb, text)
            })),
        });
        let root = self.cockpit_fullscreen_root(self.cockpit_pulse_component(), viewport.root);
        {
            let mut inner = self.inner.borrow_mut();
            inner.transcript_scroll_view = Some(viewport.transcript);
            inner.fullscreen_layout_root = Some(root);
        }
        self.mount_interactive_tui();
    }

    fn bind_startup_editor(&mut self) {
        {
            let default_editor = Rc::clone(&self.inner.borrow().default_editor);
            let weak = self.downgrade();
            default_editor.borrow_mut().set_action_handler(
                "app.clear",
                Box::new(move || {
                    if let Some(inner) = weak.upgrade() {
                        InteractiveMode { inner }.handle_ctrl_c();
                    }
                }),
            );
            let weak = self.downgrade();
            default_editor
                .borrow_mut()
                .set_on_ctrl_d(Some(Box::new(move || {
                    if let Some(inner) = weak.upgrade() {
                        InteractiveMode { inner }.handle_ctrl_d();
                    }
                })));
            let weak = self.downgrade();
            default_editor
                .borrow_mut()
                .set_on_submit(Some(Box::new(move |text: &str| {
                    if let Some(inner) = weak.upgrade() {
                        InteractiveMode { inner }.handle_startup_submit(text.to_string());
                    }
                })));
        }
        let editor_address = self.inner.borrow().editor.address();
        let focused = self
            .inner
            .borrow_mut()
            .ui
            .set_focus_to_address(editor_address);
        debug_assert!(focused, "editor proxy must be mounted before focus is set");
    }

    fn mount_startup_header(&mut self) {
        if self.should_show_startup_header() {
            let (version, translator) = {
                let inner = self.inner.borrow();
                (inner.version.clone(), inner.render_core_host.translator())
            };
            let expansion_state = self.get_startup_expansion_state();
            let header = Rc::new(RefCell::new(BuiltInHeader::new(
                version,
                expansion_state,
                translator,
            )));
            let header_handle = shared(&header);
            let weak_header = Rc::downgrade(&header);
            {
                let container = Rc::clone(&self.inner.borrow().header_container);
                let mut container = container.borrow_mut();
                container.add_child(Box::new(Spacer::new()));
                container.add_child(Box::new(SharedComponentProxy::new(header_handle)));
                container.add_child(Box::new(Spacer::new()));
            }
            let columns = self.inner.borrow().ui.terminal().borrow().columns();
            if columns >= 48 && !expansion_state && !reduced_motion() {
                header.borrow_mut().animation_frame = 0;
                let request_render = self.request_render_callback();
                tokio::task::spawn_local(async move {
                    for frame in 1..HEADER_ACCENT_WIDTHS.len() {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        let Some(header) = weak_header.upgrade() else {
                            break;
                        };
                        header.borrow_mut().animation_frame = frame;
                        request_render();
                    }
                });
            }
            self.inner.borrow_mut().built_in_header = Some(HeaderComponent::BuiltIn(header));
        } else {
            let container = Rc::clone(&self.inner.borrow().header_container);
            container
                .borrow_mut()
                .add_child(Box::new(Text::with_padding("", 0, 0)));
            self.inner.borrow_mut().built_in_header = Some(HeaderComponent::Empty);
        }
        self.inner.borrow_mut().ui.request_render(false);
    }

    async fn install_managed_tools(&mut self) {
        {
            let weak = self.downgrade();
            let mut fd_status = move |status: ToolStatus| {
                if let Some(inner) = weak.upgrade() {
                    InteractiveMode { inner }.show_managed_tool_status(status);
                }
            };
            let weak = self.downgrade();
            let mut rg_status = move |status: ToolStatus| {
                if let Some(inner) = weak.upgrade() {
                    InteractiveMode { inner }.show_managed_tool_status(status);
                }
            };
            let (fd_path, _rg_path) = futures::future::join(
                ensure_tool("fd", Some(&mut fd_status)),
                ensure_tool("rg", Some(&mut rg_status)),
            )
            .await;
            self.inner.borrow_mut().fd_path = fd_path;
        }
    }

    fn finish_startup(&mut self) {
        // 12. 主题文件监听器
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<RepaintRequest>();
        {
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                while let Some(request) = receiver.recv().await {
                    let Some(inner) = weak.upgrade() else {
                        break;
                    };
                    let mut mode = InteractiveMode { inner };
                    match request {
                        RepaintRequest::Theme => {
                            mode.inner.borrow_mut().ui.invalidate();
                            mode.update_editor_border_color();
                            mode.inner.borrow_mut().ui.request_render(false);
                        }
                        RepaintRequest::Branch => {
                            mode.inner.borrow_mut().ui.request_render(false);
                        }
                    }
                }
            });
        }
        let theme_sender = sender.clone();
        kiana_tui::theme::on_theme_change(Box::new(move || {
            let _ = theme_sender.send(RepaintRequest::Theme);
        }));

        // 13. git 分支监听器
        let branch_sender = sender.clone();
        let footer_data_provider = Arc::clone(&self.inner.borrow().footer_data_provider);
        let branch_unsubscribe = footer_data_provider.on_branch_change(Arc::new(move || {
            let _ = branch_sender.send(RepaintRequest::Branch);
        }));
        self.inner.borrow_mut().branch_change_unsubscribe = Some(branch_unsubscribe);

        // 14. footer 的可用 provider 计数
        self.update_available_provider_count();
        for diagnostic in self
            .settings_manager()
            .get_status_line_settings_with_diagnostics()
            .1
        {
            self.show_warning(&diagnostic.message);
        }
        self.refresh_status_line();

        // 15. 先 flush 完整启动状态，再加载剩余的语法高亮
        self.inner.borrow_mut().ui.render_now(false);
        {
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                let runtime = tokio::runtime::Handle::current();
                let preload = tokio::task::spawn_blocking(move || {
                    runtime.block_on(kiana_core::syntax_highlight::load_all_highlight_languages());
                });
                if preload.await.is_err() {
                    return;
                }
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let mode = InteractiveMode { inner };
                let should_repaint = {
                    let inner = mode.inner.borrow();
                    inner.is_initialized && !inner.is_shutting_down
                };
                if should_repaint {
                    mode.inner.borrow_mut().ui.invalidate();
                    mode.inner.borrow_mut().ui.request_render(false);
                }
            });
        }
    }

    /// `this.keybindings.reload()`（TS `/reload`，interactive-mode.ts#handleReloadCommand）。
    ///
    /// TS 的 `KeybindingsManager` 是可变的单例：`reload()` 后 `this.keybindings`、默认编辑器
    /// 与 `kiana_tui` 全局单例看到的是同一份新绑定。Rust 的 [`CustomEditor`] 按构造器契约持有
    /// `Arc<KeybindingsManager>`（[`CustomEditor::new`]），`Arc` 无法原地 `reload()`，因此：
    /// 从同一配置文件重新加载一份等价 manager，并同时替换 `inner.keybindings`、全局单例与
    /// 默认编辑器里的句柄。
    ///
    /// 残余差异：扩展通过 [`EditorFactory`] 提供的编辑器在创建时拿到自己的
    /// `Arc<KeybindingsManager>`，而 `EditorComponent` 没有替换键位的接口，所以它们在
    /// `/reload` 后仍用旧绑定。要消除这个差异需要给 kiana-tui/kiana-ext-api 的冻结契约
    /// 加钩子（超出本单元范围）。
    ///
    /// [`CustomEditor`]: crate::components::custom_editor::CustomEditor
    /// [`CustomEditor::new`]: crate::components::custom_editor::CustomEditor::new
    /// [`EditorFactory`]: kiana_ext_api::ui::EditorFactory
    pub(crate) fn reload_keybindings(&mut self) {
        let mut refreshed = (*self.inner.borrow().keybindings).clone();
        refreshed.reload();
        let refreshed = Arc::new(refreshed);
        set_keybindings(kiana_tui::keybindings::KeybindingsManager::new(
            kiana_config::keybindings::keybindings().clone(),
            refreshed.get_resolved_bindings(),
        ));
        self.inner.borrow_mut().keybindings = Arc::clone(&refreshed);
        let editor = Rc::clone(&self.inner.borrow().default_editor);
        editor.borrow_mut().set_keybindings(refreshed);
    }

    /// `checkForPackageUpdates()`（返回 `displayName` 数组；任何异常吞成空数组）。
    pub(crate) async fn check_for_package_updates(&self, offline: bool) -> Vec<String> {
        if offline || env_is_truthy("KIANA_OFFLINE") {
            return Vec::new();
        }
        let session = self.session();
        let package_manager = DefaultPackageManager::new(PackageManagerOptions {
            cwd: session.session_manager().get_cwd().to_string(),
            agent_dir: get_agent_dir().to_string_lossy().into_owned(),
            settings_manager: session.settings_manager(),
            builtin_extensions: Vec::new(),
        });
        match package_manager.check_for_available_updates().await {
            Ok(updates) => updates
                .into_iter()
                .map(|update| update.display_name)
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// `checkTmuxKeyboardSetup()`。
    pub(crate) async fn check_tmux_keyboard_setup(&self) -> Option<String> {
        if !env_is_truthy("TMUX") {
            return None;
        }
        let (extended_keys, extended_keys_format) = futures::future::join(
            run_tmux_show("extended-keys"),
            run_tmux_show("extended-keys-format"),
        )
        .await;

        // 无法查询（timeout / sandbox）时静默不提示
        let extended_keys = extended_keys?;
        if extended_keys != "on" && extended_keys != "always" {
            return Some("tmux extended-keys is off. Modified Enter keys may not work. Add `set -g extended-keys on` to ~/.tmux.conf and restart tmux.".to_string());
        }
        if extended_keys_format.as_deref() == Some("xterm") {
            return Some("tmux extended-keys-format is xterm. Kiana works best with csi-u. Add `set -g extended-keys-format csi-u` to ~/.tmux.conf and restart tmux.".to_string());
        }
        None
    }

    /// `getChangelogForDisplay()`。
    ///
    /// 只在会话还没有任何消息时可能返回内容（恢复已有会话不展示 changelog）。返回 `None`
    /// 的两种情况：设置里没有记录过版本（全新安装），或没有比记录版本更新的条目。
    ///
    /// **有副作用**：前一种情况会把当前版本写回设置；
    /// 后一种情况只返回 `None`，不写设置也不上报。因此同一版本的后续启动不会再返回内容。
    pub(crate) fn get_changelog_for_display(&self) -> Option<String> {
        let session = self.session();
        if !session.messages().is_empty() {
            return None;
        }
        let settings_manager = session.settings_manager();
        let last_version = settings_manager.get_last_changelog_version();
        let changelog_path = get_changelog_path();
        let entries = parse_changelog(&changelog_path);
        let Some(last_version) = last_version.filter(|version| !version.is_empty()) else {
            // 全新安装：记录版本，不显示 changelog
            settings_manager.set_last_changelog_version(VERSION.to_string());
            return None;
        };
        let new_entries = get_new_entries(&entries, &last_version);
        if new_entries.is_empty() {
            return None;
        }
        settings_manager.set_last_changelog_version(VERSION.to_string());
        Some(
            new_entries
                .iter()
                .map(|entry| normalize_changelog_links(&entry.content, entry))
                .collect::<Vec<_>>()
                .join("\n\n"),
        )
    }
}

/// `## [1.2.3]` 的版本号匹配（TS `changelogMarkdown.match(/##\s+\[?(\d+\.\d+\.\d+)\]?/)`）。
pub(super) fn changelog_version_regex(changelog: &str) -> Option<&str> {
    static REGEX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"##\s+\[?(\d+\.\d+\.\d+)\]?").expect("changelog version regex is valid")
    });
    REGEX
        .captures(changelog)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str())
}

/// `spawn("tmux", ["show", "-gv", option])`（2 秒超时、exit 0 才取 stdout.trim()）。
async fn run_tmux_show(option: &str) -> Option<String> {
    let mut command = tokio::process::Command::new("tmux");
    command
        .args(["show", "-gv", option])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_millis(2000), command.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
        }
        _ => None,
    }
}
