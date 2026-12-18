//! Terminal capability types, environment probes, and thread-local overrides.

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::io::IsTerminal;

mod tmux;
pub use tmux::query_tmux;

/// 图片协议（TS `ImageProtocol`）。`None` 对应 TS 的 `null`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageProtocol {
    /// Kitty graphics protocol（传输命令以 `\x1b_G` 开头）。
    Kitty,
    /// iTerm2 inline image protocol（OSC 1337 `File=` 命令）。
    Iterm2,
}

impl ImageProtocol {
    /// TS 的字面量（`"kitty"` / `"iterm2"`）。
    pub fn as_str(self) -> &'static str {
        match self {
            ImageProtocol::Kitty => "kitty",
            ImageProtocol::Iterm2 => "iterm2",
        }
    }
}

/// 终端能力（TS `TerminalCapabilities`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TerminalCapabilities {
    /// 支持的图片协议；`None` 表示不显示图片（TS 的 `null`）。
    pub images: Option<ImageProtocol>,
    /// Whether the terminal supports 24-bit color.
    pub true_color: bool,
    /// Whether the terminal supports OSC 8 hyperlinks.
    pub hyperlinks: bool,
}

/// `Partial<TerminalCapabilities>`：未给出的字段保留自动探测结果。
///
/// `images: Some(None)` 表示「显式设为 `null`」（关掉图片），与 `None`（不覆盖）不同。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CapabilityOverrides {
    /// `Some(Some(proto))` 强制启用该协议，`Some(None)` 强制关闭图片，`None` 表示不覆盖。
    pub images: Option<Option<ImageProtocol>>,
    /// `Some` 时覆盖探测到的真彩能力。
    pub true_color: Option<bool>,
    /// `Some` 时覆盖探测到的超链接能力；此时 [`get_capabilities`] 不再调用 tmux 探针。
    pub hyperlinks: Option<bool>,
}

impl CapabilityOverrides {
    /// 全空的覆盖集（不清除、不设置任何字段）。
    pub const fn new() -> Self {
        Self {
            images: None,
            true_color: None,
            hyperlinks: None,
        }
    }
}

thread_local! {
    static CACHED_CAPABILITIES: RefCell<Option<TerminalCapabilities>> = const { RefCell::new(None) };
    static CAPABILITY_OVERRIDES: RefCell<CapabilityOverrides> =
        const { RefCell::new(CapabilityOverrides::new()) };
}

/// `process.platform === "win32"`。
fn is_windows_platform() -> bool {
    cfg!(windows)
}

/// `process.env[key]`。
///
/// Node 的 `process.env` 是 `string` 视图：非 UTF-8 字节以 U+FFFD 替换后仍是**存在**的字符串，
/// 所以这里用 `var_os` + 有损转换，而不是 `std::env::var`（后者对非 UTF-8 直接报错，会把
/// 「变量存在」误判成「未设置」）。
fn env_var(key: &str) -> Option<String> {
    std::env::var_os(key).map(|value| value.to_string_lossy().into_owned())
}

/// TS 的 `process.env.X?.toLowerCase() || ""`。
fn env_var_lower(key: &str) -> String {
    env_var(key).unwrap_or_default().to_lowercase()
}

/// TS 的 `Boolean(process.env.X)`。
fn env_var_present(key: &str) -> bool {
    env_var(key).is_some_and(|v| !v.is_empty())
}

/// `probeTmuxHyperlinks()`：`tmux display-message -p '#{client_termfeatures}'`，250 ms 超时。
///
/// 任何错误（含超时、命令不存在、非零退出）均回退 `false`。超时是**硬截止**：子进程被 kill 后
/// 立即返回，不会等待仍被孙进程握着的 stdout 管道（由终端层的 tmux 查询统一处理）。
pub fn probe_tmux_hyperlinks() -> bool {
    match query_tmux("#{client_termfeatures}") {
        Some(stdout) => stdout.split(',').map(str::trim).any(|f| f == "hyperlinks"),
        None => false,
    }
}

/// `parseBooleanCapabilityOverride(value)`：`"1"` → `true`，`"0"` → `false`，其它 → `None`。
fn parse_boolean_capability_override(value: Option<&str>) -> Option<bool> {
    match value {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// `detectCapabilitiesFromEnvironment(probe)`：分支顺序**不可变**（见 `docs/wiki/reference/spec/tui-core.md` §2.15.2）。
fn detect_capabilities_from_environment(probe: &mut dyn FnMut() -> bool) -> TerminalCapabilities {
    let term_program = env_var_lower("TERM_PROGRAM");
    let terminal_emulator = env_var_lower("TERMINAL_EMULATOR");
    let term = env_var_lower("TERM");
    let color_term = env_var_lower("COLORTERM");
    let has_true_color_hint =
        color_term == "truecolor" || color_term == "24bit" || term.ends_with("-direct");
    let is_windows_console = is_windows_platform();

    // 1. tmux：只在客户端确认转发时输出 OSC 8；图片协议在 tmux 下不可靠，保持 `images: null`。
    if env_var_present("TMUX") || term.starts_with("tmux") {
        return TerminalCapabilities {
            images: None,
            true_color: has_true_color_hint,
            hyperlinks: probe(),
        };
    }

    // 2. screen 不转发 OSC 8。
    if term.starts_with("screen") {
        return TerminalCapabilities {
            images: None,
            true_color: has_true_color_hint,
            hyperlinks: false,
        };
    }

    // 3. Herdr：转发 OSC 8 且支持 Kitty 图形协议。必须放在外层终端探测之前——
    //    `KITTY_WINDOW_ID` 可能泄漏进它的面板。
    if term_program == "herdr" {
        return TerminalCapabilities {
            images: Some(ImageProtocol::Kitty),
            true_color: has_true_color_hint,
            hyperlinks: true,
        };
    }

    // 4–8. Rex, Kitty, Ghostty, WezTerm, and Warp report the same capabilities.
    if term_program == "rex"
        || env_var_present("KITTY_WINDOW_ID")
        || term_program == "kitty"
        || term_program == "ghostty"
        || term.contains("ghostty")
        || env_var_present("GHOSTTY_RESOURCES_DIR")
        || env_var_present("WEZTERM_PANE")
        || term_program == "wezterm"
        || term_program == "warpterminal"
        || env_var_present("WARP_SESSION_ID")
        || env_var_present("WARP_TERMINAL_SESSION_UUID")
    {
        return TerminalCapabilities {
            images: Some(ImageProtocol::Kitty),
            true_color: true,
            hyperlinks: true,
        };
    }

    // 9. iTerm2。
    if env_var_present("ITERM_SESSION_ID") || term_program == "iterm.app" {
        return TerminalCapabilities {
            images: Some(ImageProtocol::Iterm2),
            true_color: true,
            hyperlinks: true,
        };
    }

    // 10. Windows Terminal。
    if env_var_present("WT_SESSION") {
        return TerminalCapabilities {
            images: None,
            true_color: true,
            hyperlinks: true,
        };
    }

    // 11. Alacritty / VSCode / Zed。
    if matches!(term_program.as_str(), "alacritty" | "vscode" | "zed") {
        return TerminalCapabilities {
            images: None,
            true_color: true,
            hyperlinks: true,
        };
    }

    // 12. JetBrains。
    if terminal_emulator == "jetbrains-jediterm" {
        return TerminalCapabilities {
            images: None,
            true_color: true,
            hyperlinks: false,
        };
    }

    // 13. 原生 Windows 控制台。
    if is_windows_console {
        return TerminalCapabilities {
            images: None,
            true_color: true,
            hyperlinks: false,
        };
    }

    // 14. 未知终端：保守处理（OSC 8 在不支持的终端上会吞掉 URL）。
    TerminalCapabilities {
        images: None,
        true_color: has_true_color_hint,
        hyperlinks: false,
    }
}

/// `detectCapabilities(tmuxForwardsHyperlink = probeTmuxHyperlinks)`。
///
/// 先按环境做终端探测（`detect_capabilities_from_environment` 的分支顺序固定），再叠加覆盖：
/// - `KIANA_HYPERLINKS`：`"1"`/`"0"` 强制超链接能力，并且**跳过**传入的 tmux 探针；
/// - `KIANA_IMAGE_PROTOCOL`：`"kitty"`/`"iterm2"` 强制协议，`"none"`/`"0"` 强制关闭图片；
/// - `KIANA_TRUE_COLOR`：`"1"`/`"0"` 强制真彩。
///
/// 覆盖只影响本次返回值，不写缓存；缓存由 [`get_capabilities`] 负责。
pub fn detect_capabilities(
    tmux_forwards_hyperlink: &mut dyn FnMut() -> bool,
) -> TerminalCapabilities {
    let hyperlinks_override =
        parse_boolean_capability_override(env_var("KIANA_HYPERLINKS").as_deref());

    let mut detected = match hyperlinks_override {
        Some(value) => detect_capabilities_from_environment(&mut || value),
        None => detect_capabilities_from_environment(tmux_forwards_hyperlink),
    };

    let image_protocol = env_var("KIANA_IMAGE_PROTOCOL").map(|v| v.to_lowercase());
    let images_override: Option<Option<ImageProtocol>> = match image_protocol.as_deref() {
        Some("kitty") => Some(Some(ImageProtocol::Kitty)),
        Some("iterm2") => Some(Some(ImageProtocol::Iterm2)),
        Some("none") | Some("0") => Some(None),
        _ => None,
    };
    let true_color_override =
        parse_boolean_capability_override(env_var("KIANA_TRUE_COLOR").as_deref());

    if let Some(images) = images_override {
        detected.images = images;
    }
    if let Some(true_color) = true_color_override {
        detected.true_color = true_color;
    }
    if let Some(hyperlinks) = hyperlinks_override {
        detected.hyperlinks = hyperlinks;
    }
    detected
}

/// `detectCapabilities()`：用默认的 tmux 探针（`probeTmuxHyperlinks`）。
pub fn detect_capabilities_default() -> TerminalCapabilities {
    detect_capabilities(&mut probe_tmux_hyperlinks)
}

/// `getCapabilities()`。
///
/// 首次调用（或缓存被清后）按 [`CapabilityOverrides`] 的 `hyperlinks` 决定是否使用 tmux 探针，
/// 再执行 [`detect_capabilities`]，最后逐字段叠加覆盖，把结果写入线程本地缓存；后续调用直接
/// 返回缓存。因此环境变量变化不会自动生效，测试/宿主必须调用 [`reset_capabilities_cache`]。
pub fn get_capabilities() -> TerminalCapabilities {
    CACHED_CAPABILITIES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(cached) = *cache {
            // 缓存命中：不再读环境，也不再执行 tmux 探针。
            return cached;
        }
        let overrides = CAPABILITY_OVERRIDES.with(|o| *o.borrow());
        // 有超链接覆盖时用常量闭包代替 tmux 探针：探测阶段不会执行外部命令。
        let mut detected = match overrides.hyperlinks {
            Some(value) => detect_capabilities(&mut || value),
            None => detect_capabilities_default(),
        };
        // 覆盖项在探测结果之上逐字段生效（与 TS 的对象展开顺序一致）。
        if let Some(images) = overrides.images {
            detected.images = images;
        }
        if let Some(true_color) = overrides.true_color {
            detected.true_color = true_color;
        }
        if let Some(hyperlinks) = overrides.hyperlinks {
            detected.hyperlinks = hyperlinks;
        }
        *cache = Some(detected);
        detected
    })
}

/// `resetCapabilitiesCache()`：只清能力缓存。
pub fn reset_capabilities_cache() {
    CACHED_CAPABILITIES.with(|cache| *cache.borrow_mut() = None);
}

/// `setCapabilityOverrides(overrides)`：与当前值相同则直接返回（不清缓存）。
///
/// 值有变化时替换覆盖集并清能力缓存，使下一次 [`get_capabilities`] 重新探测。
pub fn set_capability_overrides(overrides: CapabilityOverrides) {
    CAPABILITY_OVERRIDES.with(|current| {
        let mut current = current.borrow_mut();
        if *current == overrides {
            return;
        }
        *current = overrides;
        CACHED_CAPABILITIES.with(|cache| *cache.borrow_mut() = None);
    });
}

/// `setCapabilities(caps)`：绕过探测直接写缓存。
///
/// 测试用它固定能力；`alt_screen` 在进入 iTerm2 备用屏时也临时把 `images` 置为 `None`
/// （保留其它字段），退出时再恢复。
pub fn set_capabilities(caps: TerminalCapabilities) {
    CACHED_CAPABILITIES.with(|cache| *cache.borrow_mut() = Some(caps));
}

/// Environment keys cleared by isolated terminal capability tests.
/// Includes `CMUX_WORKSPACE_ID` so tests can control inherited CMUX state.
#[doc(hidden)]
pub const CAPABILITY_ENV_KEYS: [&str; 16] = [
    "TERM",
    "TERM_PROGRAM",
    "TERMINAL_EMULATOR",
    "COLORTERM",
    "TMUX",
    "KITTY_WINDOW_ID",
    "GHOSTTY_RESOURCES_DIR",
    "WEZTERM_PANE",
    "ITERM_SESSION_ID",
    "WT_SESSION",
    "CMUX_WORKSPACE_ID",
    "WARP_SESSION_ID",
    "WARP_TERMINAL_SESSION_UUID",
    "KIANA_HYPERLINKS",
    "KIANA_IMAGE_PROTOCOL",
    "KIANA_TRUE_COLOR",
];

/// Clears the process variables in [`CAPABILITY_ENV_KEYS`] and returns a snapshot
/// for [`restore_capability_env`].
///
/// # Safety
///
/// On platforms that require exclusive access for environment changes, the caller
/// must ensure that no other thread reads or writes the process environment for
/// the duration of this call, including through libc or other libraries. A mutex
/// used only by these helpers cannot provide that guarantee.
#[doc(hidden)]
pub unsafe fn clear_capability_env() -> Vec<(&'static str, Option<String>)> {
    let mut saved = Vec::with_capacity(CAPABILITY_ENV_KEYS.len());
    for key in CAPABILITY_ENV_KEYS {
        let current = std::env::var_os(key).map(|value| value.to_string_lossy().into_owned());
        // SAFETY: The caller upholds the documented process-environment exclusion requirement.
        unsafe { std::env::remove_var(key) };
        saved.push((key, current));
    }
    saved
}

/// Restores a snapshot returned by [`clear_capability_env`].
///
/// # Safety
///
/// The caller must satisfy [`clear_capability_env`]'s process-environment
/// exclusion requirement for the duration of this call.
#[doc(hidden)]
pub unsafe fn restore_capability_env(saved: Vec<(&'static str, Option<String>)>) {
    for (key, value) in saved {
        // SAFETY: The caller upholds the documented process-environment exclusion requirement.
        unsafe {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

mod color;
#[cfg(test)]
use color::cli_color_enabled_from;
pub use color::*;

/// Sets a process environment variable. Pass `None` to remove it.
///
/// # Safety
///
/// The caller must satisfy [`clear_capability_env`]'s process-environment
/// exclusion requirement for the duration of this call.
#[doc(hidden)]
pub unsafe fn set_capability_env(key: &str, value: Option<&str>) {
    // SAFETY: The caller upholds the documented process-environment exclusion requirement.
    unsafe {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
}

#[cfg(test)]
mod tests;
