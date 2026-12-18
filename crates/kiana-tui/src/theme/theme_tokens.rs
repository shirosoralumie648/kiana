//! 主题 token 元数据，含冻结的 56 个旧 token、8 个驾驶舱 token 与追加的 14 个 Radiance token。
//!
//! TS: `packages/coding-agent/src/modes/interactive/theme/theme-tokens.ts`（121 行）。
//!
//! 声明顺序是**冻结的**：它是 [`ThemeToken::ALL`] 与 [`THEME_TOKENS`] 的下标基准，也是
//! 对外发布的 JSON Schema 的属性顺序。内置主题文件大体按同一顺序
//! 书写，但并不严格（dark.json/light.json 把 `selectedBg` 放在 `scrollbarTrack`/
//! `scrollbarThumb` 之前），主题校验也不要求键序；`Theme::colors` 的迭代顺序来自主题文件
//! 的键序（`Theme::new()` 先插入全部前景 token、再插入背景 token），HTML 导出的 CSS 变量
//! （`get_resolved_theme_colors()`）也沿用这个顺序，因此不能把它当作本表声明顺序的保证。
//!
//! TS 的 `defineThemeTokens()` 在模块加载时校验 fallback：目标 token 必须存在且位于同一
//! slot，否则抛 `Theme token {name} has unknown fallback {fallback}` /
//! `Theme token {name} has fallback {fallback} in a different color slot`。Rust 侧的表是
//! 编译期常量，这层校验由本模块的测试 `tests::fallbacks_are_known_and_in_the_same_slot`
//! 保证（同样的两条不变量；该测试模块只在 `cfg(test)` 下编译，故此处用行内代码而非链接）。
//!
//! TS 的类型层把 56 个 token 拆成 `ThemeColor`（foreground）与 `ThemeBg`（background）：
//! 这里用两个独立枚举表达，`ThemeColor::from_token` / `ThemeBg::from_token` 是运行时
//! 的 slot 检查入口。
//!
//! # 单一事实来源与生成方式
//!
//! `define_theme_tokens!` 同时生成枚举、名称、slot 和 [`THEME_TOKENS`] 描述符。新增 token
//! 时追加到该表和对应的 `define_theme_color!`（前景）或 `define_theme_bg!`（背景）表。
//!
//! 测试 `descriptors_follow_the_token_declaration_order` 逐项核对 [`THEME_TOKENS`] 与
//! [`ThemeToken::ALL`] 的 slot/name 一致，`theme_color_and_bg_partition_every_token`
//! 核对两个子枚举恰好覆盖全部 token。
//!
//! # fallback 的解析方式与约束
//!
//! `fallback` 只在主题文件省略该 token 时使用：`theme.rs` 的
//! `with_theme_token_fallbacks()` 按 [`THEME_TOKENS`] 声明顺序**单次遍历**，缺失项取
//! fallback token 已解析的值；fallback 也缺失时报
//! `Theme token <name> has unresolved fallback <fallback>`（`theme_schema` 在更早的校验
//! 阶段也会检查同样的条件）。
//!
//! 当前 fallback 目标都是必填 token（`fallback: None`）。如果目标本身可选，它必须在表中
//! 先于引用方，以便单次遍历能补全两者。
//!
//! # 运行时消费者
//!
//! - `theme.rs`：补全 fallback、按 slot 拆分颜色、构造 `Theme`；
//! - `theme_schema.rs`：用 `fallback.is_none()` 生成必填属性列表，用 [`ThemeToken::ALL`]
//!   生成 `additionalProperties: false` 的已知键白名单，并校验 fallback 可解析；
//! - `description` 字段是 JSON Schema 文案的逐字镜像，本仓库当前源码中没有读取它的运行期
//!   逻辑，不要以为改渲染行为需要动它（改它属于改对外规格）。
//!
//! [`ThemeToken::ALL`]: crate::theme::theme_tokens::ThemeToken::ALL
//! [`THEME_TOKENS`]: crate::theme::theme_tokens::THEME_TOKENS
//! [`ThemeToken::NAMES`]: crate::theme::theme_tokens::ThemeToken::NAMES

/// TS: `ThemeTokenDescriptor.slot`（`"foreground" | "background"`）。
///
/// slot 是 token 的固有属性：`Theme::new()` 按它把颜色拆成前景/背景两张表，
/// [`ThemeColor`] / [`ThemeBg`] 只接受对应 slot 的 token（测试
/// `theme_color_and_bg_partition_every_token` 锁定这一划分）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// `"foreground"`。
    Foreground,
    /// `"background"`。
    Background,
}

/// TS: `ThemeTokenDescriptor` —— 每个 token 的静态元数据。
///
/// [`THEME_TOKENS`] 与 [`ThemeToken::ALL`] 按下标一一对应；本结构只保存与具体主题无关的
/// 规格信息（slot、schema 描述、fallback），实际颜色在 `Theme` 实例里。
#[derive(Debug, Clone, Copy)]
pub struct ThemeTokenDescriptor {
    /// Token 所属的颜色槽。
    pub slot: Slot,
    /// 发布到 JSON Schema 的描述（逐字，见 spec §2.1）。
    ///
    /// 本仓库没有读取它来渲染的代码；它的用途是保持对外发布的 schema 文案与 TS 规格一致。
    pub description: &'static str,
    /// 主题文件省略该 token 时使用的 token（`Type.Optional` 的来源）。
    ///
    /// `None` 表示必填：`theme_schema` 用它生成 `required` 列表。
    pub fallback: Option<ThemeToken>,
}

// 枚举与描述符共用同一份清单。
macro_rules! define_theme_tokens {
    ( $( $variant:ident => $name:literal : $slot:ident,
        $description:literal, $fallback:expr; )* ) => {
        /// TS: `type ThemeToken = keyof typeof THEME_TOKENS`。
        ///
        /// 变体声明顺序 == [`THEME_TOKENS`] 数组顺序 == schema 的属性顺序；主题文件只需
        /// 覆盖同一个 token 集合，键序不受约束。
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum ThemeToken {
            $(
                #[doc = concat!("TS: `THEME_TOKENS[\"", $name, "\"]`。")]
                $variant,
            )*
        }

        /// Token descriptors in the same order as [`ThemeToken::ALL`].
        ///
        /// A token with `fallback: None` is required in a complete theme document.
        pub const THEME_TOKENS: [ThemeTokenDescriptor; 78] = [
            $( ThemeTokenDescriptor {
                slot: Slot::$slot,
                description: $description,
                fallback: $fallback,
            }, )*
        ];

        impl ThemeToken {
            /// 全部 78 个 token，声明顺序（56 旧 + 8 驾驶舱 + 14 Radiance）。
            ///
            /// 与 [`THEME_TOKENS`] 的下标一一对应（测试保证）。
            pub const ALL: [ThemeToken; 78] = [ $( ThemeToken::$variant, )* ];

            /// 全部 78 个 token 的名字，声明顺序（TS: `Object.keys(THEME_TOKENS)`）。
            pub const NAMES: [&'static str; 78] = [ $( $name, )* ];

            /// TS: `Object.keys(THEME_TOKENS)` 里的键名。
            pub const fn as_str(self) -> &'static str {
                match self { $( ThemeToken::$variant => $name, )* }
            }

            /// TS: `THEME_TOKENS[name].slot`。
            pub const fn slot(self) -> Slot {
                match self { $( ThemeToken::$variant => Slot::$slot, )* }
            }

            /// 该 token 是否是 background token（TS: `slot === "background"`）。
            pub const fn is_background(self) -> bool {
                matches!(self.slot(), Slot::Background)
            }

            /// TS: `THEME_TOKENS[name] !== undefined` 的名字查找。
            ///
            /// 名字是 port 规格的一部分（对应 TS 的 `name in THEME_TOKENS`），因此不用
            /// `std::str::FromStr`。任意 slot 的名字都返回 `Some`；需要按槽位过滤时用
            /// [`ThemeColor::from_token`] / [`ThemeBg::from_token`]。
            #[allow(clippy::should_implement_trait)]
            pub fn from_str(name: &str) -> Option<ThemeToken> {
                match name { $( $name => Some(ThemeToken::$variant), )* _ => None }
            }
        }

        impl std::fmt::Display for ThemeToken {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

define_theme_tokens! {
    Accent => "accent": Foreground,
        "Primary accent color (logo, selected items, cursor)", None;
    Border => "border": Foreground,
        "Normal borders", None;
    BorderAccent => "borderAccent": Foreground,
        "Highlighted borders", None;
    BorderMuted => "borderMuted": Foreground,
        "Subtle borders", None;
    Success => "success": Foreground,
        "Success states", None;
    Error => "error": Foreground,
        "Error states", None;
    Warning => "warning": Foreground,
        "Warning states", None;
    Muted => "muted": Foreground,
        "Secondary/dimmed text", None;
    Dim => "dim": Foreground,
        "Very dimmed text (more subtle than muted)", None;
    Text => "text": Foreground,
        "Default text color (usually empty string)", None;
    ThinkingText => "thinkingText": Foreground,
        "Thinking block text color", None;
    ScrollbarTrack => "scrollbarTrack": Foreground,
        "Fullscreen scrollbar track foreground (falls back to muted when omitted)", Some(ThemeToken::Muted);
    ScrollbarThumb => "scrollbarThumb": Foreground,
        "Fullscreen scrollbar thumb foreground (falls back to text when omitted)", Some(ThemeToken::Text);
    SelectedBg => "selectedBg": Background,
        "Selected item background", None;
    SearchMatchBg => "searchMatchBg": Background,
        "Transcript search match background and current-match text (falls back to selectedBg when omitted)", Some(ThemeToken::SelectedBg);
    SearchMatchText => "searchMatchText": Foreground,
        "Transcript search match text and current-match background (falls back to text when omitted)", Some(ThemeToken::Text);
    UserMessageBg => "userMessageBg": Background,
        "User message background", None;
    UserMessageText => "userMessageText": Foreground,
        "User message text color", None;
    CustomMessageBg => "customMessageBg": Background,
        "Custom message background (hook-injected messages)", None;
    CustomMessageText => "customMessageText": Foreground,
        "Custom message text color", None;
    CustomMessageLabel => "customMessageLabel": Foreground,
        "Custom message type label color", None;
    ToolPendingBg => "toolPendingBg": Background,
        "Tool execution box (pending state)", None;
    ToolSuccessBg => "toolSuccessBg": Background,
        "Tool execution box (success state)", None;
    ToolErrorBg => "toolErrorBg": Background,
        "Tool execution box (error state)", None;
    ToolTitle => "toolTitle": Foreground,
        "Tool execution box title color", None;
    ToolOutput => "toolOutput": Foreground,
        "Tool execution box output text color", None;
    MdHeading => "mdHeading": Foreground,
        "Markdown heading text", None;
    MdLink => "mdLink": Foreground,
        "Markdown link text", None;
    MdLinkUrl => "mdLinkUrl": Foreground,
        "Markdown link URL", None;
    MdCode => "mdCode": Foreground,
        "Markdown inline code", None;
    MdCodeBlock => "mdCodeBlock": Foreground,
        "Markdown code block content", None;
    MdCodeBlockBorder => "mdCodeBlockBorder": Foreground,
        "Markdown code block fences", None;
    MdQuote => "mdQuote": Foreground,
        "Markdown blockquote text", None;
    MdQuoteBorder => "mdQuoteBorder": Foreground,
        "Markdown blockquote border", None;
    MdHr => "mdHr": Foreground,
        "Markdown horizontal rule", None;
    MdListBullet => "mdListBullet": Foreground,
        "Markdown list bullets/numbers", None;
    ToolDiffAdded => "toolDiffAdded": Foreground,
        "Added lines in tool diffs", None;
    ToolDiffRemoved => "toolDiffRemoved": Foreground,
        "Removed lines in tool diffs", None;
    ToolDiffContext => "toolDiffContext": Foreground,
        "Context lines in tool diffs", None;
    SyntaxComment => "syntaxComment": Foreground,
        "Syntax highlighting: comments", None;
    SyntaxKeyword => "syntaxKeyword": Foreground,
        "Syntax highlighting: keywords", None;
    SyntaxFunction => "syntaxFunction": Foreground,
        "Syntax highlighting: function names", None;
    SyntaxVariable => "syntaxVariable": Foreground,
        "Syntax highlighting: variable names", None;
    SyntaxString => "syntaxString": Foreground,
        "Syntax highlighting: string literals", None;
    SyntaxNumber => "syntaxNumber": Foreground,
        "Syntax highlighting: number literals", None;
    SyntaxType => "syntaxType": Foreground,
        "Syntax highlighting: type names", None;
    SyntaxOperator => "syntaxOperator": Foreground,
        "Syntax highlighting: operators", None;
    SyntaxPunctuation => "syntaxPunctuation": Foreground,
        "Syntax highlighting: punctuation", None;
    ThinkingOff => "thinkingOff": Foreground,
        "Thinking level border: off", None;
    ThinkingMinimal => "thinkingMinimal": Foreground,
        "Thinking level border: minimal", None;
    ThinkingLow => "thinkingLow": Foreground,
        "Thinking level border: low", None;
    ThinkingMedium => "thinkingMedium": Foreground,
        "Thinking level border: medium", None;
    ThinkingHigh => "thinkingHigh": Foreground,
        "Thinking level border: high", None;
    ThinkingXhigh => "thinkingXhigh": Foreground,
        "Thinking level border: xhigh", None;
    ThinkingMax => "thinkingMax": Foreground,
        "Thinking level border: max (falls back to thinkingXhigh when omitted)", Some(ThemeToken::ThinkingXhigh);
    BashMode => "bashMode": Foreground,
        "Editor border color in bash mode", None;
    // Cockpit tokens extend the frozen 56-entry prefix.
    IslandBg => "islandBg": Background,
        "Background for islands and the inspector", Some(ThemeToken::SelectedBg);
    PulseBg => "pulseBg": Background,
        "Background for the mission pulse strip", Some(ThemeToken::SelectedBg);
    DecisionAccent => "decisionAccent": Foreground,
        "Decision card title and border accent", Some(ThemeToken::Accent);
    DecisionBg => "decisionBg": Background,
        "Background for decision cards", Some(ThemeToken::SelectedBg);
    ExecCellMuted => "execCellMuted": Foreground,
        "Summary text for collapsed execution cells", Some(ThemeToken::Muted);
    VerifyPassed => "verifyPassed": Foreground,
        "Status text for passed verification", Some(ThemeToken::Success);
    VerifyPending => "verifyPending": Foreground,
        "Status text for pending verification or approval", Some(ThemeToken::Warning);
    StaleBadge => "staleBadge": Foreground,
        "Badge text for stale evidence or file references", Some(ThemeToken::Warning);
    // Radiance tokens extend the frozen 64-entry (56 legacy + 8 cockpit) prefix.
    RadianceCanvasBg => "radianceCanvasBg": Background,
        "Radiance primary viewport canvas background", Some(ThemeToken::SelectedBg);
    RadianceSurfaceBg => "radianceSurfaceBg": Background,
        "Radiance elevated card and drawer surface background", Some(ThemeToken::SelectedBg);
    RadianceSurfaceMutedBg => "radianceSurfaceMutedBg": Background,
        "Radiance recessed surface, chip, and secondary bar background", Some(ThemeToken::SelectedBg);
    RadianceBrandTintBg => "radianceBrandTintBg": Background,
        "Radiance focused row and active brand selection background", Some(ThemeToken::SelectedBg);
    RadianceBrand => "radianceBrand": Foreground,
        "Radiance primary brand text and active indicator foreground", Some(ThemeToken::Accent);
    RadianceSky => "radianceSky": Foreground,
        "Radiance informational, link, and live-stream foreground", Some(ThemeToken::Accent);
    RadianceAgent => "radianceAgent": Foreground,
        "Radiance agent reasoning, subagent, and Work orchestration foreground", Some(ThemeToken::Accent);
    RadianceTextSecondary => "radianceTextSecondary": Foreground,
        "Radiance WCAG AA secondary text foreground across all surfaces", Some(ThemeToken::Muted);
    RadianceBorderInteractive => "radianceBorderInteractive": Foreground,
        "Radiance interactive input and focus boundary (>= 3.0:1)", Some(ThemeToken::BorderAccent);
    RadianceOnBrand => "radianceOnBrand": Foreground,
        "Radiance foreground rendered over solid brand pill or CTA", Some(ThemeToken::Text);
    RadianceGradientStart => "radianceGradientStart": Foreground,
        "Radiance prism gradient stop 1 (violet; decorative on Daylight)", Some(ThemeToken::Accent);
    RadianceGradientMid1 => "radianceGradientMid1": Foreground,
        "Radiance prism gradient stop 2 (indigo; decorative on Daylight)", Some(ThemeToken::Accent);
    RadianceGradientMid2 => "radianceGradientMid2": Foreground,
        "Radiance prism gradient stop 3 (sky; decorative on Daylight)", Some(ThemeToken::Accent);
    RadianceGradientEnd => "radianceGradientEnd": Foreground,
        "Radiance prism gradient stop 4 (mint; decorative on Daylight)", Some(ThemeToken::Success);
}

impl ThemeToken {
    const fn in_range(self, first: Self, last: Self) -> bool {
        self as usize >= first as usize && self as usize <= last as usize
    }

    /// Whether this token belongs to the 8-entry cockpit extension (`56..=63`).
    pub const fn is_cockpit(self) -> bool {
        self.in_range(Self::IslandBg, Self::StaleBadge)
    }

    /// Whether this token belongs to the 14-entry Radiance extension (`64..=77`).
    pub const fn is_radiance(self) -> bool {
        self.in_range(Self::RadianceCanvasBg, Self::RadianceGradientEnd)
    }

    /// Whether this token extends the frozen 56-entry legacy vocabulary (`56..=77`).
    pub const fn is_extension(self) -> bool {
        self.is_cockpit() || self.is_radiance()
    }
}

/// TS: `Object.keys(THEME_TOKENS)`（78 个名字，声明顺序）。
///
/// 与 [`ThemeToken::NAMES`] 内容相同，保留这个名字是为了对应 TS 的导出名。
pub const THEME_COLOR_NAMES: [&str; 78] = ThemeToken::NAMES;

macro_rules! define_theme_color {
    ( $( $variant:ident => $token:ident : $name:literal, )* ) => {
        /// TS: `ThemeColor`（`slot === "foreground"` 的 token）。
        ///
        /// 64 个变体按 [`ThemeToken::ALL`] 中前景 token 的相对顺序排列；背景 token 用
        /// [`ThemeBg`] 表示。两个枚举的 `ALL` 合起来覆盖全部 78 个 token（测试保证）。
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum ThemeColor {
            $(
                #[doc = concat!("TS: foreground token `", $name, "`（`THEME_TOKENS[\"", $name, "\"]`）。")]
                $variant,
            )*
        }

        impl ThemeColor {
            /// 全部 foreground token，声明顺序。
            pub const ALL: [ThemeColor; 64] = [ $( ThemeColor::$variant, )* ];

            /// 对应的 [`ThemeToken`]。
            pub const fn token(self) -> ThemeToken {
                match self { $( Self::$variant => ThemeToken::$token, )* }
            }

            /// token 名（`theme.fg("accent", …)` 里的 `"accent"`）。
            pub const fn as_str(self) -> &'static str {
                match self { $( Self::$variant => $name, )* }
            }

            /// 名字 → foreground token；名字不存在或属于 background slot → `None`。
            #[allow(clippy::should_implement_trait)]
            pub fn from_str(name: &str) -> Option<Self> {
                match name { $( $name => Some(Self::$variant), )* _ => None }
            }

            /// token → foreground token；background token → `None`。
            pub const fn from_token(token: ThemeToken) -> Option<Self> {
                match token { $( ThemeToken::$token => Some(Self::$variant), )* _ => None }
            }
        }

        impl From<ThemeColor> for ThemeToken {
            fn from(value: ThemeColor) -> Self {
                value.token()
            }
        }

        impl std::fmt::Display for ThemeColor {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

define_theme_color! {
    Accent => Accent: "accent",
    Border => Border: "border",
    BorderAccent => BorderAccent: "borderAccent",
    BorderMuted => BorderMuted: "borderMuted",
    Success => Success: "success",
    Error => Error: "error",
    Warning => Warning: "warning",
    Muted => Muted: "muted",
    Dim => Dim: "dim",
    Text => Text: "text",
    ThinkingText => ThinkingText: "thinkingText",
    ScrollbarTrack => ScrollbarTrack: "scrollbarTrack",
    ScrollbarThumb => ScrollbarThumb: "scrollbarThumb",
    SearchMatchText => SearchMatchText: "searchMatchText",
    UserMessageText => UserMessageText: "userMessageText",
    CustomMessageText => CustomMessageText: "customMessageText",
    CustomMessageLabel => CustomMessageLabel: "customMessageLabel",
    ToolTitle => ToolTitle: "toolTitle",
    ToolOutput => ToolOutput: "toolOutput",
    MdHeading => MdHeading: "mdHeading",
    MdLink => MdLink: "mdLink",
    MdLinkUrl => MdLinkUrl: "mdLinkUrl",
    MdCode => MdCode: "mdCode",
    MdCodeBlock => MdCodeBlock: "mdCodeBlock",
    MdCodeBlockBorder => MdCodeBlockBorder: "mdCodeBlockBorder",
    MdQuote => MdQuote: "mdQuote",
    MdQuoteBorder => MdQuoteBorder: "mdQuoteBorder",
    MdHr => MdHr: "mdHr",
    MdListBullet => MdListBullet: "mdListBullet",
    ToolDiffAdded => ToolDiffAdded: "toolDiffAdded",
    ToolDiffRemoved => ToolDiffRemoved: "toolDiffRemoved",
    ToolDiffContext => ToolDiffContext: "toolDiffContext",
    SyntaxComment => SyntaxComment: "syntaxComment",
    SyntaxKeyword => SyntaxKeyword: "syntaxKeyword",
    SyntaxFunction => SyntaxFunction: "syntaxFunction",
    SyntaxVariable => SyntaxVariable: "syntaxVariable",
    SyntaxString => SyntaxString: "syntaxString",
    SyntaxNumber => SyntaxNumber: "syntaxNumber",
    SyntaxType => SyntaxType: "syntaxType",
    SyntaxOperator => SyntaxOperator: "syntaxOperator",
    SyntaxPunctuation => SyntaxPunctuation: "syntaxPunctuation",
    ThinkingOff => ThinkingOff: "thinkingOff",
    ThinkingMinimal => ThinkingMinimal: "thinkingMinimal",
    ThinkingLow => ThinkingLow: "thinkingLow",
    ThinkingMedium => ThinkingMedium: "thinkingMedium",
    ThinkingHigh => ThinkingHigh: "thinkingHigh",
    ThinkingXhigh => ThinkingXhigh: "thinkingXhigh",
    ThinkingMax => ThinkingMax: "thinkingMax",
    BashMode => BashMode: "bashMode",
    DecisionAccent => DecisionAccent: "decisionAccent",
    ExecCellMuted => ExecCellMuted: "execCellMuted",
    VerifyPassed => VerifyPassed: "verifyPassed",
    VerifyPending => VerifyPending: "verifyPending",
    StaleBadge => StaleBadge: "staleBadge",
    RadianceBrand => RadianceBrand: "radianceBrand",
    RadianceSky => RadianceSky: "radianceSky",
    RadianceAgent => RadianceAgent: "radianceAgent",
    RadianceTextSecondary => RadianceTextSecondary: "radianceTextSecondary",
    RadianceBorderInteractive => RadianceBorderInteractive: "radianceBorderInteractive",
    RadianceOnBrand => RadianceOnBrand: "radianceOnBrand",
    RadianceGradientStart => RadianceGradientStart: "radianceGradientStart",
    RadianceGradientMid1 => RadianceGradientMid1: "radianceGradientMid1",
    RadianceGradientMid2 => RadianceGradientMid2: "radianceGradientMid2",
    RadianceGradientEnd => RadianceGradientEnd: "radianceGradientEnd",
}

macro_rules! define_theme_bg {
    ( $( $variant:ident => $token:ident : $name:literal, )* ) => {
        /// TS: `ThemeBg`（`Exclude<ThemeToken, ThemeColor>`）。
        ///
        /// 14 个变体按 [`ThemeToken::ALL`] 中背景 token 的相对顺序排列；前景 token 用
        /// [`ThemeColor`] 表示。
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum ThemeBg {
            $(
                #[doc = concat!("TS: background token `", $name, "`（`THEME_TOKENS[\"", $name, "\"]`）。")]
                $variant,
            )*
        }

        impl ThemeBg {
            /// 全部 background token，声明顺序。
            pub const ALL: [ThemeBg; 14] = [ $( ThemeBg::$variant, )* ];

            /// 对应的 [`ThemeToken`]。
            pub const fn token(self) -> ThemeToken {
                match self { $( Self::$variant => ThemeToken::$token, )* }
            }

            /// token 名（`theme.bg("selectedBg", …)` 里的 `"selectedBg"`）。
            pub const fn as_str(self) -> &'static str {
                match self { $( Self::$variant => $name, )* }
            }

            /// 名字 → background token；名字不存在或属于 foreground slot → `None`。
            #[allow(clippy::should_implement_trait)]
            pub fn from_str(name: &str) -> Option<Self> {
                match name { $( $name => Some(Self::$variant), )* _ => None }
            }

            /// token → background token；foreground token → `None`。
            pub const fn from_token(token: ThemeToken) -> Option<Self> {
                match token { $( ThemeToken::$token => Some(Self::$variant), )* _ => None }
            }
        }

        impl From<ThemeBg> for ThemeToken {
            fn from(value: ThemeBg) -> Self {
                value.token()
            }
        }

        impl std::fmt::Display for ThemeBg {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

define_theme_bg! {
    SelectedBg => SelectedBg: "selectedBg",
    SearchMatchBg => SearchMatchBg: "searchMatchBg",
    UserMessageBg => UserMessageBg: "userMessageBg",
    CustomMessageBg => CustomMessageBg: "customMessageBg",
    ToolPendingBg => ToolPendingBg: "toolPendingBg",
    ToolSuccessBg => ToolSuccessBg: "toolSuccessBg",
    ToolErrorBg => ToolErrorBg: "toolErrorBg",
    IslandBg => IslandBg: "islandBg",
    PulseBg => PulseBg: "pulseBg",
    DecisionBg => DecisionBg: "decisionBg",
    RadianceCanvasBg => RadianceCanvasBg: "radianceCanvasBg",
    RadianceSurfaceBg => RadianceSurfaceBg: "radianceSurfaceBg",
    RadianceSurfaceMutedBg => RadianceSurfaceMutedBg: "radianceSurfaceMutedBg",
    RadianceBrandTintBg => RadianceBrandTintBg: "radianceBrandTintBg",
}

#[cfg(test)]
#[path = "theme_tokens/tests.rs"]
mod tests;
