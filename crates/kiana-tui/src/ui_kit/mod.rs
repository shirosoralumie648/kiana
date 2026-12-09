//! 无业务依赖的共用渲染小件：供 kiana-tools 渲染器与 kiana-interactive 复用。
//!
//! TS 源：packages/coding-agent/src/modes/interactive/components/{keybinding-hints,visual-truncate,diff,dynamic-border,themed-text,countdown-timer,kiana-logo,bordered-loader,auth-url}.ts
//!
//! 各模块与 TS 文件的对应关系见模块文档。与 TS 的跨语言差异（TUI 回调代替 `&mut Tui`、
//! `Arc<Theme>` 快照代替类实例、`Timer` 注入代替 `setInterval`）都在对应模块的文档里说明。
//!
//! 快速入口：`use kiana_tui::ui_kit::*;`。
//!
//! # 共用渲染组件
//! 它收集 9 个没有业务含义、却要在多处复用的终端渲染小件：边框、加载框、键位提示、
//! 行级 diff 着色、按可视行数折叠、主题化文本、倒计时、登录 URL、logo。
//!
//! # 在系统中的位置
//! 本模块使用 TUI 基础层（`Component` trait、终端能力）、[`crate::theme`] 的颜色 token
//! 与 `kiana-core` 的剪贴板实现。调用方包括 `kiana-tools`、`kiana-extensions` 和 `kiana-interactive`。
//!
//! # 核心概念与类型
//! 可视组件实现 `crate::tui::Component`，由宿主在重绘时按视口宽度调用
//! `render(width) -> Vec<String>`（每行可含 ANSI）。公开组件包括
//! `DynamicBorder`、`ThemedText`、`VisualLinePreview`、`AuthUrlComponent`、`BorderedLoader`。
//! 其余模块提供函数（`render_diff`、`truncate_to_visual_lines`、`key_hint`、
//! `kiana_logo_lines` 等）或非组件句柄：`CountdownTimer` 不实现 `Component`，只持有定时器
//! 与回调，由宿主组件持有并驱动。
//!
//! [`index`] 汇总 `kiana_tui::ui_kit` 直接公开的条目。每个条目也保留其定义处的模块路径。
//!
//! # 一次典型调用
//! 宿主驱动渲染循环并调用本模块的组件和渲染函数。
//! 1. 工具渲染器侧：`kiana-tools` 的 renderer 在生成结果时调用 `render_diff`
//!    （`renderers/edit.rs`），或把 `key_hint("app.tools.expand", "to expand")` 拼进折叠提示
//!    （`renderers/find.rs`）。
//! 2. 交互界面侧：`kiana-interactive` 的对话框把 `DynamicBorder::default()` 存为字段
//!    （如 `components/model_selector.rs`），在会话/重载等界面把 `ThemedText` 加为子项
//!    （`interactive_mode/session.rs`、`interactive_mode/reload.rs`）；`VisualLinePreview`
//!    则由 `kiana-tools`（`renderers/bash.rs`）与 `kiana-extensions`
//!    （`mcp/tools.rs`、`codemode/renderer.rs`）用作折叠子项，宿主重绘时
//!    调用 `render(width)` 逐层转发。
//! 3. 主题切换或需要全量重绘时，宿主调用 `Component::invalidate()`：`ThemedText` 与
//!    `VisualLinePreview` 借此丢弃缓存，下次 `render` 按新主题重建；`DynamicBorder` 的默认
//!    颜色闭包每次 `render` 都现读全局主题，无需失效。
//!
//! # 边界与失败模式
//! * 依赖全局主题的组件在主题未初始化或禁用颜色时不添加颜色。`BorderedLoader`
//!   另行接收 `Arc<Theme>`，全局主题与显式主题快照的行为见其模块文档。
//! * 键位文案不是常量：`key_text`/`key_display_text`/`key_hint` 在调用时从 `kiana_tui` 的
//!   全局键位表解析，同一段代码在不同宿主或测试线程里可能得到不同文本（测试需先用
//!   `set_keybindings` 注入键位表）。
//! * `AuthUrlComponent::copy` 调用系统剪贴板，失败时更新组件的提示行。
//! * `render_diff` 会清洗外部终端控制序列，达到词级比对预算时回退为整行渲染。
//!   `truncate_to_visual_lines` 的边界（空文本、`max_visual_lines == 0`）见对应模块文档。
//!
//! # 阅读顺序
//! `index.rs`（导出面）→ `dynamic_border.rs`（最小的一类组件：无缓存、无状态，先建立
//! `Component` 直觉）→ `themed_text.rs` / `visual_truncate.rs`（`invalidate` 与缓存的配合）
//! → `keybinding_hints.rs`（全局键位表与 UTF-16 大小写细节）→ `bordered_loader.rs` /
//! `countdown_timer.rs`（宿主注入定时器与取消）→ `diff.rs`（最大的移植：私有 `diffWords`
//! 与逐字正则）→ `auth_url.rs` / `kiana_logo.rs`（余下的平台相关小件）。
pub mod auth_url;
pub mod bordered_loader;
pub mod countdown_timer;
pub mod diff;
pub mod dynamic_border;
pub mod index;
pub mod keybinding_hints;
pub mod kiana_logo;
mod theme;
pub mod themed_text;
pub mod visual_truncate;

pub use self::index::*;
