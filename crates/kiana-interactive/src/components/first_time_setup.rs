//! components/first-time-setup.ts。
//!
//! 首次启动设置：主题选择 + 模型与认证 + 匿名用量数据分享选择。**不**包含宿主决策逻辑
//! （在命令层）：provider/模型的探测结果由宿主通过 [`FirstTimeSetupModelAuthData`] 注入，
//! 组件只保存快照、推进状态并回报选择。
//!
//! 每次变化都重建整个子树（主题预览要重着色所有文本）；选择移动 **clamp** 不环绕
//! （到边界即停）；默认主题 `system`、默认高亮 `true`（分享）。
//!
//! ## 状态机
//!
//! 组件有一个三状态的私有枚举 `Step`：
//! 1. `Theme`（初始）：↑/↓（或字面 `k`/`j`）移动主题高亮，下标 clamp 在 `0..=2`；
//!    确认键（`tui.select.confirm`，测试用 `\r`）或字面 `\n` 进入 `ModelAuth`，
//!    此时不提交、也不改变已选主题。
//! 2. `ModelAuth`（Kiana 原生新增，无 TS 对应）：可用模型非空时展示模型列表，↑/↓ 移动
//!    高亮（clamp），确认记下选中项并进入 `Analytics`；可用模型为空时展示未认证 provider
//!    的认证指引（环境变量名或 `/login`）与唯一的 "Configure later" 选项，确认即跳过模型
//!    选择（结果为 `None`）并进入 `Analytics`。指引行数超过窗口时 ↑/↓ 改为滚动指引。
//! 3. `Analytics`：↑/↓（或 `k`/`j`）移动分享选项，下标 clamp 在 `0..=1`；确认键/`\n`
//!    构造 [`FirstTimeSetupResult`] 并调用 `on_submit`，状态不再变化。
//!
//! 任意状态按取消键（`tui.select.cancel`，测试用 `\x1b`）都会调用 `on_cancel`，不产生结果；
//! 宿主据此跳过整个向导，继续用已有的模型自动选择回退，不会阻塞启动。
//! 三个回调都返回 `()`，组件内没有错误分支；回调失败后如何退出由调用方决定。
//!
//! ## 回调与重建
//!
//! `FirstTimeSetupOptions` 的三个闭包由组件长期持有（`Box<dyn FnMut>`），在
//! `handle_input` 中同步调用。主题高亮**真正变化**时才调用 `on_theme_preview`；
//! 每次移动、进入下一步都调用 `update()` 清空并重建 `Container` 子树，因为主题预览要求
//! 所有文本按新主题重新着色。
//!
//! 调用方是 `kiana-coding-agent` 的启动 UI：`show_first_time_setup` 把组件挂到 TUI 根节点，
//! 通过一次性通道把「提交 `Some(result)` / 取消 `None`」送回驱动循环；只有提交才写设置。
//!
//! ## 注意事项
//!
//! - 主题/analytics 的选项文案、logo、analytics 段落都是 TS 的**逐字**字符串，改字会破坏
//!   golden 对拍；「模型与认证」步骤是 Kiana 原生新增，没有 TS 对拍约束。
//! - 主题名取自 `theme_options()[theme_index]`（`system` / `dark` / `light`），不是界面上
//!   的高亮标签文本；`system` 用 `SYSTEM_THEME_NAME` 常量。
//! - `analytics_index = 0` 对应 `(true, "Share anonymous usage data")`，因此默认分享。

use std::any::Any;

use kiana_core::config::APP_NAME;
use kiana_theme::{SYSTEM_THEME_NAME, ThemeColor};
use kiana_tui::components::spacer::Spacer;
use kiana_tui::components::text_component::Text;
use kiana_tui::keybindings::get_keybindings;
use kiana_tui::tui::{Component, Container};
use kiana_ui_kit::dynamic_border::DynamicBorder;
use kiana_ui_kit::keybinding_hints::{key_hint, raw_key_hint};

fn fg(color: ThemeColor, text: &str) -> String {
    kiana_theme::THEME
        .fg(color, text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

fn bold(text: &str) -> String {
    kiana_theme::THEME
        .bold(text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

/// `FirstTimeSetupResult`：用户在对话框里最终确认的选择。
///
/// 该类型只承载 UI 选择，不做持久化；调用方拿到后自行写设置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstTimeSetupResult {
    /// 主题名，取自 `theme_options()` 的第一列：`"system"` / `"dark"` / `"light"`。
    pub theme: String,
    /// 是否分享匿名用量数据；`true` 对应第一项
    /// `"Share anonymous usage data"`，`false` 对应 `"Don't share"`。
    pub share_analytics: bool,
    /// 用户选中的默认模型 provider；在没有可用模型（或选择 "Configure later"）时为
    /// `None`，调用方不应覆盖已有的 `defaultProvider`。
    pub default_provider: Option<String>,
    /// 用户选中的默认模型 id；与 [`Self::default_provider`] 同时为 `Some` 或同时为
    /// `None`。
    pub default_model: Option<String>,
}

/// 一个 provider 的认证状态与可用认证方式。
///
/// 由宿主从现有模型运行时探测后注入：`authenticated` 来自
/// `ModelRuntime::get_provider_auth_status(...).configured`，`env_vars` 来自
/// `kiana_ai::env_api_keys::get_api_key_env_vars`，`supports_login` 来自
/// `ProviderAuth` 的 `oauth` / `api_key.has_login()`。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FirstTimeSetupProvider {
    /// 展示名（`Provider::name()`）。
    pub name: String,
    /// 运行时是否判定该 provider 已有可用凭证。
    pub authenticated: bool,
    /// 可用于认证的环境变量名；空表示该 provider 没有 API key 环境变量。
    pub env_vars: Vec<String>,
    /// 是否支持 `/login`（OAuth 或交互式 API key 登录）。
    pub supports_login: bool,
}

/// 一个可用模型选项（来自宿主 `ModelRuntime::get_available` 的快照）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstTimeSetupModelOption {
    /// 写入 `defaultProvider` 的 provider id。
    pub provider: String,
    /// 选项展示文案（宿主用 provider 展示名与模型名拼好）。
    pub label: String,
    /// 写入 `defaultModel` 的模型 id。
    pub model_id: String,
}

/// 「模型与认证」步骤的数据。
///
/// 组件只读这份快照：探测失败时宿主传空数据，界面退化为认证指引 +
/// "Configure later"，向导仍然可以走完。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FirstTimeSetupModelAuthData {
    /// 全部 provider 的认证状态，顺序即认证指引的展示顺序。
    pub providers: Vec<FirstTimeSetupProvider>,
    /// 可用模型；为空时该步骤展示认证指引而不是模型列表。
    pub models: Vec<FirstTimeSetupModelOption>,
}

impl FirstTimeSetupModelAuthData {
    /// 已认证 provider 的展示名（按注入顺序）。
    fn authenticated_provider_names(&self) -> Vec<&str> {
        self.providers
            .iter()
            .filter(|provider| provider.authenticated)
            .map(|provider| provider.name.as_str())
            .collect()
    }

    /// 未认证 provider 的认证指引：每行一个 provider，给出环境变量名或 `/login`。
    ///
    /// 两者都没有的 provider（例如只接受 ambient 凭据）无法给出可执行指引，直接省略。
    fn auth_guidance_lines(&self) -> Vec<String> {
        self.providers
            .iter()
            .filter(|provider| !provider.authenticated)
            .filter_map(|provider| {
                let login_hint = provider.supports_login.then_some("/login");
                match (provider.env_vars.is_empty(), login_hint) {
                    (false, Some(login)) => Some(format!(
                        "  {}: set {} (or {login})",
                        provider.name,
                        provider.env_vars.join(" or ")
                    )),
                    (false, None) => Some(format!(
                        "  {}: set {}",
                        provider.name,
                        provider.env_vars.join(" or ")
                    )),
                    (true, Some(login)) => Some(format!("  {}: {login}", provider.name)),
                    (true, None) => None,
                }
            })
            .collect()
    }
}

/// `FirstTimeSetupOptions`：构造对话框时注入的回调与模型/认证数据。
///
/// 回调由组件持有并在 `handle_input` 中同步执行；组件不会捕获 panic，也不会在回调返回后
/// 再校验状态。每个回调都可能被多次调用（`on_theme_preview` 每次真正移动都调用一次），
/// 因此实现方需要自行处理重复调用。
pub struct FirstTimeSetupOptions {
    /// 主题高亮移动时预览（必填）。参数是新的主题名（`"system"` / `"dark"` / `"light"`），
    /// 仅在 `theme_index` 实际发生变化时调用。
    pub on_theme_preview: Box<dyn FnMut(&str)>,
    /// 提交结果：只在 `Analytics` 步骤按下确认键时调用，参数是最终选择。
    pub on_submit: Box<dyn FnMut(FirstTimeSetupResult)>,
    /// 取消（跳过设置）：任意步骤按下取消键时调用，无参数。
    pub on_cancel: Box<dyn FnMut()>,
    /// 「模型与认证」步骤的数据；宿主探测不到任何 provider/模型时传
    /// [`FirstTimeSetupModelAuthData::default`]。
    pub model_auth: FirstTimeSetupModelAuthData,
}

/// `THEME_OPTIONS`（**【逐字】**）。
fn theme_options() -> [(String, &'static str); 3] {
    [
        (
            SYSTEM_THEME_NAME.to_string(),
            "System (matches your terminal colors)",
        ),
        ("dark".to_string(), "Dark"),
        ("light".to_string(), "Light"),
    ]
}

/// `ANALYTICS_OPTIONS`（**【逐字】**）。
const ANALYTICS_OPTIONS: [(bool, &str); 2] =
    [(true, "Share anonymous usage data"), (false, "Don't share")];

/// `SETUP_LOGO_LINES`。
const SETUP_LOGO_LINES: [&str; 4] = ["██████", "██  ██", "████  ██", "██    ██"];

/// 四行段落（单个 `Text`，`\n` 分隔；**【逐字】**）。
const ANALYTICS_PARAGRAPH: &str = "Opting in stores a tracking identifier in settings.json and enables anonymous\nusage analytics. This helps us to better debug, reproduce, and resolve issues\nand bugs within Kiana. You can observe what is shared using /privacy and make\nchanges anytime in settings.json.";

/// 模型列表的可见窗口行数：可用模型可能上百个，只渲染选中项附近的一段。
const MODEL_LIST_ROWS: usize = 10;

/// 认证指引的可见窗口行数：provider 可能有几十个，只渲染一段，按 ↑/↓ 滚动。
const GUIDANCE_ROWS: usize = 8;

/// 对话框所处的步骤；只前进不后退（`Theme → ModelAuth → Analytics`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// 主题选择，界面显示 3 个选项，`theme_index` 有效。
    Theme,
    /// 模型与认证：可用模型非空时 `model_index` 有效，否则展示认证指引。
    ModelAuth,
    /// 匿名用量选择，界面显示 2 个选项，`analytics_index` 有效。
    Analytics,
}

/// 列表可见窗口：返回 `(start, end)`，窗口长度不超过 `rows`，并让 `selected` 落在窗口内。
///
/// `len <= rows` 时返回整个列表；否则窗口尽量以 `selected` 居中，并 clamp 到列表两端。
fn window_bounds(len: usize, selected: usize, rows: usize) -> (usize, usize) {
    if len <= rows {
        return (0, len);
    }
    let start = selected.saturating_sub(rows / 2).min(len - rows);
    (start, start + rows)
}

/// 滚动式窗口：`offset` 直接作为窗口起点（用于不需要选中态的认证指引）。
fn scroll_window_bounds(len: usize, offset: usize, rows: usize) -> (usize, usize) {
    let start = offset.min(len.saturating_sub(rows));
    (start, (start + rows).min(len))
}

/// 首次启动设置对话框（TS `class FirstTimeSetupComponent extends Container`）。
///
/// 组合而非继承：内部持有一个 `Container` 子树，`render` 直接转发给它。`update()` 会在
/// 每次状态变化后清空并重建子树，所以 `container` 里的组件实例每帧都可能是新的。
/// 选择状态保存在本结构体（`step` / `theme_index` / `model_index` / `analytics_index`），
/// 重建不会丢失。
pub struct FirstTimeSetupComponent {
    container: Container,
    step: Step,
    theme_index: usize,
    /// 模型列表高亮；`selected_model` 是确认时记下的最终下标（取消/稍后配置为 `None`）。
    model_index: usize,
    selected_model: Option<usize>,
    /// 认证指引的滚动偏移（仅在无可用模型、指引超过窗口时使用）。
    guidance_scroll: usize,
    analytics_index: usize,
    options: FirstTimeSetupOptions,
}

impl FirstTimeSetupComponent {
    /// TS `constructor(options)`。
    ///
    /// 初始状态为 `Theme`、`theme_index = 0`（`system`）、`analytics_index = 0`（分享）。
    /// 构造末尾立即调用一次 `update()`，因此 `new` 返回后无需额外渲染即可拿到完整对话框。
    pub fn new(options: FirstTimeSetupOptions) -> Self {
        let mut component = FirstTimeSetupComponent {
            container: Container::new(),
            step: Step::Theme,
            theme_index: 0,
            model_index: 0,
            selected_model: None,
            guidance_scroll: 0,
            analytics_index: 0,
            options,
        };
        component.update();
        component
    }

    /// 当前步骤（`"theme"` / `"model"` / `"analytics"`；当前仓库内无调用方，仅供内省）。
    pub fn step_name(&self) -> &'static str {
        match self.step {
            Step::Theme => "theme",
            Step::ModelAuth => "model",
            Step::Analytics => "analytics",
        }
    }

    /// 当前主题下标（`0..=2`，对应 `theme_options()` 的三项）。
    pub fn theme_index(&self) -> usize {
        self.theme_index
    }

    /// 当前模型高亮下标；无可用模型时恒为 `0`（此时列表只有 "Configure later"）。
    pub fn model_index(&self) -> usize {
        self.model_index
    }

    /// 当前 analytics 下标（`0` = 分享，`1` = 不分享）。
    pub fn analytics_index(&self) -> usize {
        self.analytics_index
    }

    /// 认证指引当前的滚动偏移。
    pub fn guidance_scroll(&self) -> usize {
        self.guidance_scroll
    }

    /// 重建整个子树：外框 → logo → 欢迎语 → 当前步骤的内容 → 提示行 → 外框。
    ///
    /// 每次调用先 `clear()`，因此不会出现旧步骤的残留组件。选中项用 `→ ` 前缀和 Accent
    /// 颜色标记；未选中项用两个空格对齐。主题预览要求整棵树重新着色，所以这里选择整树
    /// 重建而不是局部更新。
    fn update(&mut self) {
        self.container.clear();
        self.container.add_child(Box::new(DynamicBorder::default()));
        self.container.add_child(Box::new(Spacer::new()));
        self.container.add_child(Box::new(Text::with_padding(
            fg(ThemeColor::Accent, &SETUP_LOGO_LINES.join("\n")),
            1,
            0,
        )));
        self.container.add_child(Box::new(Spacer::new()));
        self.container.add_child(Box::new(Text::with_padding(
            fg(
                ThemeColor::Accent,
                &bold(&format!("Welcome to {APP_NAME}, the minimal coding agent.")),
            ),
            1,
            0,
        )));
        self.container.add_child(Box::new(Spacer::new()));

        match self.step {
            Step::Theme => {
                self.container.add_child(Box::new(Text::with_padding(
                    fg(ThemeColor::Text, "Pick a theme."),
                    1,
                    0,
                )));
                self.container.add_child(Box::new(Spacer::new()));
                let labels: Vec<String> = theme_options()
                    .iter()
                    .map(|(_, label)| (*label).to_string())
                    .collect();
                self.add_option_list(&labels, self.theme_index);
            }
            Step::ModelAuth => {
                self.add_model_auth_step();
            }
            Step::Analytics => {
                self.container.add_child(Box::new(Text::with_padding(
                    fg(ThemeColor::Text, "Opt-in to anonymous usage data sharing?"),
                    1,
                    0,
                )));
                self.container.add_child(Box::new(Text::with_padding(
                    fg(ThemeColor::Muted, ANALYTICS_PARAGRAPH),
                    1,
                    0,
                )));
                self.container.add_child(Box::new(Spacer::new()));
                let labels: Vec<String> = ANALYTICS_OPTIONS
                    .iter()
                    .map(|(_, label)| (*label).to_string())
                    .collect();
                self.add_option_list(&labels, self.analytics_index);
            }
        }

        self.container.add_child(Box::new(Spacer::new()));
        let (navigation, confirm_label) = match self.step {
            Step::Theme => ("navigate", "continue"),
            Step::ModelAuth => (
                if self.model_auth_step_scrolls() {
                    "scroll"
                } else {
                    "navigate"
                },
                "continue",
            ),
            Step::Analytics => ("navigate", "finish"),
        };
        let hint = raw_key_hint("↑↓", navigation)
            + "  "
            + &key_hint("tui.select.confirm", confirm_label)
            + "  "
            + &key_hint("tui.select.cancel", "skip setup");
        self.container
            .add_child(Box::new(Text::with_padding(hint, 1, 0)));
        self.container.add_child(Box::new(Spacer::new()));
        self.container.add_child(Box::new(DynamicBorder::default()));
    }

    /// 「模型与认证」步骤的内容。
    ///
    /// 有可用模型：标题 + 已认证 provider 列表 + 模型选项（窗口化）。
    /// 无可用模型：标题 + 说明 + 唯一的 "Configure later" + 认证指引（窗口化）+
    /// 复用的 `/login` 帮助文案。
    fn add_model_auth_step(&mut self) {
        let authenticated = self.options.model_auth.authenticated_provider_names();
        if self.options.model_auth.models.is_empty() {
            self.container.add_child(Box::new(Text::with_padding(
                fg(ThemeColor::Text, "Set up a model provider."),
                1,
                0,
            )));
            self.container.add_child(Box::new(Text::with_padding(
                fg(
                    ThemeColor::Muted,
                    if authenticated.is_empty() {
                        "No authenticated provider was detected. Configure one with an environment\nvariable or /login, then restart; or continue and configure it later."
                    } else {
                        "No models are available yet. Check the provider credentials and model catalog;\nor continue and configure a model later."
                    },
                ),
                1,
                0,
            )));
            if !authenticated.is_empty() {
                self.container.add_child(Box::new(Text::with_padding(
                    fg(
                        ThemeColor::Muted,
                        &format!("Authenticated providers: {}", authenticated.join(", ")),
                    ),
                    1,
                    0,
                )));
            }
            self.container.add_child(Box::new(Spacer::new()));
            self.add_option_list(&["Configure later".to_string()], 0);

            let guidance = self.options.model_auth.auth_guidance_lines();
            if !guidance.is_empty() {
                self.container.add_child(Box::new(Spacer::new()));
                self.container.add_child(Box::new(Text::with_padding(
                    fg(ThemeColor::Muted, "Provider authentication:"),
                    1,
                    0,
                )));
                let (start, end) =
                    scroll_window_bounds(guidance.len(), self.guidance_scroll, GUIDANCE_ROWS);
                for line in &guidance[start..end] {
                    self.container.add_child(Box::new(Text::with_padding(
                        fg(ThemeColor::Muted, line),
                        1,
                        0,
                    )));
                }
                if guidance.len() > GUIDANCE_ROWS {
                    self.container.add_child(Box::new(Text::with_padding(
                        fg(
                            ThemeColor::Muted,
                            &format!(
                                "Showing {}-{} of {} providers",
                                start + 1,
                                end,
                                guidance.len()
                            ),
                        ),
                        1,
                        0,
                    )));
                }
            }
            self.container.add_child(Box::new(Spacer::new()));
            self.container.add_child(Box::new(Text::with_padding(
                fg(
                    ThemeColor::Muted,
                    &kiana_config::auth_guidance::get_provider_login_help(),
                ),
                1,
                0,
            )));
        } else {
            self.container.add_child(Box::new(Text::with_padding(
                fg(ThemeColor::Text, "Choose a default model."),
                1,
                0,
            )));
            if !authenticated.is_empty() {
                self.container.add_child(Box::new(Text::with_padding(
                    fg(
                        ThemeColor::Muted,
                        &format!("Authenticated providers: {}", authenticated.join(", ")),
                    ),
                    1,
                    0,
                )));
            }
            self.container.add_child(Box::new(Spacer::new()));
            let labels: Vec<String> = self
                .options
                .model_auth
                .models
                .iter()
                .map(|model| model.label.clone())
                .collect();
            let (start, end) = window_bounds(labels.len(), self.model_index, MODEL_LIST_ROWS);
            self.add_option_list(&labels[start..end], self.model_index - start);
        }
    }

    /// 「模型与认证」步骤的 ↑/↓ 是否滚动认证指引（无模型且指引超过窗口）。
    fn model_auth_step_scrolls(&self) -> bool {
        self.step == Step::ModelAuth
            && self.options.model_auth.models.is_empty()
            && self.options.model_auth.auth_guidance_lines().len() > GUIDANCE_ROWS
    }

    /// 把一组标签按顺序加为单行文本，`selected_index` 那一项高亮。
    ///
    /// 所有选项用相同的左右内边距（1 列），高亮项多出的 `→ ` 前缀由未选中项的等宽空格
    /// 前缀抵消，因此切换高亮不会让文字左右跳动。
    fn add_option_list(&mut self, labels: &[String], selected_index: usize) {
        for (index, label) in labels.iter().enumerate() {
            let is_selected = index == selected_index;
            let prefix = if is_selected {
                fg(ThemeColor::Accent, "→ ")
            } else {
                "  ".to_string()
            };
            let label = if is_selected {
                fg(ThemeColor::Accent, label)
            } else {
                fg(ThemeColor::Text, label)
            };
            self.container.add_child(Box::new(Text::with_padding(
                format!("{prefix}{label}"),
                1,
                0,
            )));
        }
    }

    /// 按 `delta`（当前只传入 -1/+1）移动当前步骤的高亮项。
    ///
    /// clamp 而非环绕：在首项继续向上、在末项继续向下都停在原地。主题项只有下标真的
    /// 变化时才触发 `on_theme_preview` 并重建；analytics 项不触发预览；模型项只移动高亮，
    /// 无可用模型时改为滚动认证指引。无论是否移动，末尾都会 `update()`（clamp 后重绘的
    /// 结果与之前相同）。
    fn move_selection(&mut self, delta: i64) {
        match self.step {
            Step::Theme => {
                let next = (self.theme_index as i64 + delta).clamp(0, 2) as usize;
                if next != self.theme_index {
                    self.theme_index = next;
                    let preview = theme_options()[self.theme_index].0.clone();
                    (self.options.on_theme_preview)(&preview);
                }
            }
            Step::ModelAuth => {
                if self.options.model_auth.models.is_empty() {
                    let max_scroll = self
                        .options
                        .model_auth
                        .auth_guidance_lines()
                        .len()
                        .saturating_sub(GUIDANCE_ROWS);
                    self.guidance_scroll =
                        (self.guidance_scroll as i64 + delta).clamp(0, max_scroll as i64) as usize;
                } else {
                    let max_index = self.options.model_auth.models.len() - 1;
                    self.model_index =
                        (self.model_index as i64 + delta).clamp(0, max_index as i64) as usize;
                }
            }
            Step::Analytics => {
                self.analytics_index = (self.analytics_index as i64 + delta).clamp(0, 1) as usize;
            }
        }
        self.update();
    }
}

impl Component for FirstTimeSetupComponent {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.container.render(width)
    }

    fn handle_input(&mut self, key_data: &str) {
        let kb = get_keybindings();
        // 方向键先看可配置键位绑定，再接受 vim 风格的字面 `k`/`j`（测试直接发 "j"）。
        if kb.matches(key_data, "tui.select.up") || key_data == "k" {
            self.move_selection(-1);
        } else if kb.matches(key_data, "tui.select.down") || key_data == "j" {
            self.move_selection(1);
        } else if kb.matches(key_data, "tui.select.confirm") || key_data == "\n" {
            // 确认键按步骤推进：Theme → ModelAuth 记下模型选择（或稍后配置）→
            // Analytics 才真正提交。
            match self.step {
                Step::Theme => {
                    self.step = Step::ModelAuth;
                    self.update();
                }
                Step::ModelAuth => {
                    self.selected_model = if self.options.model_auth.models.is_empty() {
                        None
                    } else {
                        Some(self.model_index)
                    };
                    self.step = Step::Analytics;
                    self.update();
                }
                Step::Analytics => {
                    let (default_provider, default_model) = self
                        .selected_model
                        .and_then(|index| self.options.model_auth.models.get(index))
                        .map(|model| (Some(model.provider.clone()), Some(model.model_id.clone())))
                        .unwrap_or((None, None));
                    let result = FirstTimeSetupResult {
                        theme: theme_options()[self.theme_index].0.clone(),
                        share_analytics: ANALYTICS_OPTIONS[self.analytics_index].0,
                        default_provider,
                        default_model,
                    };
                    (self.options.on_submit)(result);
                }
            }
        } else if kb.matches(key_data, "tui.select.cancel") {
            // 只通知调用方跳过设置；本组件不重置状态，也不自行从父容器移除。
            (self.options.on_cancel)();
        }
    }

    fn handles_input(&self) -> bool {
        true
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }

    fn container_children(&self) -> Option<&[Box<dyn Component>]> {
        Some(&self.container.children)
    }

    fn container_children_mut(&mut self) -> Option<&mut Vec<Box<dyn Component>>> {
        Some(&mut self.container.children)
    }

    /// TS：`invalidate() { this.update(); super.invalidate(); }`（**先重建再 super**）。
    fn invalidate(&mut self) {
        self.update();
        self.container.invalidate();
    }
}
