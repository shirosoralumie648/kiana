//! auth-url.ts。
//!
//! 登录 URL + 点击提示 + 复制提示。宿主在按下 `app.message.copy` 时调用 [`AuthUrlComponent::copy`]，
//! 因为长 URL 会换行，往往无法整段选中或点击（SSH、tmux）。
//!
//! TS 源：`packages/coding-agent/src/modes/interactive/components/auth-url.ts`。
//!
//! 与 TS 的差异：
//! * TS 的 `TUI` 参数换成 `Option<RequestRenderCallback>`（TUI 适配，见 ARCHITECTURE §4）。
//! * `process.platform === "darwin"` → `cfg!(target_os = "macos")`。
//! * `copy()` 内部走 `kiana_core::clipboard::copy_to_clipboard`（错误 `Display` 逐字等于 TS 的
//!   `error.message`）；为了测试不碰真实剪贴板，额外提供 [`AuthUrlComponent::copy_with`] 注入点。
//!
//! # 结构与一次复制
//!
//! 组件本体只是一个 [`Container`]，固定两个子项（都是 `Text::with_padding(_, 1, 0)`，即左右
//! 各 1 列、没有上下留白）：
//!
//! 1. URL 行：清洗后的 URL。通过校验的 HTTP(S) 地址带有可点击链接和 accent 色。
//! 2. 提示行：复制提示或结果。通过校验的地址另外显示一个指向该 URL 的点击提示。
//!
//! 构造时立即写入一次初始提示（`key_hint("app.message.copy", "to copy")`），并立即请求一次
//! 重绘。此后每次提示变化都整行重建字符串（[`Text`] 内部按原文缓存，`set_text` 会清掉缓存），
//! 再请求一次重绘。
//!
//! 复制流程：`copy()` 把 `url` 的副本交给剪贴板实现并等待结果；成功显示
//! `Copied URL to clipboard`（success token），失败显示清洗后的错误消息（error
//! token）。**错误不会返回给调用方**，提示行是唯一的反馈通道。`copy()` 不会自行 spawn 任务，
//! 是否放到后台执行由调用方决定；两个真实调用方都是在后台任务里驱动 `copy_with`（`copy`
//! 只是“默认剪贴板实现”的一层包装）。
//!
//! # 调用方
//!
//! * `kiana-interactive/src/components/login_dialog.rs` 的 OAuth 登录对话框；
//! * `kiana-extensions/src/builtins/mcp/ui.rs` 的 MCP 登录视图（`McpManagerView`）。
//!
//! 两者都在复制完成后通过共享句柄借出同一个组件改写提示行（组件可能已从内容区移除，
//! 但实例仍被保留）。`kiana-interactive` 的 `login_dialog.rs` 直接按模块路径
//! `kiana_tui::ui_kit::auth_url::AuthUrlComponent` 导入；`components/index.rs` 没有再导出本类型。

use std::cell::RefCell;
use std::rc::Rc;

use crate::components::loader::RequestRenderCallback;
use crate::components::text_component::Text;
use crate::sanitizer::{
    SanitizeOptions, TRUNCATION_MARKER, is_bidi_control, sanitize, sanitize_single_line,
};
use crate::terminal_image::hyperlink;
use crate::theme::ThemeColor;
use crate::tui::{Component, Container, TuiMouseEvent, TuiMouseEventResult};

use crate::ui_kit::keybinding_hints::key_hint;
use crate::ui_kit::theme::theme_fg;

const MAX_AUTH_URL_BYTES: usize = 8 * 1024;

fn validated_link(url: &str, display: &str) -> Option<String> {
    if url.len() > MAX_AUTH_URL_BYTES {
        return None;
    }
    let (scheme, authority_and_path) = url.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || authority_and_path.is_empty()
        || authority_and_path.starts_with(['/', '\\', '?', '#'])
        || url
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || is_bidi_control(ch))
    {
        return None;
    }

    // Reuse the TUI's HTTP(S) target parser. The candidate stays in memory until it passes.
    let candidate = hyperlink(display, url);
    let checked = sanitize(
        &candidate,
        SanitizeOptions {
            allow_hyperlinks: true,
            ..SanitizeOptions::default()
        },
    );
    (checked == candidate).then_some(checked)
}

/// 平台相关的点击提示文案（TS 在每次 `setHint` 时重新计算）。
fn click_hint_for(is_macos: bool) -> &'static str {
    if is_macos {
        "Cmd+click to open"
    } else {
        "Ctrl+click to open"
    }
}

/// 当前平台的点击提示文案。
fn click_hint() -> &'static str {
    click_hint_for(cfg!(target_os = "macos"))
}

/// 共享 [`Text`] 的组件代理：让容器持有子项的同时，`AuthUrlComponent` 仍能更新文本。
///
/// [`Container::add_child`] 取得 `Box<dyn Component>` 的所有权，直接放入 `Text` 之后就没有
/// 句柄可以再 `set_text`。这里用 `Rc<RefCell<Text>>` 同时持有：容器得到代理对象，组件本体
/// 保留同一份 `Text` 的句柄。代理的 `handles_input` 恒为 `false`。
struct SharedText(Rc<RefCell<Text>>);

impl Component for SharedText {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.0.borrow_mut().render(width)
    }

    fn handles_input(&self) -> bool {
        false
    }

    fn invalidate(&mut self) {
        self.0.borrow_mut().invalidate();
    }
}

enum Hint {
    CopyKey,
    Copied,
    CopyError(String),
}

/// 登录 URL 组件（TS `class AuthUrlComponent extends Container`）。
///
/// 只有两个子组件：URL 文本与提示文本（都没有 Spacer / DynamicBorder）。
pub struct AuthUrlComponent {
    /// 供复制流程使用的原始 URL，渲染时单独处理。
    pub url: String,
    request_render: Option<RequestRenderCallback>,
    container: Container,
    url_text: Rc<RefCell<Text>>,
    hint: Rc<RefCell<Text>>,
    hint_state: Hint,
}

impl AuthUrlComponent {
    /// TS `constructor(tui, url)`：两个 `Text(..., 1, 0)`，构造时立即设置初始提示。
    ///
    /// 构造即调用私有的 `set_hint`，所以传入 `Some(request_render)` 会在返回前触发一次重绘请求。
    pub fn new(request_render: Option<RequestRenderCallback>, url: impl Into<String>) -> Self {
        let mut container = Container::new();
        let url_text = Rc::new(RefCell::new(Text::with_padding("", 1, 0)));
        container.add_child(Box::new(SharedText(Rc::clone(&url_text))));
        let hint = Rc::new(RefCell::new(Text::with_padding("", 1, 0)));
        container.add_child(Box::new(SharedText(Rc::clone(&hint))));

        let mut component = AuthUrlComponent {
            url: url.into(),
            request_render,
            container,
            url_text,
            hint,
            hint_state: Hint::CopyKey,
        };
        component.set_hint(Hint::CopyKey);
        component
    }

    fn refresh_text(&self) {
        let end = self.url.floor_char_boundary(MAX_AUTH_URL_BYTES);
        let mut display = sanitize_single_line(&self.url[..end]);
        if end < self.url.len() {
            display.push_str(TRUNCATION_MARKER);
        }
        let suffix = match &self.hint_state {
            Hint::CopyKey => key_hint("app.message.copy", "to copy"),
            Hint::Copied => theme_fg(ThemeColor::Success, "Copied URL to clipboard"),
            Hint::CopyError(error) => theme_fg(ThemeColor::Error, error),
        };
        let (url_text, hint) = if let Some(link) = validated_link(&self.url, &display) {
            let click = theme_fg(ThemeColor::Dim, &hyperlink(click_hint(), &self.url));
            let bullet = theme_fg(ThemeColor::Dim, "•");
            (
                theme_fg(ThemeColor::Accent, &link),
                format!("{click} {bullet} {suffix}"),
            )
        } else {
            (display, suffix)
        };
        self.url_text.borrow_mut().set_text(url_text);
        self.hint.borrow_mut().set_text(hint);
    }

    fn set_hint(&mut self, hint: Hint) {
        self.hint_state = hint;
        self.refresh_text();
        if let Some(request_render) = &self.request_render {
            request_render();
        }
    }

    /// TS `async copy()`：复制 URL，成功/失败都改写提示；错误不会抛出。
    ///
    /// future 在剪贴板操作完成前不会返回。需要界面在复制期间继续响应时，调用方应自行把它
    /// 放进后台任务，而不是在按键处理里直接 `await`。
    pub async fn copy(&mut self) {
        self.copy_with(|url| async move { kiana_core::clipboard::copy_to_clipboard(&url).await })
            .await;
    }

    /// 可注入剪贴板实现的 `copy()`（测试接缝，TS 用 `vi.mock` 达到同样目的）。
    ///
    /// `copy` 收到 URL 的副本并返回 `Result<(), E>`（`E: Display`，`Display` 必须逐字等于
    /// TS 的 `error.message`）。成功 → `success` token 的 `Copied URL to clipboard`；
    /// 失败 → `error` token 的清洗后错误消息，两者都会请求重绘。
    pub async fn copy_with<F, Fut, E>(&mut self, copy: F)
    where
        F: FnOnce(String) -> Fut,
        Fut: std::future::Future<Output = Result<(), E>>,
        E: std::fmt::Display,
    {
        match copy(self.url.clone()).await {
            Ok(()) => self.set_hint(Hint::Copied),
            Err(error) => self.set_hint(Hint::CopyError(sanitize_single_line(&error.to_string()))),
        }
    }

    /// 当前提示文本（已着色；测试用）。
    ///
    /// 返回拼接好的完整字符串，可能包含 OSC 8 链接与 ANSI 颜色序列。
    pub fn hint_text(&self) -> String {
        self.hint.borrow().text().to_string()
    }
}

impl Component for AuthUrlComponent {
    /// 按子项顺序拼接：URL 行在前、提示行在后；两者都可能因宽度不足而折行。
    fn render(&mut self, width: usize) -> Vec<String> {
        self.container.render(width)
    }

    fn handles_input(&self) -> bool {
        // TS `AuthUrlComponent` 没有 `handleInput`（`Container` 本身也没有）。
        false
    }

    /// 按行把鼠标事件路由给子项（`Container` 用子项渲染高度定位）；未命中返回 `None`。
    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        self.container.handle_mouse(event)
    }

    fn invalidate(&mut self) {
        self.refresh_text();
        self.container.invalidate();
    }

    fn container_children(&self) -> Option<&[Box<dyn Component>]> {
        Some(&self.container.children)
    }

    fn container_children_mut(&mut self) -> Option<&mut Vec<Box<dyn Component>>> {
        Some(&mut self.container.children)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_hint_depends_on_platform() {
        assert_eq!(click_hint_for(true), "Cmd+click to open");
        assert_eq!(click_hint_for(false), "Ctrl+click to open");
    }
}
