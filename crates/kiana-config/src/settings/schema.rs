//! `core/settings-schema.ts`：`SettingsSchema` 对应的 Rust 数据模型 + 校验。
//!
//! TS 只把这份 schema 用于**生成** `schemas/settings.schema.json`；运行期读取
//! `settings.json` 时**不做** schema 校验（`ca-config-models.md` §4.1/§4.2），
//! 每个 getter 自己用 `typeof`/`Number.isSafeInteger` 等判断并回落到默认值。
//! 因此这里的结构体分两层：
//!
//! - **类型化字段**：字段名、声明顺序、JSON 名称是当前稳定契约，改动需同步 schema 与测试
//!   （声明顺序就是阶段 8 重新启用 schema 生成时的属性顺序）；
//! - **原样保留**：顶层与每个嵌套对象的 [`extra`](Settings::extra) 保存未知键，以及
//!   **类型与 schema 不符**（含显式 `null`）的已知键。反序列化不会因为某个已知字段的
//!   类型不对而失败，序列化会把原值写回，所以 `serde_json::to_value` 能还原输入
//!   （键序除外）。settings getter 需要 `String(value)` 错误文案时可以直接读原值
//!   （见 [`Settings::extra`]、[`CompactionSettings::extra`]）。
//!
//! 顶层 [`Settings`]/[`SettingsInput`] 还接受 JSON 数组：TS 的 `loadFromStorage` 只做
//! `JSON.parse` + `migrateSettings`，数组不会抛错，等价于没有已知设置的空对象
//! （`settings-manager.ts`）。
//!
//! 数字字段一律用 `f64`：TS 的 `number` 可以带小数，而部分 getter
//! （`getCompactionReserveTokens` 等）必须把 `1.5` 原样带进错误文案。
//! 写出 JSON 时数字格式由 `kiana_json`（`JSON.stringify` 语义）负责，`60.0` 写成 `60`。
//!
//! 生成的 JSON Schema 产物（`packages/coding-agent/schemas/*.json`）属于阶段 8
//! （`docs/wiki/reference/ARCHITECTURE.md` §8.25、GAPS G3.4）。字段类型由 `settings_object!` 同时用于
//! 宽松反序列化和 schema 生成，校验器共享字段表。
//!
//! # 为什么手写 serde，而不是 derive
//!
//! `derive(Deserialize)` 会在任一已知字段类型不符时让**整份** `settings.json` 解析失败，
//! 而 TS 的读取路径从不让这种情况发生。getter 各自处理类型不符的值：`??` 型 getter
//! （如 `getTransport`、`getCompactionEnabled`）原样返回，只对 `null`/`undefined` 回落
//! 默认值；另一些 getter 则按 `typeof`/白名单把非法值收紧到默认值（如 `getThemeSetting`
//! 仅在 `typeof === "string"` 时返回值，`getSessionShareDestination` 把非
//! `"gist"`/`"radius"` 的值映射成 `"auto"`，详见 `ca-config-models.md` §2.9.11）。但无论
//! 哪种，单个字段类型不符都不会让整份 `settings.json` 解析失败。`settings_object!`
//! 因此为每个设置对象生成手写实现：逐键尝试类型化，失败就保留原值；`Serialize` 再把
//! 类型化字段与未解析的原值重新拼回 JSON，保证「读进来什么，写回去还是什么」（键序除外）。
//!
//! # 一次反序列化 / 序列化经过哪些阶段
//!
//! 1. 顶层结构体（`top_level`）先把输入读成 `serde_json::Value`：对象交给 `from_map`，
//!    数组直接返回 `Default`（数组不会让迁移抛错，所有已知设置缺失），其余标量返回错误
//!    （对应 TS 迁移在 `in` 运算符处抛 TypeError）。
//! 2. `from_map` 按字段声明顺序 `shift_remove` 每个已知键：值为 `null` 或无法解析成声明
//!    类型时把原值放进 `extra`，成功则写入类型化字段。
//!    `env` 和 `profiles` 使用各自的解析规则，只保留可接受的条目。
//! 3. 已知键处理完后，剩余键（未知键）按输入顺序追加到 `extra`。嵌套对象重复同一过程，
//!    但它只接受 JSON 对象：形状不对时反序列化失败，错误由父级 `from_map` 捕获并把整个
//!    原值放进父对象的 `extra`。
//! 4. `Serialize` 先按声明顺序写已知键（`Some` 写类型化值，`None` 写 `extra` 里的原值），
//!    再按插入顺序追加 `extra` 里的未知键。输出的键序因此由结构体声明顺序与未知键插入
//!    顺序决定，与输入键序无关。
//!
//! # 注意事项
//!
//! - [`Settings::raw`] 对已解析字段返回的是**重新序列化**的 `Value`，不是输入文本。
//! - `extra` 里可能残留已被类型化字段覆盖的旧值（先解析失败、之后由 setter 赋值的场景）；
//!   `raw` 与 `Serialize` 都以类型化字段优先，残留值不会写回。
//! - [`validate_settings_schema`] 与宽松解析是两条独立路径：前者判断 TS 的
//!   `Compile(SettingsSchema).Check` 是否会接受，**不**参与运行期读取。仓库内调用它的
//!   只有 `tests/config_schemas.rs` 与 `tests/settings_migrations.rs`。
//! - 纯字符串联合枚举用 `#[serde(rename_all = ...)]` 输出 TS 字面量。未知字面量在直接
//!   反序列化该枚举时是错误；在设置对象里则由父级 `from_map` 收进 `extra`，不会让整份
//!   设置解析失败。

use indexmap::IndexMap;
use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::background::background_schema;
use super::integrations::{GitSettingsInput, IdeSettingsInput, ReviewSettingsInput, closed_object};
use super::planning::{PlanningSettingsInput, planning_schema};
use super::sandbox::SandboxSettings;
use super::shell::shell_schema;
use super::strict::{
    FieldSchema, SettingsRecord, checkpoint_retention_schema, credentials_schema, http_schema,
    validate_closed_schema, validate_known_schema,
};
use super::work_engagement::work_engagement_schema;

mod http_hooks;
mod memory;

use http_hooks::validate_http_hook_security;
pub(super) use http_hooks::{
    HOOK_TRUST_HASH_PATTERN, HTTP_HOOK_ALLOWLIST_KEYS, is_hook_trust_hash, normalized_hook_trust,
};
pub use http_hooks::{HttpHookSecuritySettings, http_hook_allowlist};
use memory::memory_schema;
pub use memory::{
    MemoryExtractionSettings, MemoryLimitsSettings, MemoryRecallSettings, MemoryScopesSettings,
    MemorySettings, MemoryWritesSettings,
};

/// `ModelThinkingLevelSchema` 派生的类型（`"off" | "minimal" | "low" | "medium" | "high" |
/// "xhigh" | "max"`）。复用 kiana-ai 的 7 值枚举，serde 表示与 TS 相同。
pub use kiana_ai::ModelThinkingLevel;
pub use kiana_ai::api::text_verbosity::TextVerbosity as TextVerbositySetting;

/// Rust 设置字段对应的 JSON schema。字面量枚举按声明顺序提供合法字符串。
pub trait FieldTypeSchema {
    fn schema() -> FieldSchema;

    fn allowed_values() -> &'static [&'static str] {
        &[]
    }
}

const TEXT_VERBOSITY_VALUES: &[&str] = &[
    TextVerbositySetting::Low.as_str(),
    TextVerbositySetting::Medium.as_str(),
    TextVerbositySetting::High.as_str(),
];

impl FieldTypeSchema for TextVerbositySetting {
    fn schema() -> FieldSchema {
        FieldSchema::enum_of(Self::allowed_values())
    }

    fn allowed_values() -> &'static [&'static str] {
        TEXT_VERBOSITY_VALUES
    }
}

impl FieldTypeSchema for u64 {
    fn schema() -> FieldSchema {
        FieldSchema::non_negative_safe_integer()
    }
}

impl FieldTypeSchema for usize {
    fn schema() -> FieldSchema {
        FieldSchema::unsigned_integer(0, usize::MAX as u64)
    }
}

impl FieldTypeSchema for String {
    fn schema() -> FieldSchema {
        FieldSchema::string()
    }
}

impl FieldTypeSchema for bool {
    fn schema() -> FieldSchema {
        FieldSchema::boolean()
    }
}

impl FieldTypeSchema for f64 {
    fn schema() -> FieldSchema {
        FieldSchema::number()
    }
}

impl<T: FieldTypeSchema> FieldTypeSchema for Vec<T> {
    fn schema() -> FieldSchema {
        FieldSchema::array(T::schema())
    }
}

impl<T: FieldTypeSchema> FieldTypeSchema for IndexMap<String, T> {
    fn schema() -> FieldSchema {
        FieldSchema::record(T::schema())
    }
}

// ---------------------------------------------------------------------------
// 原样保留的设置对象
// ---------------------------------------------------------------------------

/// 声明一个设置对象结构体：已知字段 + 原样保留的 `extra`。
///
/// 每个字段写作 `field: Type = "jsonName"`。生成的结构体字段类型是 `Option<Type>`，
/// 并实现 `Serialize`/`Deserialize`（宽松解析）、`known_keys`、`field_schema` 与 `raw`。
/// 数字范围等附加约束可用 `=> schema` 声明，且不影响宽松反序列化。
/// 可在 schema 后加 `; parser`，用字段专用解析器替代默认的原值回退。
/// 结构体名前写 `top_level` 时额外接受顶层 JSON 数组（settings.json 的 `JSON.parse`
/// 语义，见该分支注释）；嵌套对象不在此列。
///
/// 三条不变量：
///
/// - 字段的 `Option` 表示「能否类型化」，不表示「JSON 中是否存在」：键存在但值为
///   `null` 或类型不符时字段为 `None`，原值留在 `extra`；
/// - `from_map` 按声明顺序处理已知键，所以 `extra` 中先出现「类型不符的已知键」，再出现
///   「未知键」；
/// - `raw` 是 getter 回落读原值的入口：已知键优先返回类型化值，其次才是 `extra`
///   （`settings/mod.rs` 的回落 helper 都经由它；需要就地修改原始对象的 setter 例外，
///   它们直接操作 `extra`）。
macro_rules! settings_object {
    // 顶层 settings.json 对象：除 JSON 对象外还接受 JSON 数组。
    //
    // TS 的 `loadFromStorage` 只做 `JSON.parse` + `migrateSettings`：顶层数组不会抛错
    // （`"queueMode" in []` 为 false），等价于一个没有已知设置的对象；null/字符串/
    // 数字/布尔会在 `in` 处抛 TypeError。这是本类型与嵌套对象的唯一区别。
    //
    // 注意：settings-manager 的加载路径会先把顶层数组展开成下标键对象，再交给这里的
    // 反序列化（`try_load_from_storage`），所以此分支保护的是直接
    // `serde_json::from_value::<Settings>` 的调用方（`tests/config_schemas.rs`）。
    (
        top_level
        $(#[$struct_meta:meta])*
        pub struct $name:ident {
            $(
                $(#[$field_meta:meta])*
                $field:ident : $ty:ty = $key:literal $(=> $schema:expr $(; $parse:path)?)?,
            )*
        }
    ) => {
        settings_object!(@object $(#[$struct_meta])* pub struct $name [] {
            $(
                $(#[$field_meta])*
                $field : $ty = $key $(=> $schema $(; $parse)?)?,
            )*
        });

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                match Value::deserialize(deserializer)? {
                    Value::Object(map) => Ok(Self::from_map(map.into_iter().collect())),
                    Value::Array(_) => Ok(Self::default()),
                    other => Err(D::Error::custom(format!(
                        "invalid settings.json top-level value: {other}"
                    ))),
                }
            }
        }
    };

    // 普通设置对象：只接受 JSON 对象。非对象输入会让 `IndexMap` 反序列化失败，错误由
    // 父级 `from_map` 捕获并把整个原值放进父对象的 `extra`，因此嵌套字段类型不符不会
    // 让整份 settings.json 解析失败。
    (
        $(#[$struct_meta:meta])*
        pub struct $name:ident $( (required: [$($required:literal),+]) )? {
            $(
                $(#[$field_meta:meta])*
                $field:ident : $ty:ty = $key:literal $(=> $schema:expr $(; $parse:path)?)?,
            )*
        }
    ) => {
        settings_object!(@object $(#[$struct_meta])* pub struct $name [$($($required),+)?] {
            $(
                $(#[$field_meta])*
                $field : $ty = $key $(=> $schema $(; $parse)?)?,
            )*
        });

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let raw = IndexMap::<String, Value>::deserialize(deserializer)?;
                Ok(Self::from_map(raw))
            }
        }
    };

    // 公共部分：结构体、`known_keys`、`from_map`、`raw` 与 `Serialize`。
    (
        @object
        $(#[$struct_meta:meta])*
        pub struct $name:ident [$($required:literal),*] {
            $(
                $(#[$field_meta:meta])*
                $field:ident : $ty:ty = $key:literal $(=> $schema:expr $(; $parse:path)?)?,
            )*
        }
    ) => {
        $(#[$struct_meta])*
        #[derive(Debug, Clone, Default, PartialEq)]
        pub struct $name {
            $(
                $(#[$field_meta])*
                pub $field: Option<$ty>,
            )*
            /// 未知键，或类型与 schema 不符（含显式 `null`）而无法解析的已知键，原样保留。
            ///
            /// 保持插入顺序：`from_map` 先放入类型不符的已知键（声明顺序），再追加未知键
            /// （输入顺序）；`Serialize` 依赖这个顺序写回未知键。
            pub extra: IndexMap<String, Value>,
        }

        impl $name {
            /// 全部 schema 已知键（JSON 名称，声明顺序）。
            ///
            /// 顺序即结构体声明顺序（= `settings-schema.ts` 的属性顺序）：
            /// `tests/config_schemas.rs` 逐项锁定 `SettingsInput` 与 `Settings` 的键序。
            pub fn known_keys() -> &'static [&'static str] {
                &[$($key),*]
            }

            /// 由字段声明生成的类型和取值约束。
            pub fn field_schema(key: &str) -> Option<FieldSchema> {
                match key {
                    $($key => Some(settings_object!(@field_schema $ty $(=> $schema)?)),)*
                    _ => None,
                }
            }

            /// 从 JSON 对象构造。已知键按声明类型解析；解析失败（含 `null`）时原值进入
            /// [`Self::extra`]，未知键按插入顺序追加到 `extra`。
            ///
            /// 一个键的三种去向：解析成功 → 类型化字段；显式 `null` 或类型不符 → `extra`
            /// 中的原值；未知键 → 处理完已知键后按输入顺序进入 `extra`。例如
            /// `{"theme": 12}` 反序列化后 `theme == None` 且 `extra["theme"] == 12`
            /// （`tests/config_schemas.rs` 锁定）。
            pub fn from_map(mut raw: IndexMap<String, Value>) -> Self {
                let mut parsed = Self::default();
                $(
                    if let Some(raw_value) = raw.shift_remove($key) {
                        settings_object!(@parse_field parsed, $field, $ty, $key, raw_value $(, $schema $(; $parse)?)?);
                    }
                )*
                // 剩下的是未知键，保持它们在输入中的相对顺序。
                parsed.extra.extend(raw);
                parsed
            }

            /// 某个键的原始 JSON 值：已解析的字段重新序列化，未解析的键返回保留的原值。
            ///
            /// `Some(Value::Null)` 与 `None` 含义不同：前者表示键存在且原值就是 `null`，
            /// 后者表示键不存在。大多数回落 helper 把两者都当作缺省，但
            /// `timeout_setting` 会把显式 `null` 当作非法值报错（`settings/mod.rs`）。
            pub fn raw(&self, key: &str) -> Option<Value> {
                // 已知键：类型化值优先，未类型化时读 `extra` 中保留的原值。
                match key {
                    $(
                        $key => match &self.$field {
                            Some(field) => serde_json::to_value(field).ok(),
                            None => self.extra.get(key).cloned(),
                        },
                    )*
                    _ => self.extra.get(key).cloned(),
                }
            }
        }

        impl FieldTypeSchema for $name {
            fn schema() -> FieldSchema {
                let fields = [$(($key, settings_object!(@field_schema $ty $(=> $schema)?))),*];
                settings_object!(@object_schema fields [$($required),*])
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                let mut map = serializer.serialize_map(None)?;
                $(
                    // 第一阶段：已知键按声明顺序写出；`None` 时回落到 `extra` 的原值，
                    // 保证 `null` 与类型不符的键在 round-trip 中不丢失。
                    match &self.$field {
                        Some(field) => map.serialize_entry($key, field)?,
                        None => {
                            if let Some(raw) = self.extra.get($key) {
                                map.serialize_entry($key, raw)?;
                            }
                        }
                    }
                )*
                // 第二阶段：只追加未知键。已知键已在第一阶段处理（类型化值或原值），
                // 这里跳过；`extra` 中残留的旧值也因此不会重复写出。
                let known = Self::known_keys();
                for (key, raw) in &self.extra {
                    // 已知键要么已经类型化写出，要么在上面的分支按原值写出；其余是未知键。
                    if known.contains(&key.as_str()) {
                        continue;
                    }
                    map.serialize_entry(key, raw)?;
                }
                map.end()
            }
        }
    };
    (@parse_field $parsed:ident, $field:ident, $ty:ty, $key:literal, $value:ident, $schema:expr; $parse:path) => {
        $parsed.$field = $parse($value);
    };
    (@parse_field $parsed:ident, $field:ident, $ty:ty, $key:literal, $value:ident $(, $schema:expr)?) => {
        if $value.is_null() {
            $parsed.extra.insert($key.to_string(), $value);
        } else {
            match serde_json::from_value::<$ty>($value.clone()) {
                Ok(value) => $parsed.$field = Some(value),
                Err(_) => {
                    $parsed.extra.insert($key.to_string(), $value);
                }
            }
        }
    };
    (@field_schema $ty:ty) => {
        <$ty as FieldTypeSchema>::schema()
    };
    (@field_schema $ty:ty => $schema:expr) => {
        $schema
    };
    (@object_schema $fields:ident []) => {
        FieldSchema::object_open($fields)
    };
    (@object_schema $fields:ident [$($required:literal),+]) => {
        FieldSchema::object_with_required($fields, &[$($required),+])
    };
}

pub(super) use settings_object;

// ---------------------------------------------------------------------------
// 字符串字面量联合
// ---------------------------------------------------------------------------

macro_rules! settings_enum {
    (
        $(#[$enum_meta:meta])*
        pub enum $name:ident {
            $($(#[$variant_meta:meta])* $variant:ident = $value:literal,)*
        }
    ) => {
        $(#[$enum_meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                #[serde(rename = $value)]
                $variant,
            )*
        }

        impl FieldTypeSchema for $name {
            fn schema() -> FieldSchema {
                FieldSchema::enum_of(Self::allowed_values())
            }

            fn allowed_values() -> &'static [&'static str] {
                &[$($value),*]
            }
        }
    };
}

pub(super) use settings_enum;

impl FieldTypeSchema for ModelThinkingLevel {
    fn schema() -> FieldSchema {
        FieldSchema::enum_of(Self::allowed_values())
    }

    fn allowed_values() -> &'static [&'static str] {
        &kiana_ai::providers::model_schema::MODEL_THINKING_LEVELS
    }
}

settings_enum! {
    /// `transport`：`"auto" | "sse" | "websocket" | "websocket-cached"`。
    ///
    /// 旧键 `websockets`（布尔）在加载时迁移成 `websocket`/`sse`（见 `migrations`）。
    pub enum TransportSetting {
        Auto = "auto",
        Sse = "sse",
        Websocket = "websocket",
        WebsocketCached = "websocket-cached",
    }
}

settings_enum! {
    /// `sessionShareDestination`：`"auto" | "gist" | "radius"`。
    pub enum SessionShareDestination {
        Auto = "auto",
        Gist = "gist",
        Radius = "radius",
    }
}

settings_enum! {
    /// `steeringMode` / `followUpMode` / 旧 `queueMode`：`"all" | "one-at-a-time"`。
    pub enum SteeringMode {
        All = "all",
        OneAtATime = "one-at-a-time",
    }
}

settings_enum! {
    /// `defaultProjectTrust`：`"ask" | "always" | "never"`。
    ///
    /// 缺省值是 `Ask`（`#[default]`），与 `SETTINGS_DEFAULTS.default_project_trust` 一致。
    #[derive(Default)]
    pub enum DefaultProjectTrust {
        #[default]
        Ask = "ask",
        Always = "always",
        Never = "never",
    }
}

settings_enum! {
    /// `doubleEscapeAction`：`"fork" | "tree" | "none" | "rewind"`。
    pub enum DoubleEscapeAction {
        Fork = "fork",
        Tree = "tree",
        None = "none",
        Rewind = "rewind",
    }
}

settings_enum! {
    /// `treeFilterMode`：`"default" | "no-tools" | "user-only" | "labeled-only" | "all"`。
    pub enum TreeFilterMode {
        Default = "default",
        NoTools = "no-tools",
        UserOnly = "user-only",
        LabeledOnly = "labeled-only",
        All = "all",
    }
}

settings_enum! {
    /// `markdown.mermaid`：`"off" | "final" | "streaming"`。
    pub enum MermaidRenderingMode {
        Off = "off",
        Final = "final",
        Streaming = "streaming",
    }
}

settings_enum! {
    /// `codemode.mode`：`"on" | "only"`。
    pub enum CodemodeMode {
        On = "on",
        Only = "only",
    }
}

settings_enum! {
    /// `cacheWarming`：`"off" | "streaming" | "idle"`。
    pub enum CacheWarmingMode {
        Off = "off",
        Streaming = "streaming",
        Idle = "idle",
    }
}

settings_enum! {
    /// `tuiMode`：`"regular" | "fullscreen"`。
    pub enum TuiMode {
        Regular = "regular",
        Fullscreen = "fullscreen",
    }
}

settings_enum! {
    /// `fullscreenExitOutput`：`"transcript" | "resume-hint"`。
    pub enum FullscreenExitOutput {
        Transcript = "transcript",
        ResumeHint = "resume-hint",
    }
}

settings_enum! {
    /// `fullscreenScrollbar`：`"auto" | "always" | "hidden"`。
    pub enum FullscreenScrollbar {
        Auto = "auto",
        Always = "always",
        Hidden = "hidden",
    }
}

settings_enum! {
    /// `terminal.images` 的协议部分：`"kitty" | "iterm2" | "auto"`。
    ///
    /// 与 `false`（关闭）一起组成 [`TerminalImagesSetting`]；把本枚举单独用于反序列化时，
    /// `false` 不是合法值。
    pub enum TerminalImageProtocol {
        Kitty = "kitty",
        Iterm2 = "iterm2",
        Auto = "auto",
    }
}

// ---------------------------------------------------------------------------
// 混合联合（需要手写 serde：unit 变体在 untagged 表示下会序列化成 null）
// ---------------------------------------------------------------------------

/// `quietStartup`：`boolean | "header"`。
///
/// 反序列化只接受 `true`/`false` 与字符串 `"header"`；其它值返回错误（在设置对象里
/// 由 `from_map` 收进 `extra`，设置本身仍能解析）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuietStartup {
    /// `true` / `false`。
    Boolean(bool),
    /// `"header"`。
    Header,
}

impl Serialize for QuietStartup {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Boolean(value) => serializer.serialize_bool(*value),
            Self::Header => serializer.serialize_str("header"),
        }
    }
}

impl<'de> Deserialize<'de> for QuietStartup {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::Bool(value) => Ok(Self::Boolean(value)),
            Value::String(value) if value == "header" => Ok(Self::Header),
            other => Err(D::Error::custom(format!(
                "invalid quietStartup value: {other}"
            ))),
        }
    }
}

/// `boolean | "auto"`（`terminal.hyperlinks` 与 `terminal.trueColor`）。
///
/// 字符串分支只接受 `"auto"`；其它字符串或对象等值反序列化失败。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanOrAuto {
    /// `true` / `false`。
    Boolean(bool),
    /// `"auto"`。
    Auto,
}

impl Serialize for BooleanOrAuto {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Boolean(value) => serializer.serialize_bool(*value),
            Self::Auto => serializer.serialize_str("auto"),
        }
    }
}

impl<'de> Deserialize<'de> for BooleanOrAuto {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::Bool(value) => Ok(Self::Boolean(value)),
            Value::String(value) if value == "auto" => Ok(Self::Auto),
            other => Err(D::Error::custom(format!(
                "invalid boolean-or-auto value: {other}"
            ))),
        }
    }
}

/// `terminal.images`：`"kitty" | "iterm2" | "auto" | false`。
///
/// 只接受 `false` 作为布尔值：`true` 不是合法取值（`tests/config_schemas.rs` 锁定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalImagesSetting {
    /// `"kitty" | "iterm2" | "auto"`。
    Protocol(TerminalImageProtocol),
    /// `false`（关闭图片）。
    Disabled,
}

impl Serialize for TerminalImagesSetting {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Protocol(protocol) => protocol.serialize(serializer),
            Self::Disabled => serializer.serialize_bool(false),
        }
    }
}

impl<'de> Deserialize<'de> for TerminalImagesSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::Bool(false) => Ok(Self::Disabled),
            Value::String(value) => match value.as_str() {
                "kitty" => Ok(Self::Protocol(TerminalImageProtocol::Kitty)),
                "iterm2" => Ok(Self::Protocol(TerminalImageProtocol::Iterm2)),
                "auto" => Ok(Self::Protocol(TerminalImageProtocol::Auto)),
                _ => Err(D::Error::custom(format!(
                    "invalid terminal images value: {value:?}"
                ))),
            },
            other => Err(D::Error::custom(format!(
                "invalid terminal images value: {other}"
            ))),
        }
    }
}

/// 超时设置：`number | "disabled"`（`httpIdleTimeoutMs`、`websocketConnectTimeoutMs`）。
///
/// 反序列化接受任意 JSON 数字（包括负数与小数）：运行期不校验 schema，
/// `parseHttpIdleTimeoutMs` 在 getter 里负责判定并给出逐字错误。
///
/// 校验器 [`validate_settings_schema`] 另要求数字 `>= 0`，
/// 因此「能反序列化」不等于「schema 接受」。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimeoutSetting {
    /// `"disabled"`。
    Disabled,
    /// 毫秒数。
    Millis(f64),
}

impl Serialize for TimeoutSetting {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Disabled => serializer.serialize_str("disabled"),
            Self::Millis(value) => serializer.serialize_f64(*value),
        }
    }
}

impl<'de> Deserialize<'de> for TimeoutSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::String(value) if value == "disabled" => Ok(Self::Disabled),
            Value::Number(value) => value
                .as_f64()
                .map(Self::Millis)
                .ok_or_else(|| D::Error::custom("invalid timeout number")),
            other => Err(D::Error::custom(format!("invalid timeout value: {other}"))),
        }
    }
}

/// `fullscreenWheelScrollLines`：`number | "auto"`。
///
/// 字符串分支只接受 `"auto"`；数字分支接受任意 `f64`（小数、负数也能反序列化），
/// schema 校验同样只要求它是 number。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FullscreenWheelScrollLines {
    /// `"auto"`。
    Auto,
    /// 每次滚轮事件的行数。
    Lines(f64),
}

impl Serialize for FullscreenWheelScrollLines {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Lines(value) => serializer.serialize_f64(*value),
        }
    }
}

impl<'de> Deserialize<'de> for FullscreenWheelScrollLines {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::String(value) if value == "auto" => Ok(Self::Auto),
            Value::Number(value) => value
                .as_f64()
                .map(Self::Lines)
                .ok_or_else(|| D::Error::custom("invalid wheel scroll lines number")),
            other => Err(D::Error::custom(format!(
                "invalid fullscreenWheelScrollLines value: {other}"
            ))),
        }
    }
}

// ---------------------------------------------------------------------------
// 嵌套设置对象（§2.8.2）
// ---------------------------------------------------------------------------

settings_object! {
    /// `CompactionModelOverrideSchema`：单个模型的 compaction token 覆盖。
    ///
    /// 作为 `compaction.modelOverrides` 的条目时，外层键是 `${provider}/${id}`
    /// （`settings/compaction.rs` 用精确字符串查找，不做 glob）；字段缺省表示该模型
    /// 沿用 [`CompactionSettings`] 的普通值。
    pub struct CompactionModelOverride {
        reserve_tokens: f64 = "reserveTokens" => FieldSchema::non_negative_safe_integer(),
        keep_recent_tokens: f64 = "keepRecentTokens" => FieldSchema::non_negative_safe_integer(),
    }
}

settings_object! {
    /// `CompactionSettingsSchema`。
    ///
    /// `modelOverrides` 的键是精确的 `${provider}/${id}`；`enabled` 没有 per-model
    /// 覆盖（条目里即使写了 `enabled` 也会被忽略，见 `settings/compaction.rs`）。
    ///
    /// token 字段在 schema 里是非负安全整数，但宽松反序列化会保留任意数字/非法值，
    /// 由 getter 报错（[`CompactionSettings::raw_token_setting`]）。
    pub struct CompactionSettings {
        enabled: bool = "enabled",
        reserve_tokens: f64 = "reserveTokens" => FieldSchema::non_negative_safe_integer(),
        keep_recent_tokens: f64 = "keepRecentTokens" => FieldSchema::non_negative_safe_integer(),
        model_overrides: IndexMap<String, CompactionModelOverride> = "modelOverrides"
            => FieldSchema::bracketed_record(CompactionModelOverride::schema()),
    }
}

impl CompactionSettings {
    /// TS `compaction?.[field]`：`reserveTokens` / `keepRecentTokens` 的原始 JSON 值。
    ///
    /// 合法数字返回 `Value::Number`；`null`、字符串、布尔、对象等非法值返回原值
    /// （`settings-manager` 用它复刻 `String(value)` 错误文案）。字段不存在时返回 `None`。
    pub fn raw_token_setting(&self, field: &str) -> Option<Value> {
        self.raw(field)
    }

    /// TS `compaction?.modelOverrides?.[modelKey]`：条目原始 JSON 值。
    ///
    /// 对象条目返回对象（可再按字段取值）；非对象条目（`null`/数字/字符串/数组）
    /// 返回原值，供 `Invalid compaction.modelOverrides["…"] setting` 报错。
    pub fn raw_model_override(&self, model_key: &str) -> Option<Value> {
        self.raw("modelOverrides")?.get(model_key).cloned()
    }
}

settings_object! {
    /// `BranchSummarySettingsSchema`。
    ///
    /// `reserveTokens` 在 schema 中是普通 `number`（小数、负数也合法），与 compaction
    /// token 的非负安全整数限制不同。
    pub struct BranchSummarySettings {
        reserve_tokens: f64 = "reserveTokens",
        skip_prompt: bool = "skipPrompt",
    }
}

settings_object! {
    /// `ProviderRetrySettingsSchema`：provider/SDK 请求的超时与重试参数。
    pub struct ProviderRetrySettings {
        timeout_ms: f64 = "timeoutMs",
        max_retries: f64 = "maxRetries",
        max_retry_delay_ms: f64 = "maxRetryDelayMs",
    }
}

settings_object! {
    /// `RetrySettingsSchema` 去掉旧字段 `maxDelayMs`（`RetrySettings`）。
    ///
    /// 这是迁移后的运行期视图：旧 `maxDelayMs` 由迁移写入 `provider.maxRetryDelayMs`
    /// （`migrations::migrate_retry_max_delay`）。
    pub struct RetrySettings {
        enabled: bool = "enabled",
        max_retries: f64 = "maxRetries",
        base_delay_ms: f64 = "baseDelayMs",
        max_agent_delay_ms: f64 = "maxAgentDelayMs",
        provider: ProviderRetrySettings = "provider",
    }
}

settings_object! {
    /// `Static<typeof RetrySettingsSchema>`（`SettingsInput.retry`，含旧字段 `maxDelayMs`）。
    ///
    /// 与 [`RetrySettings`] 的唯一差别是保留迁移前的 `maxDelayMs`；运行期视图只使用
    /// [`RetrySettings`]。
    pub struct RetrySettingsInput {
        enabled: bool = "enabled",
        max_retries: f64 = "maxRetries",
        base_delay_ms: f64 = "baseDelayMs",
        max_agent_delay_ms: f64 = "maxAgentDelayMs",
        provider: ProviderRetrySettings = "provider",
        max_delay_ms: f64 = "maxDelayMs",
    }
}

settings_object! {
    /// `TerminalSettingsSchema`。
    ///
    /// `hyperlinks` / `trueColor` / `images` 是三个手写联合，其余字段用宽松的类型化解析。
    pub struct TerminalSettings {
        show_images: bool = "showImages",
        image_width_cells: f64 = "imageWidthCells",
        clear_on_shrink: bool = "clearOnShrink",
        show_terminal_progress: bool = "showTerminalProgress",
        hyperlinks: BooleanOrAuto = "hyperlinks",
        images: TerminalImagesSetting = "images",
        true_color: BooleanOrAuto = "trueColor",
    }
}

settings_object! {
    /// `ImageSettingsSchema`：图片发送相关（自动缩放、是否阻止发送）。
    pub struct ImageSettings {
        auto_resize: bool = "autoResize",
        block_images: bool = "blockImages",
    }
}

settings_object! {
    /// `UiSettingsSchema`：TUI 界面相关设置。
    ///
    /// `locale`（界面语言标识，如 `"en"` / `"zh-CN"`）的字符串内容不做
    /// 白名单校验，由 `/settings` 与 i18n 层自行解释。旧键 `language` 不在 schema
    /// 里，`SettingsManager::get_ui_locale` 会在 `ui.locale` 缺失时回退读取它。
    pub struct UiSettings {
        locale: String = "locale",
        output_language: String = "outputLanguage",
        paste: PasteSettingsInput = "paste",
    }
}

settings_object! {
    /// Notification settings, including the opt-in OSC 9 channel.
    pub struct NotificationsSettings {
        enabled: bool = "enabled",
        osc9: bool = "osc9",
    }
}

settings_object! {
    pub struct WorkbenchSettingsInput {
        enabled: bool = "enabled",
        readonly: bool = "readonly",
    }
}

settings_object! {
    pub struct PasteSettingsInput {
        enabled: bool = "enabled",
        max_lines: f64 = "maxLines",
        max_chars: f64 = "maxChars",
    }
}

settings_object! {
    pub struct DiffSettingsInput {
        syntax_highlight: bool = "syntaxHighlight",
        word_level: bool = "wordLevel",
        context_lines: u64 = "contextLines",
        show_line_numbers: bool = "showLineNumbers",
    }
}

settings_enum! {
    pub enum StatusLineType {
        None = "none",
        Items = "items",
        Command = "command",
    }
}

settings_object! {
    pub struct StatusLineSettingsInput {
        kind: StatusLineType = "type",
        items: Vec<String> = "items",
        command: String = "command" => FieldSchema::nullable_string(),
        timeout_ms: f64 = "timeoutMs",
        refresh_interval_ms: u64 = "refreshIntervalMs",
        include_ops: bool = "includeOps",
    }
}

settings_object! {
    pub struct TerminalTitleSettingsInput {
        enabled: bool = "enabled",
        template: String = "template",
    }
}

settings_object! {
    pub struct AccessibilitySettingsInput {
        linear_mode: bool = "linearMode",
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct WorkbenchSettings {
    pub enabled: bool,
    pub readonly: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PasteSettings {
    pub enabled: bool,
    pub max_lines: u64,
    pub max_chars: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffSettings {
    pub syntax_highlight: bool,
    pub word_level: bool,
    pub context_lines: u64,
    pub show_line_numbers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusLineSettings {
    #[serde(rename = "type")]
    pub kind: StatusLineType,
    pub items: Vec<String>,
    pub command: Option<String>,
    pub timeout_ms: u64,
    pub refresh_interval_ms: u64,
    pub include_ops: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TerminalTitleSettings {
    pub enabled: bool,
    pub template: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessibilitySettings {
    pub linear_mode: bool,
}

settings_object! {
    /// `ThinkingBudgetsSettingsSchema`：六个思考级别各自的 token 预算。
    pub struct ThinkingBudgetsSettings {
        minimal: f64 = "minimal",
        low: f64 = "low",
        medium: f64 = "medium",
        high: f64 = "high",
        xhigh: f64 = "xhigh",
        max: f64 = "max",
    }
}

settings_object! {
    /// `MarkdownSettingsSchema`。
    ///
    /// `codeBlockIndent` 是代码块缩进字符串（默认恰好两个空格），`mermaid` 是
    /// Mermaid 渲染模式（[`MermaidRenderingMode`]）。
    pub struct MarkdownSettings {
        code_block_indent: String = "codeBlockIndent",
        mermaid: MermaidRenderingMode = "mermaid",
    }
}

settings_object! {
    /// `WarningSettingsSchema`：目前只有一个警告开关 `anthropicExtraUsage`。
    pub struct WarningSettings {
        anthropic_extra_usage: bool = "anthropicExtraUsage",
    }
}

settings_object! {
    /// `CodemodeSettingsSchema`：codemode 的展示模式与内联声明的 token 预算。
    pub struct CodemodeSettings {
        mode: CodemodeMode = "mode",
        inline_budget: f64 = "inlineBudget" => FieldSchema::number_at_least_zero(),
    }
}

settings_object! {
    /// `PackageSourceSchema` 的对象形式（`source` 在 schema 中必填；宽松解析允许缺失）。
    ///
    /// `source` 缺失时本类型反序列化不会报错（`source` 只是 `None`）：校验器会报
    /// `missing "source"`；运行期消费方（`kiana-resources` 的包解析）会返回与 TS 相同的
    /// 错误 `Cannot read properties of undefined (reading 'startsWith')`。
    pub struct PackageSourceObject(required: ["source"]) {
        source: String = "source",
        autoload: bool = "autoload",
        extensions: Vec<String> = "extensions",
        skills: Vec<String> = "skills",
        prompts: Vec<String> = "prompts",
        themes: Vec<String> = "themes",
    }
}

settings_object! {
    /// `SkillsInputSchema` 的对象形式（`deprecated: true`）。
    ///
    /// 加载时 `migrate_skills` 会把 `enableSkillCommands` 复制到顶层（仅当顶层缺失），
    /// 并在 `customDirectories` 是非空数组时用它替换 `skills`；否则删除 `skills`。
    pub struct SkillsSettings {
        enable_skill_commands: bool = "enableSkillCommands",
        custom_directories: Vec<String> = "customDirectories",
    }
}

/// `PackageSourceSchema`：字符串或带资源过滤的对象。
///
/// `#[serde(untagged)]` 按声明顺序尝试：JSON 字符串走 [`PackageSource::Text`]，对象走
/// [`PackageSource::Object`]；其它形状（数组、数字等）整体反序列化失败。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PackageSource {
    /// 字符串形式：加载包中的全部资源。
    Text(String),
    /// 对象形式：按资源过滤。
    Object(PackageSourceObject),
}

/// `SkillsInputSchema`：`string[]` 或旧的对象形式。
///
/// `#[serde(untagged)]` 先尝试数组，再尝试对象；对象形式见 [`SkillsSettings`]。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SkillsInput {
    /// `string[]`。
    List(Vec<String>),
    /// 旧对象形式（`deprecated: true`）。
    Object(SkillsSettings),
}

impl FieldTypeSchema for QuietStartup {
    fn schema() -> FieldSchema {
        FieldSchema::union([bool::schema(), FieldSchema::enum_of(Self::allowed_values())])
    }

    fn allowed_values() -> &'static [&'static str] {
        &["header"]
    }
}

impl FieldTypeSchema for BooleanOrAuto {
    fn schema() -> FieldSchema {
        FieldSchema::union([bool::schema(), FieldSchema::enum_of(Self::allowed_values())])
    }

    fn allowed_values() -> &'static [&'static str] {
        &["auto"]
    }
}

impl FieldTypeSchema for TerminalImagesSetting {
    fn schema() -> FieldSchema {
        FieldSchema::union([
            TerminalImageProtocol::schema(),
            FieldSchema::bool_literal(false),
        ])
    }

    fn allowed_values() -> &'static [&'static str] {
        TerminalImageProtocol::allowed_values()
    }
}

impl FieldTypeSchema for TimeoutSetting {
    fn schema() -> FieldSchema {
        FieldSchema::union([
            FieldSchema::enum_of(Self::allowed_values()),
            FieldSchema::number_at_least_zero(),
        ])
    }

    fn allowed_values() -> &'static [&'static str] {
        &["disabled"]
    }
}

impl FieldTypeSchema for FullscreenWheelScrollLines {
    fn schema() -> FieldSchema {
        FieldSchema::union([FieldSchema::enum_of(Self::allowed_values()), f64::schema()])
    }

    fn allowed_values() -> &'static [&'static str] {
        &["auto"]
    }
}

impl FieldTypeSchema for PackageSource {
    fn schema() -> FieldSchema {
        FieldSchema::union([String::schema(), PackageSourceObject::schema()])
    }
}

impl FieldTypeSchema for SkillsInput {
    fn schema() -> FieldSchema {
        FieldSchema::union([Vec::<String>::schema(), SkillsSettings::schema()])
    }
}

settings_enum! {
    /// Credential persistence for model providers.
    #[derive(Default)]
    pub enum CredentialsStoreMode {
        #[default]
        File = "file",
        Keyring = "keyring",
        Auto = "auto",
        Ephemeral = "ephemeral",
    }
}

settings_object! {
    pub struct CredentialsSettings {
        store: CredentialsStoreMode = "store",
    }
}

settings_object! {
    /// Extra HTTP trust roots and the mTLS client identity.
    pub struct HttpSettings {
        ca_file: String = "caFile" => FieldSchema::nullable_string(),
        client_cert: String = "clientCert" => FieldSchema::nullable_string(),
        client_key: String = "clientKey" => FieldSchema::nullable_string(),
        client_key_passphrase: String = "clientKeyPassphrase" => FieldSchema::nullable_string(),
    }
}

// ---------------------------------------------------------------------------
// SettingsInput / Settings（§2.8.3，顶层字段的声明顺序）
// ---------------------------------------------------------------------------

settings_object! {
    pub struct ToolsSettings {
        read: ReadSettings = "read",
        find: FindSettings = "find",
        ls: LsSettings = "ls",
        apply_patch: ApplyPatchSetting = "applyPatch",
        legacy_apply_patch: ApplyPatchSetting = "apply_patch",
        lsp: LspSettings = "lsp",
    }
}

settings_object! {
    pub struct ReadSettings {
        line_numbers: bool = "lineNumbers",
        unchanged_stub: bool = "unchangedStub",
        max_file_bytes: u64 = "maxFileBytes",
        max_output_bytes: u64 = "maxOutputBytes",
        max_output_tokens: u64 = "maxOutputTokens",
        encoding: String = "encoding",
        pdf: ReadPdfSettings = "pdf",
    }
}

settings_object! {
    pub struct ReadPdfSettings {
        max_pages: u64 = "maxPages",
        inline_pages: u64 = "inlinePages",
        extract_threshold_bytes: u64 = "extractThresholdBytes",
    }
}

settings_enum! {
    pub enum FindSortSetting {
        Mtime = "mtime",
        Path = "path",
    }
}

settings_object! {
    pub struct FindSettings {
        sort: FindSortSetting = "sort",
        max_scan_entries: u64 = "maxScanEntries",
    }
}

settings_object! {
    pub struct LsSettings {
        max_entries: u64 = "maxEntries",
    }
}

settings_object! {
    pub struct ApplyPatchSettings {
        models: Vec<String> = "models",
        require_read: bool = "requireRead",
        freeform: bool = "freeform",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ApplyPatchSetting {
    Settings(ApplyPatchSettings),
    Models(Vec<String>),
}

impl FieldTypeSchema for ApplyPatchSetting {
    fn schema() -> FieldSchema {
        FieldSchema::union([ApplyPatchSettings::schema(), Vec::<String>::schema()])
    }
}

settings_object! {
    pub struct LspSettings {
        diagnostics_on_edit: bool = "diagnosticsOnEdit",
        servers: IndexMap<String, Value> = "servers" => FieldSchema::record(FieldSchema::object_open([])),
    }
}

settings_object! {
    pub struct WebSettings {
        fetch: WebFetchSettings = "fetch",
        search: WebSearchSettings = "search",
    }
}

settings_object! {
    pub struct WebFetchSettings {
        max_content_bytes: u64 = "maxContentBytes",
        max_markdown_chars: u64 = "maxMarkdownChars",
        extract_model: String = "extractModel",
        proxy: String = "proxy",
        preapproved_hosts: Vec<String> = "preapprovedHosts",
        rate_limit: WebFetchRateLimitSettings = "rateLimit",
    }
}

settings_object! {
    pub struct WebFetchRateLimitSettings {
        max_requests: u64 = "maxRequests",
        window_ms: u64 = "windowMs",
    }
}

settings_object! {
    pub struct WebSearchSettings {
        brave_api_key: String = "braveApiKey",
        google_cse_api_key: String = "googleCseApiKey",
        google_cse_cx: String = "googleCseCx",
        bing_api_key: String = "bingApiKey",
        max_uses: u64 = "maxUses",
    }
}

fn parse_fallback_models(value: Value) -> Option<Vec<String>> {
    let Value::Array(models) = value else {
        return None;
    };
    Some(
        models
            .into_iter()
            .filter_map(|model| match model {
                Value::String(id) => Some(id),
                _ => None,
            })
            .collect(),
    )
}

fn parse_env(value: Value) -> Option<IndexMap<String, Value>> {
    Some(SettingsRecord::Env.normalize(value)?.into_iter().collect())
}

fn parse_profiles(value: Value) -> Option<IndexMap<String, Value>> {
    let entries = SettingsRecord::Profiles.normalize(value)?;
    Some(entries.into_iter().collect())
}

settings_object! {
    @object
    /// User-supplied session retention overrides.
    pub struct SessionRetentionSettingsInput [] {
        cleanup_period_days: u32 = "cleanupPeriodDays" => FieldSchema::unsigned_integer(0, u64::from(u32::MAX)),
        max_sessions_per_project: u32 = "maxSessionsPerProject" => FieldSchema::unsigned_integer(1, u64::from(u32::MAX)),
        dry_run: bool = "dryRun",
        trash_first: bool = "trashFirst",
        keep_named: Vec<String> = "keepNamed",
    }
}

impl<'de> Deserialize<'de> for SessionRetentionSettingsInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        validate_session_retention(&value).map_err(D::Error::custom)?;
        let Value::Object(fields) = value else {
            unreachable!("validated session retention is an object");
        };
        Ok(Self::from_map(fields.into_iter().collect()))
    }
}

/// Session retention settings with defaults applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "SessionRetentionSettingsInput")]
pub struct SessionRetentionSettings {
    /// Zero disables session retention.
    pub cleanup_period_days: u32,
    pub max_sessions_per_project: u32,
    pub dry_run: bool,
    pub trash_first: bool,
    pub keep_named: Vec<String>,
}

impl From<SessionRetentionSettingsInput> for SessionRetentionSettings {
    fn from(input: SessionRetentionSettingsInput) -> Self {
        let defaults = Self::default();
        Self {
            cleanup_period_days: input
                .cleanup_period_days
                .unwrap_or(defaults.cleanup_period_days),
            max_sessions_per_project: input
                .max_sessions_per_project
                .unwrap_or(defaults.max_sessions_per_project),
            dry_run: input.dry_run.unwrap_or(defaults.dry_run),
            trash_first: input.trash_first.unwrap_or(defaults.trash_first),
            keep_named: input.keep_named.unwrap_or(defaults.keep_named),
        }
    }
}

/// Checkpoint retention settings with defaults applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckpointRetentionSettings {
    /// Zero disables checkpoint cleanup.
    pub retention_days: u32,
    pub max_bytes: u64,
    /// Zero leaves the checkpoint list unlimited.
    pub max_checkpoints_per_session: u32,
}

/// Read `checkpointRetention` from an optional `continuity` setting.
pub fn parse_checkpoint_retention(
    continuity: Option<&Value>,
) -> Result<CheckpointRetentionSettings, SettingsSchemaError> {
    let Some(value) = checkpoint_retention_value(continuity) else {
        return Ok(CheckpointRetentionSettings::default());
    };
    validate_checkpoint_retention(value)?;
    CheckpointRetentionSettings::deserialize(value)
        .map_err(|error| SettingsSchemaError::new(CHECKPOINT_RETENTION_PATH, error.to_string()))
}

macro_rules! otlp_signal_settings {
    ($name:ident { $($extra:tt)* }) => {
        settings_object! {
            pub struct $name {
                $($extra)*
                endpoint: String = "endpoint",
                protocol: String = "protocol",
                timeout_ms: u64 = "timeoutMs" => FieldSchema::unsigned_integer(0, u64::MAX),
                headers: IndexMap<String, String> = "headers",
                max_queued_per_signal: usize = "maxQueuedPerSignal",
            }
        }
    };
}

otlp_signal_settings!(OtlpSignalSettingsInput {});
otlp_signal_settings!(OtlpLogsSignalSettingsInput {
    bridge: bool = "bridge",
});

settings_object! {
    /// OpenTelemetry settings read from the merged configuration.
    pub struct TelemetrySettingsInput {
        enabled: bool = "enabled",
        export_interval_ms: u64 = "exportIntervalMs" => FieldSchema::unsigned_integer(0, u64::MAX),
        content_capture: bool = "contentCapture",
        content_capture_max_chars: usize = "contentCaptureMaxChars",
        include_hostname: bool = "includeHostname",
        environment: String = "environment",
        traces: OtlpSignalSettingsInput = "traces" => closed_object::<OtlpSignalSettingsInput>(),
        metrics: OtlpSignalSettingsInput = "metrics" => closed_object::<OtlpSignalSettingsInput>(),
        logs: OtlpLogsSignalSettingsInput = "logs" => closed_object::<OtlpLogsSignalSettingsInput>(),
    }
}

settings_object! {
    /// Update checks and self-update settings read from the merged configuration.
    pub struct UpdatesSettingsInput {
        check: bool = "check",
        channel: String = "channel",
        dismissed_version: String = "dismissedVersion",
        auto_prompt: bool = "autoPrompt",
        manifest_url: String = "manifestUrl",
        allow_self_update: bool = "allowSelfUpdate",
    }
}

settings_object! {
    top_level
    /// `SettingsInput = Static<typeof SettingsSchema>`：settings.json 的原始形状。
    ///
    /// 保留迁移前的字段形状（`queueMode`、`websockets`、`retry.maxDelayMs`、对象形式的
    /// `skills`）。运行期加载在迁移后反序列化成 [`Settings`]。
    pub struct SettingsInput {
        schema: String = "$schema",
        last_changelog_version: String = "lastChangelogVersion",
        default_provider: String = "defaultProvider",
        default_model: String = "defaultModel",
        default_thinking_level: ModelThinkingLevel = "defaultThinkingLevel",
        model_thinking_levels: IndexMap<String, ModelThinkingLevel> = "modelThinkingLevels",
        transport: TransportSetting = "transport",
        session_share_destination: SessionShareDestination = "sessionShareDestination",
        steering_mode: SteeringMode = "steeringMode",
        follow_up_mode: SteeringMode = "followUpMode",
        theme: String = "theme",
        compaction: CompactionSettings = "compaction",
        branch_summary: BranchSummarySettings = "branchSummary",
        retry: RetrySettingsInput = "retry",
        hide_thinking_block: bool = "hideThinkingBlock",
        show_cache_miss_notices: bool = "showCacheMissNotices",
        external_editor: String = "externalEditor",
        shell_path: String = "shellPath",
        quiet_startup: QuietStartup = "quietStartup",
        default_project_trust: DefaultProjectTrust = "defaultProjectTrust",
        shell_command_prefix: String = "shellCommandPrefix",
        npm_command: Vec<String> = "npmCommand",
        collapse_changelog: bool = "collapseChangelog",
        enable_install_telemetry: bool = "enableInstallTelemetry",
        enable_analytics: bool = "enableAnalytics",
        tracking_id: String = "trackingId",
        packages: Vec<PackageSource> = "packages",
        extensions: Vec<String> = "extensions",
        device_id: String = "deviceId",
        skills: SkillsInput = "skills",
        prompts: Vec<String> = "prompts",
        themes: Vec<String> = "themes",
        enable_skill_commands: bool = "enableSkillCommands",
        terminal: TerminalSettings = "terminal",
        images: ImageSettings = "images",
        ui: UiSettings = "ui",
        output_language: String = "output_language",
        notifications: NotificationsSettings = "notifications",
        enabled_models: Vec<String> = "enabledModels",
        default_tools: Vec<String> = "defaultTools",
        double_escape_action: DoubleEscapeAction = "doubleEscapeAction",
        tree_filter_mode: TreeFilterMode = "treeFilterMode",
        thinking_budgets: ThinkingBudgetsSettings = "thinkingBudgets",
        editor_padding_x: f64 = "editorPaddingX",
        output_pad: f64 = "outputPad" => FieldSchema::number_literals(&[0.0, 1.0]),
        autocomplete_max_visible: f64 = "autocompleteMaxVisible",
        show_hardware_cursor: bool = "showHardwareCursor",
        markdown: MarkdownSettings = "markdown",
        warnings: WarningSettings = "warnings",
        codemode: CodemodeSettings = "codemode",
        session_dir: String = "sessionDir",
        http_proxy: String = "httpProxy",
        http_idle_timeout_ms: TimeoutSetting = "httpIdleTimeoutMs",
        http: HttpSettings = "http" => http_schema(),
        credentials: CredentialsSettings = "credentials" => credentials_schema(),
        cache_warming: CacheWarmingMode = "cacheWarming",
        websocket_connect_timeout_ms: TimeoutSetting = "websocketConnectTimeoutMs",
        tui_mode: TuiMode = "tuiMode",
        fullscreen_exit_output: FullscreenExitOutput = "fullscreenExitOutput",
        fullscreen_scrollbar: FullscreenScrollbar = "fullscreenScrollbar",
        fullscreen_copy_on_select: bool = "fullscreenCopyOnSelect",
        fullscreen_wheel_scroll_lines: FullscreenWheelScrollLines = "fullscreenWheelScrollLines",
        queue_mode: SteeringMode = "queueMode",
        websockets: bool = "websockets",
        shell: Value = "shell" => shell_schema(),
        background: Value = "background" => background_schema(),
        work_engagement: Value = "workEngagement" => work_engagement_schema(),
        env: IndexMap<String, Value> = "env" => FieldSchema::settings_record(SettingsRecord::Env); parse_env,
        profiles: IndexMap<String, Value> = "profiles" => FieldSchema::settings_record(SettingsRecord::Profiles); parse_profiles,
        planning: PlanningSettingsInput = "planning" => planning_schema(),
        disable_all_hooks: bool = "disableAllHooks",
        hooks_require_approval: bool = "hooksRequireApproval",
        hook_trust: Vec<String> = "hookTrust",
        allowed_http_hook_urls: Vec<String> = "allowedHttpHookUrls",
        http_hook_allowed_env_vars: Vec<String> = "httpHookAllowedEnvVars",
        security: HttpHookSecuritySettings = "security" => closed_object::<HttpHookSecuritySettings>(),
        sandbox: SandboxSettings = "sandbox",
        memory: MemorySettings = "memory" => memory_schema(),
        fallback_models: Vec<String> = "fallbackModels" => Vec::<String>::schema(); parse_fallback_models,
        fast_mode: bool = "fastMode",
        fast_mode_per_session_opt_in: bool = "fastModePerSessionOptIn",
        text_verbosity: TextVerbositySetting = "textVerbosity",
        always_thinking_enabled: bool = "alwaysThinkingEnabled",
        tools: ToolsSettings = "tools",
        web: WebSettings = "web",
        ide: IdeSettingsInput = "ide" => closed_object::<IdeSettingsInput>(),
        git: GitSettingsInput = "git" => closed_object::<GitSettingsInput>(),
        review: ReviewSettingsInput = "review" => closed_object::<ReviewSettingsInput>(),
        session_retention: SessionRetentionSettingsInput = "sessionRetention" => closed_object::<SessionRetentionSettingsInput>(),
        telemetry: TelemetrySettingsInput = "telemetry" => closed_object::<TelemetrySettingsInput>(),
        updates: UpdatesSettingsInput = "updates" => closed_object::<UpdatesSettingsInput>(),
        workbench: WorkbenchSettingsInput = "workbench",
        diff: DiffSettingsInput = "diff",
        status_line: StatusLineSettingsInput = "statusLine",
        terminal_title: TerminalTitleSettingsInput = "terminalTitle",
        accessibility: AccessibilitySettingsInput = "accessibility",
    }
}

settings_object! {
    top_level
    /// `Settings`：迁移后的运行期视图。
    ///
    /// 相比 [`SettingsInput`] 去掉了 `queueMode` / `websockets`（迁移删除），
    /// `retry` 不含旧字段 `maxDelayMs`，`skills` 只剩数组形式。
    ///
    /// 本类型既用于单个作用域（global 或 project）的文件内容，也用于合并后的有效设置；
    /// 合并语义由 [`ConfigLayers::resolve`](crate::settings::layers::ConfigLayers::resolve) 定义。
    pub struct Settings {
        schema: String = "$schema",
        last_changelog_version: String = "lastChangelogVersion",
        default_provider: String = "defaultProvider",
        default_model: String = "defaultModel",
        default_thinking_level: ModelThinkingLevel = "defaultThinkingLevel",
        model_thinking_levels: IndexMap<String, ModelThinkingLevel> = "modelThinkingLevels",
        transport: TransportSetting = "transport",
        session_share_destination: SessionShareDestination = "sessionShareDestination",
        steering_mode: SteeringMode = "steeringMode",
        follow_up_mode: SteeringMode = "followUpMode",
        theme: String = "theme",
        compaction: CompactionSettings = "compaction",
        branch_summary: BranchSummarySettings = "branchSummary",
        retry: RetrySettings = "retry",
        hide_thinking_block: bool = "hideThinkingBlock",
        show_cache_miss_notices: bool = "showCacheMissNotices",
        external_editor: String = "externalEditor",
        shell_path: String = "shellPath",
        quiet_startup: QuietStartup = "quietStartup",
        default_project_trust: DefaultProjectTrust = "defaultProjectTrust",
        shell_command_prefix: String = "shellCommandPrefix",
        npm_command: Vec<String> = "npmCommand",
        collapse_changelog: bool = "collapseChangelog",
        enable_install_telemetry: bool = "enableInstallTelemetry",
        enable_analytics: bool = "enableAnalytics",
        tracking_id: String = "trackingId",
        packages: Vec<PackageSource> = "packages",
        extensions: Vec<String> = "extensions",
        device_id: String = "deviceId",
        skills: Vec<String> = "skills",
        prompts: Vec<String> = "prompts",
        themes: Vec<String> = "themes",
        enable_skill_commands: bool = "enableSkillCommands",
        terminal: TerminalSettings = "terminal",
        images: ImageSettings = "images",
        ui: UiSettings = "ui",
        output_language: String = "output_language",
        notifications: NotificationsSettings = "notifications",
        enabled_models: Vec<String> = "enabledModels",
        default_tools: Vec<String> = "defaultTools",
        double_escape_action: DoubleEscapeAction = "doubleEscapeAction",
        tree_filter_mode: TreeFilterMode = "treeFilterMode",
        thinking_budgets: ThinkingBudgetsSettings = "thinkingBudgets",
        editor_padding_x: f64 = "editorPaddingX",
        output_pad: f64 = "outputPad" => FieldSchema::number_literals(&[0.0, 1.0]),
        autocomplete_max_visible: f64 = "autocompleteMaxVisible",
        show_hardware_cursor: bool = "showHardwareCursor",
        markdown: MarkdownSettings = "markdown",
        warnings: WarningSettings = "warnings",
        codemode: CodemodeSettings = "codemode",
        session_dir: String = "sessionDir",
        http_proxy: String = "httpProxy",
        http_idle_timeout_ms: TimeoutSetting = "httpIdleTimeoutMs",
        http: HttpSettings = "http" => http_schema(),
        credentials: CredentialsSettings = "credentials" => credentials_schema(),
        cache_warming: CacheWarmingMode = "cacheWarming",
        websocket_connect_timeout_ms: TimeoutSetting = "websocketConnectTimeoutMs",
        tui_mode: TuiMode = "tuiMode",
        fullscreen_exit_output: FullscreenExitOutput = "fullscreenExitOutput",
        fullscreen_scrollbar: FullscreenScrollbar = "fullscreenScrollbar",
        fullscreen_copy_on_select: bool = "fullscreenCopyOnSelect",
        fullscreen_wheel_scroll_lines: FullscreenWheelScrollLines = "fullscreenWheelScrollLines",
        shell: Value = "shell" => shell_schema(),
        background: Value = "background" => background_schema(),
        work_engagement: Value = "workEngagement" => work_engagement_schema(),
        env: IndexMap<String, Value> = "env" => FieldSchema::settings_record(SettingsRecord::Env); parse_env,
        profiles: IndexMap<String, Value> = "profiles" => FieldSchema::settings_record(SettingsRecord::Profiles); parse_profiles,
        planning: PlanningSettingsInput = "planning" => planning_schema(),
        disable_all_hooks: bool = "disableAllHooks",
        hooks_require_approval: bool = "hooksRequireApproval",
        hook_trust: Vec<String> = "hookTrust",
        allowed_http_hook_urls: Vec<String> = "allowedHttpHookUrls",
        http_hook_allowed_env_vars: Vec<String> = "httpHookAllowedEnvVars",
        security: HttpHookSecuritySettings = "security" => closed_object::<HttpHookSecuritySettings>(),
        sandbox: SandboxSettings = "sandbox",
        memory: MemorySettings = "memory" => memory_schema(),
        fallback_models: Vec<String> = "fallbackModels" => Vec::<String>::schema(); parse_fallback_models,
        fast_mode: bool = "fastMode",
        fast_mode_per_session_opt_in: bool = "fastModePerSessionOptIn",
        text_verbosity: TextVerbositySetting = "textVerbosity",
        always_thinking_enabled: bool = "alwaysThinkingEnabled",
        tools: ToolsSettings = "tools",
        web: WebSettings = "web",
        ide: IdeSettingsInput = "ide" => closed_object::<IdeSettingsInput>(),
        git: GitSettingsInput = "git" => closed_object::<GitSettingsInput>(),
        review: ReviewSettingsInput = "review" => closed_object::<ReviewSettingsInput>(),
        session_retention: SessionRetentionSettings = "sessionRetention" => closed_object::<SessionRetentionSettingsInput>(),
        telemetry: TelemetrySettingsInput = "telemetry" => closed_object::<TelemetrySettingsInput>(),
        updates: UpdatesSettingsInput = "updates" => closed_object::<UpdatesSettingsInput>(),
        workbench: WorkbenchSettingsInput = "workbench",
        diff: DiffSettingsInput = "diff",
        status_line: StatusLineSettingsInput = "statusLine",
        terminal_title: TerminalTitleSettingsInput = "terminalTitle",
        accessibility: AccessibilitySettingsInput = "accessibility",
    }
}

// ---------------------------------------------------------------------------
// 校验（复刻 `Compile(SettingsSchema).Check`）
// ---------------------------------------------------------------------------
//
/// TypeBox `Number.MAX_SAFE_INTEGER`。
///
/// 与 `settings/compaction.rs` 里的私有 `MAX_SAFE_INTEGER` 是同一个值，两处各自定义；
/// 修改一边时另一边也要改。
pub const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// 设置 schema 校验失败（内部使用；`settings.json` 的运行期读取**不**做此校验）。
///
/// `Display` 输出 `path: message`；顶层错误（`path` 为空，例如顶层不是对象）只输出
/// `message`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSchemaError {
    /// JSON 路径（`properties` 用 `.`、record 用 `[key]` 拼接）。
    ///
    /// record 条目的实际写法是 `modelOverrides["provider/model"]`（方括号内带双引号；
    /// `tests/config_schemas.rs` 的 `validator_reports_the_failing_path` 锁定）。
    pub path: String,
    /// 失败原因（非 TS 用户可见文案）。
    pub message: String,
}

impl SettingsSchemaError {
    fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for SettingsSchemaError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.path.is_empty() {
            formatter.write_str(&self.message)
        } else {
            write!(formatter, "{}: {}", self.path, self.message)
        }
    }
}

impl std::error::Error for SettingsSchemaError {}

/// `Compile(SettingsSchema).Check(value)`：value 是否符合 settings schema。
///
/// 是 [`validate_settings_schema`] 的布尔封装；需要失败路径时调用后者。
pub fn settings_schema_accepts(value: &Value) -> bool {
    validate_settings_schema(value).is_ok()
}

/// 校验原始 settings 输入，保留对拓展字段和迁移前字段的兼容。
///
/// 顶层必须是对象。保留对未知键的兼容，但 `sessionRetention` 拒绝未知字段。
pub fn validate_settings_schema(value: &Value) -> Result<(), SettingsSchemaError> {
    validate_known_schema(value, &SettingsInput::schema())
        .map_err(|(path, message)| SettingsSchemaError::new(path, message))?;
    if let Some(security) = value.get("security") {
        validate_http_hook_security(security)?;
    }
    if let Some(retention) = value.get("sessionRetention") {
        validate_session_retention(retention)?;
    }
    if let Some(retention) = checkpoint_retention_value(value.get("continuity")) {
        validate_checkpoint_retention(retention)?;
    }
    Ok(())
}

fn validate_session_retention(value: &Value) -> Result<(), SettingsSchemaError> {
    validate_closed_schema(
        value,
        &closed_object::<SessionRetentionSettingsInput>(),
        "sessionRetention",
    )
    .map_err(|(path, message)| SettingsSchemaError::new(path, message))
}

const CHECKPOINT_RETENTION_PATH: &str = "continuity.checkpointRetention";

fn checkpoint_retention_value(continuity: Option<&Value>) -> Option<&Value> {
    continuity.and_then(|value| value.get("checkpointRetention"))
}

fn validate_checkpoint_retention(value: &Value) -> Result<(), SettingsSchemaError> {
    validate_closed_schema(
        value,
        &checkpoint_retention_schema(),
        CHECKPOINT_RETENTION_PATH,
    )
    .map_err(|(path, message)| SettingsSchemaError::new(path, message))
}

/// 发布 schema 与严格校验共用的顶层设置元数据。
pub mod schema_meta {
    use std::sync::LazyLock;

    use kiana_json::js_object::{sort_js_keys, stringify_pretty};
    use serde_json::{Value, json};

    use crate::settings::defaults::SETTINGS_DEFAULTS;
    use crate::settings::strict::{continuity_schema, typed_field_json_schema};
    use crate::settings::{base_schema_meta, planning, sandbox};

    use super::{CredentialsStoreMode, FieldTypeSchema, TEXT_VERBOSITY_VALUES};

    pub use base_schema_meta::{SchemaFieldKind, SchemaFieldMeta};

    const PLANNING: SchemaFieldMeta = SchemaFieldMeta {
        key: "planning",
        kind: SchemaFieldKind::Typed,
        enum_values: None,
        default_path: None,
        description: "计划模式、步骤跟踪、审批和只读 Shell 设置。",
        raw_only: false,
        metadata: false,
    };

    const HOOK_SETTINGS: [SchemaFieldMeta; 3] = [
        SchemaFieldMeta {
            key: "disableAllHooks",
            description: "停用用户和项目 hooks。管理员策略启用此项时停用所有 hooks。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "hooksRequireApproval",
            description: "要求批准非管理员 hook 的内容，缺省关闭。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "hookTrust",
            description: "用户设置中已批准的 hook 内容哈希。",
            ..PLANNING
        },
    ];

    const HTTP: SchemaFieldMeta = SchemaFieldMeta {
        key: "http",
        description: "HTTP 额外信任根证书和 mTLS 客户端证书设置。",
        ..PLANNING
    };

    const CREDENTIALS: SchemaFieldMeta = SchemaFieldMeta {
        key: "credentials",
        description: "模型提供方的凭据存储设置，缺省使用 file。",
        ..PLANNING
    };

    const SANDBOX: SchemaFieldMeta = SchemaFieldMeta {
        key: "sandbox",
        description: "沙箱模式、后端、文件系统访问权限和网络设置。",
        ..PLANNING
    };

    const INTEGRATION_SETTINGS: [SchemaFieldMeta; 3] = [
        SchemaFieldMeta {
            key: "ide",
            description: "IDE 连接、上下文共享、诊断和差异查看设置。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "git",
            description: "Git 状态上下文、归属信息和工作树设置。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "review",
            description: "审查力度、范围、门禁和修复设置。",
            ..PLANNING
        },
    ];

    const SESSION_AND_OPS_SETTINGS: [SchemaFieldMeta; 3] = [
        SchemaFieldMeta {
            key: "sessionRetention",
            description: "会话保留、试运行及回收站设置。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "telemetry",
            description: "OpenTelemetry 导出及内容采集设置。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "updates",
            description: "版本检查及自更新设置。",
            ..PLANNING
        },
    ];

    pub(in crate::settings) const MODEL_AND_TOOL_SETTINGS: [SchemaFieldMeta; 7] = [
        SchemaFieldMeta {
            key: "fallbackModels",
            default_path: Some("fallbackModels"),
            description: "按声明顺序尝试的备用模型。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "fastMode",
            default_path: Some("fastMode"),
            description: "对支持的模型启用快速模式。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "fastModePerSessionOptIn",
            default_path: Some("fastModePerSessionOptIn"),
            description: "每个会话开始时关闭快速模式，等待用户主动启用。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "textVerbosity",
            enum_values: Some(TEXT_VERBOSITY_VALUES),
            description: "对支持的模型设置文本详细程度。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "alwaysThinkingEnabled",
            default_path: Some("alwaysThinkingEnabled"),
            description: "默认启用模型思考。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "tools",
            description: "内置工具的设置。",
            ..PLANNING
        },
        SchemaFieldMeta {
            key: "web",
            description: "网页抓取和搜索设置。",
            ..PLANNING
        },
    ];

    /// 返回完整顶层字段表。
    pub fn settings_schema_fields() -> &'static [SchemaFieldMeta] {
        static FIELDS: LazyLock<Vec<SchemaFieldMeta>> = LazyLock::new(|| {
            base_schema_meta::settings_schema_fields()
                .iter()
                .map(|field| SchemaFieldMeta { ..*field })
                .chain([HTTP, CREDENTIALS, PLANNING])
                .chain(HOOK_SETTINGS)
                .chain([SANDBOX])
                .chain(MODEL_AND_TOOL_SETTINGS)
                .chain(INTEGRATION_SETTINGS)
                .chain(SESSION_AND_OPS_SETTINGS)
                .collect()
        });
        &FIELDS
    }

    /// 生成完整的 JSON Schema。
    pub fn generate_settings_schema() -> Value {
        let mut schema = base_schema_meta::generate_settings_schema();
        let continuity = &mut schema["properties"]["continuity"];
        let mut property = typed_field_json_schema(&continuity_schema());
        property["description"] = continuity["description"].take();
        *continuity = property;
        let properties = super::HttpSettings::known_keys()
            .iter()
            .map(|&key| (key.to_owned(), json!({"type": ["string", "null"]})))
            .collect::<serde_json::Map<_, _>>();
        schema["properties"][HTTP.key] = json!({
            "type": "object",
            "additionalProperties": false,
            "properties": properties,
            "description": HTTP.description,
        });
        schema["properties"][CREDENTIALS.key] = json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "store": {
                    "type": "string",
                    "enum": CredentialsStoreMode::allowed_values(),
                },
            },
            "description": CREDENTIALS.description,
        });
        let mut property = planning::json_schema();
        property["description"] = json!(PLANNING.description);
        schema["properties"][PLANNING.key] = property;
        for field in HOOK_SETTINGS {
            let mut property = match field.key {
                "hookTrust" => json!({
                    "type": "array",
                    "items": {"type": "string", "pattern": super::HOOK_TRUST_HASH_PATTERN},
                    "uniqueItems": true,
                }),
                _ => json!({"type": "boolean"}),
            };
            property["description"] = json!(field.description);
            schema["properties"][field.key] = property;
        }
        let mut property = sandbox::json_schema();
        property["description"] = json!(SANDBOX.description);
        schema["properties"][SANDBOX.key] = property;
        let defaults = SETTINGS_DEFAULTS.builtin_value();
        for field in MODEL_AND_TOOL_SETTINGS
            .into_iter()
            .chain(INTEGRATION_SETTINGS)
            .chain(SESSION_AND_OPS_SETTINGS)
        {
            let field_schema = super::SettingsInput::field_schema(field.key)
                .expect("published setting must have an input field schema");
            let mut property = typed_field_json_schema(&field_schema);
            if let Some(default) = field.default_path.and_then(|key| defaults.get(key)) {
                property["default"] = default.clone();
            }
            property["description"] = json!(field.description);
            schema["properties"][field.key] = property;
        }
        schema
    }

    /// 按 kiana-json 的键序和数字格式渲染发布文档。
    pub fn settings_schema_json() -> String {
        let mut text = stringify_pretty(&sort_js_keys(&generate_settings_schema()), 2);
        text.push('\n');
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_key_matches_snapshot() {
        let expected = FieldSchema::settings_record(SettingsRecord::Env);
        assert_eq!(SettingsInput::field_schema("env").as_ref(), Some(&expected));
        assert_eq!(Settings::field_schema("env"), Some(expected));

        let raw = kiana_json::js_parse::parse(r#"{"env":{"Z":1.0,"A":true}}"#).unwrap();
        let parsed: SettingsInput = serde_json::from_value(raw).unwrap();
        let env = Value::Object(parsed.env.unwrap().into_iter().collect());
        assert_eq!(
            kiana_json::js_object::stringify(&env),
            r#"{"Z":"1","A":"true"}"#
        );
    }
}
