//! 维护发布 schema 与严格校验共享的顶层设置清单。
//!
//! 类型化字段复用 `schema` 模块声明的约束。生成器从输入形状展开属性，从
//! `SettingsDefaults` 取静态默认值。严格校验沿用运行期形状及管理员策略规则。

use std::sync::LazyLock;

use kiana_json::js_object::{sort_js_keys, stringify_pretty};
use serde_json::{Map, Value, json};

use super::defaults::SettingsDefaults;
use super::schema::{MAX_SAFE_INTEGER, Settings, SettingsInput};
use super::strict::{
    FieldConstraint, FieldKind, FieldSchema, PERMISSION_MODES, SettingsRecord, continuity_schema,
    cron_schema, permission_rule_schema, permissions_schema, strict_permissions_schema,
};

/// 顶层字段约束的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaFieldKind {
    /// 复用 `SettingsInput` 或 `Settings` 的字段声明。
    Typed,
    /// 设置文件格式版本。
    SettingsVersion,
    /// 权限模式、规则和工作区范围。
    Permissions,
    /// 按事件组织的 hooks。
    Hooks,
    /// 会话连续性设置。
    Continuity,
    /// 定时任务设置。
    Cron,
    /// 管理员策略开关。
    PolicyFlag,
    /// 管理员的 MCP 服务器匹配列表。
    PolicyServers,
}

/// 顶层字段对外发布的名称、约束和编辑器说明。
pub struct SchemaFieldMeta {
    /// 设置文件中的 JSON 键。
    pub key: &'static str,
    /// 决定从哪里取得字段约束。
    pub kind: SchemaFieldKind,
    /// 字符串枚举从类型声明获取选项，联合类型使用各分支自身的约束。
    pub enum_values: Option<&'static [&'static str]>,
    /// 静态默认值对象中的顶层键，缺失时省略 schema 的 `default`。
    pub default_path: Option<&'static str>,
    /// 编辑器补全时显示的说明。
    pub description: &'static str,
    /// 是否属于直接从原始设置读取的四个区块。
    pub raw_only: bool,
    /// 是否为编辑器、文件版本或配置档使用的文件级元数据。
    pub metadata: bool,
}

impl SchemaFieldMeta {
    const fn typed(key: &'static str, description: &'static str) -> Self {
        Self {
            key,
            kind: SchemaFieldKind::Typed,
            enum_values: None,
            default_path: Some(key),
            description,
            raw_only: false,
            metadata: false,
        }
    }

    const fn specialized(
        key: &'static str,
        kind: SchemaFieldKind,
        description: &'static str,
    ) -> Self {
        Self {
            kind,
            default_path: None,
            ..Self::typed(key, description)
        }
    }

    const fn raw(key: &'static str, kind: SchemaFieldKind, description: &'static str) -> Self {
        Self {
            raw_only: true,
            ..Self::specialized(key, kind, description)
        }
    }

    const fn metadata(key: &'static str, kind: SchemaFieldKind, description: &'static str) -> Self {
        Self {
            metadata: true,
            ..Self::specialized(key, kind, description)
        }
    }

    fn input_schema(&self) -> FieldSchema {
        match self.kind {
            SchemaFieldKind::Typed => SettingsInput::field_schema(self.key)
                .expect("published setting must have an input field schema"),
            SchemaFieldKind::Permissions => permissions_schema(permission_rule_schema()),
            _ => self.strict_schema(),
        }
    }

    pub(super) fn strict_schema(&self) -> FieldSchema {
        match self.kind {
            SchemaFieldKind::Typed => Settings::field_schema(self.key)
                .or_else(|| SettingsInput::field_schema(self.key))
                .expect("typed setting must have a field schema"),
            SchemaFieldKind::SettingsVersion => FieldSchema::non_negative_integer(),
            SchemaFieldKind::Permissions => strict_permissions_schema(),
            SchemaFieldKind::Hooks => FieldSchema::object_any(),
            SchemaFieldKind::Continuity => continuity_schema(),
            SchemaFieldKind::Cron => cron_schema(),
            SchemaFieldKind::PolicyFlag => FieldSchema::disable_flag(),
            SchemaFieldKind::PolicyServers => FieldSchema::array(FieldSchema::any()),
        }
    }
}

use SchemaFieldKind::{
    Continuity, Cron, Hooks, Permissions, PolicyFlag, PolicyServers, SettingsVersion, Typed,
};

/// 返回发布 schema 和严格校验使用的完整顶层字段表。
pub fn settings_schema_fields() -> &'static [SchemaFieldMeta] {
    static FIELDS: LazyLock<Vec<SchemaFieldMeta>> = LazyLock::new(|| {
        let mut fields = vec![
            SchemaFieldMeta::metadata("$schema", Typed, "供编辑器加载的 JSON Schema 地址。"),
            SchemaFieldMeta::typed("lastChangelogVersion", "上次已查看的更新日志版本。"),
            SchemaFieldMeta::typed("defaultProvider", "新会话优先使用的模型提供方。"),
            SchemaFieldMeta::typed("defaultModel", "新会话优先使用的模型 ID。"),
            SchemaFieldMeta::typed("defaultThinkingLevel", "默认思考级别。"),
            SchemaFieldMeta::typed("modelThinkingLevels", "按提供方和模型指定思考级别。"),
            SchemaFieldMeta::typed("transport", "模型请求使用的传输方式。"),
            SchemaFieldMeta::typed("sessionShareDestination", "分享会话时使用的服务。"),
            SchemaFieldMeta::typed("steeringMode", "引导消息的发送方式。"),
            SchemaFieldMeta::typed("followUpMode", "后续消息的发送方式。"),
            SchemaFieldMeta::typed("theme", "交互界面使用的颜色主题。"),
            SchemaFieldMeta::typed("compaction", "对话压缩的开关、令牌预算和按模型覆盖。"),
            SchemaFieldMeta::typed("branchSummary", "分支摘要的令牌预算和提示设置。"),
            SchemaFieldMeta::typed("retry", "代理与模型提供方的重试设置。"),
            SchemaFieldMeta::typed("hideThinkingBlock", "隐藏模型的思考内容。"),
            SchemaFieldMeta::typed("showCacheMissNotices", "显示模型缓存未命中的提示。"),
            SchemaFieldMeta::typed("externalEditor", "编辑输入时调用的外部编辑器。"),
            SchemaFieldMeta::typed("shellPath", "旧版 Shell 路径，现用 shell.path。"),
            SchemaFieldMeta::typed("quietStartup", "缩减启动时显示的信息。"),
            SchemaFieldMeta::typed("defaultProjectTrust", "默认项目受信策略。"),
            SchemaFieldMeta::typed(
                "shellCommandPrefix",
                "旧版 Shell 命令前缀，现用 shell.commandPrefix。",
            ),
            SchemaFieldMeta::typed("npmCommand", "调用 npm 时使用的命令及参数。"),
            SchemaFieldMeta::typed("collapseChangelog", "折叠启动时显示的更新日志。"),
            SchemaFieldMeta::typed("enableInstallTelemetry", "允许发送安装遥测。"),
            SchemaFieldMeta::typed("enableAnalytics", "允许匿名使用统计。"),
            SchemaFieldMeta::typed("trackingId", "匿名使用统计标识。"),
            SchemaFieldMeta::typed("packages", "加载的资源包及其筛选条件。"),
            SchemaFieldMeta::typed("extensions", "加载的扩展路径。"),
            SchemaFieldMeta::typed("deviceId", "安装设备标识。"),
            SchemaFieldMeta::typed("skills", "加载的技能路径，兼容旧版对象写法。"),
            SchemaFieldMeta::typed("prompts", "加载的提示词模板路径。"),
            SchemaFieldMeta::typed("themes", "加载的主题文件路径。"),
            SchemaFieldMeta::typed("enableSkillCommands", "启用技能斜杠命令。"),
            SchemaFieldMeta::typed("terminal", "终端图片、颜色、链接和渲染设置。"),
            SchemaFieldMeta::typed("images", "控制发给模型的图片及其尺寸。"),
            SchemaFieldMeta::typed("ui", "交互界面的语言和粘贴折叠设置。"),
            SchemaFieldMeta::typed("notifications", "控制终端通知和可选的 OSC 9 通道。"),
            SchemaFieldMeta::typed("workbench", "启用工作台并控制只读模式。"),
            SchemaFieldMeta::typed("diff", "差异视图的高亮、上下文和行号设置。"),
            SchemaFieldMeta::typed("statusLine", "状态栏条目、命令及刷新设置。"),
            SchemaFieldMeta::typed("terminalTitle", "终端标题和标题模板。"),
            SchemaFieldMeta::typed("accessibility", "交互界面的线性阅读模式。"),
            SchemaFieldMeta::typed("enabledModels", "限定模型选择器和切换命令中的模型。"),
            SchemaFieldMeta::typed("defaultTools", "默认启用的工具，可用加减前缀调整低层列表。"),
            SchemaFieldMeta::typed("doubleEscapeAction", "连按两次 Escape 的动作。"),
            SchemaFieldMeta::typed("treeFilterMode", "会话树的默认筛选方式。"),
            SchemaFieldMeta::typed("thinkingBudgets", "各思考级别的令牌预算。"),
            SchemaFieldMeta::typed("editorPaddingX", "输入编辑器的水平内边距。"),
            SchemaFieldMeta::typed("outputPad", "消息和工具输出的水平内边距。"),
            SchemaFieldMeta::typed("autocompleteMaxVisible", "补全列表同时显示的最大条目数。"),
            SchemaFieldMeta::typed("showHardwareCursor", "显示终端硬件光标。"),
            SchemaFieldMeta::typed("markdown", "Markdown 代码块缩进和 Mermaid 渲染设置。"),
            SchemaFieldMeta::typed("warnings", "会话中显示的额外警告。"),
            SchemaFieldMeta::typed("codemode", "代码模式和内联工具声明的令牌预算。"),
            SchemaFieldMeta::typed("sessionDir", "会话文件的保存目录。"),
            SchemaFieldMeta::typed("httpProxy", "启动时使用的 HTTP 和 HTTPS 代理地址。"),
            SchemaFieldMeta::typed("httpIdleTimeoutMs", "HTTP 请求的空闲超时，单位为毫秒。"),
            SchemaFieldMeta::typed("cacheWarming", "模型缓存的预热方式。"),
            SchemaFieldMeta::typed(
                "websocketConnectTimeoutMs",
                "WebSocket 建连超时，单位为毫秒。",
            ),
            SchemaFieldMeta::typed("tuiMode", "交互界面使用普通或全屏模式。"),
            SchemaFieldMeta::typed("fullscreenExitOutput", "退出全屏时显示的内容。"),
            SchemaFieldMeta::typed("fullscreenScrollbar", "全屏滚动条的显示方式。"),
            SchemaFieldMeta::typed("fullscreenCopyOnSelect", "全屏中选择文本后自动复制。"),
            SchemaFieldMeta::typed(
                "fullscreenWheelScrollLines",
                "全屏中每次滚轮事件滚动的行数。",
            ),
            SchemaFieldMeta::typed("queueMode", "旧版引导消息设置，现用 steeringMode。"),
            SchemaFieldMeta::typed("websockets", "旧版 WebSocket 开关，现用 transport。"),
            SchemaFieldMeta::typed("shell", "Shell 路径、执行限制和快照设置。"),
            SchemaFieldMeta::typed("background", "后台任务并发数和保留时长。"),
            SchemaFieldMeta::typed("env", "为会话及其子进程设置环境变量。"),
            SchemaFieldMeta::metadata("profiles", Typed, "可按名称启用的设置配置组。"),
            SchemaFieldMeta::metadata("settingsVersion", SettingsVersion, "设置文件的格式版本。"),
            SchemaFieldMeta::raw(
                "permissions",
                Permissions,
                "工具权限模式、规则和工作区范围。",
            ),
            SchemaFieldMeta::raw("hooks", Hooks, "按会话事件触发的 hooks。"),
            SchemaFieldMeta::raw("continuity", Continuity, "会话连续性及其状态保存设置。"),
            SchemaFieldMeta::raw("cron", Cron, "定时任务的开关、目录和执行间隔。"),
            SchemaFieldMeta::specialized(
                "allowManagedPermissionRulesOnly",
                PolicyFlag,
                "允许与询问规则仅采用管理员层，拒绝规则仍跨层合并。",
            ),
            SchemaFieldMeta::specialized(
                "allow_managed_permission_rules_only",
                PolicyFlag,
                "allowManagedPermissionRulesOnly 的兼容拼写。",
            ),
            SchemaFieldMeta::specialized(
                "allowManagedHooksOnly",
                PolicyFlag,
                "仅采用管理员提供的 hooks。",
            ),
            SchemaFieldMeta::specialized(
                "allow_managed_hooks_only",
                PolicyFlag,
                "allowManagedHooksOnly 的兼容拼写。",
            ),
            SchemaFieldMeta::specialized(
                "disableBypassPermissionsMode",
                PolicyFlag,
                "禁用绕过权限检查的模式。",
            ),
            SchemaFieldMeta::specialized(
                "disable_bypass_permissions_mode",
                PolicyFlag,
                "disableBypassPermissionsMode 的兼容拼写。",
            ),
            SchemaFieldMeta::specialized(
                "allowedMcpServers",
                PolicyServers,
                "管理员允许的 MCP 服务器匹配列表。",
            ),
            SchemaFieldMeta::specialized(
                "allowed_mcp_servers",
                PolicyServers,
                "allowedMcpServers 的兼容拼写。",
            ),
            SchemaFieldMeta::specialized(
                "deniedMcpServers",
                PolicyServers,
                "管理员禁止的 MCP 服务器匹配列表。",
            ),
            SchemaFieldMeta::specialized(
                "denied_mcp_servers",
                PolicyServers,
                "deniedMcpServers 的兼容拼写。",
            ),
        ];
        for field in &mut fields {
            if field.kind == Typed
                && let FieldKind::Enum(values) = field.input_schema().kind
            {
                field.enum_values = Some(values);
            }
        }
        fields
    });
    &FIELDS
}

/// 生成设置文件的 draft 2020-12 JSON Schema。默认值仅来自静态设置。
pub fn generate_settings_schema() -> Value {
    let defaults = SettingsDefaults::default().schema_value();
    let properties = settings_schema_fields()
        .iter()
        .map(|field| {
            let default = field.default_path.and_then(|key| defaults.get(key));
            let mut property = json_field(&field.input_schema(), default);
            property["description"] = json!(field.description);
            (field.key.to_owned(), property)
        })
        .collect::<Map<_, _>>();

    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$comment": "由 kiana-settings-schema 生成，请在源码中修改设置定义。",
        "title": "Kiana 设置",
        "type": "object",
        "additionalProperties": true,
        "properties": properties,
    })
}

/// 按 kiana-json 的键序和数字格式写出两空格缩进的发布文档，末尾追加一个换行。
pub fn settings_schema_json() -> String {
    let mut text = stringify_pretty(&sort_js_keys(&generate_settings_schema()), 2);
    text.push('\n');
    text
}

fn json_field(schema: &FieldSchema, default: Option<&Value>) -> Value {
    let mut property = match &schema.kind {
        FieldKind::Any => json!({}),
        FieldKind::Bool => json!({ "type": "boolean" }),
        FieldKind::String if schema.constraint == Some(FieldConstraint::Nullable) => {
            json!({ "type": ["string", "null"] })
        }
        FieldKind::String => json!({ "type": "string" }),
        FieldKind::Number => json!({ "type": "number" }),
        FieldKind::Object | FieldKind::RequiredObject(_) => {
            let properties = schema
                .fields
                .iter()
                .map(|(key, child)| {
                    let child_default = default.and_then(|value| value.get(key));
                    (key.clone(), json_field(child, child_default))
                })
                .collect::<Map<_, _>>();
            let mut object =
                json!({ "type": "object", "additionalProperties": schema.allow_unknown });
            if !properties.is_empty() {
                object["properties"] = Value::Object(properties);
            }
            if let FieldKind::RequiredObject(required) = schema.kind {
                object["required"] = json!(required);
            }
            object
        }
        FieldKind::Array => {
            let mut array = json!({ "type": "array" });
            if let Some(items) = &schema.items {
                array["items"] = json_field(items, None);
            }
            array
        }
        FieldKind::StringOrArray => json!({
            "anyOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }]
        }),
        FieldKind::StringOrBool => json!({ "type": ["string", "boolean"] }),
        FieldKind::DisableFlag => json!({
            "anyOf": [{ "type": "boolean" }, { "type": "string", "enum": ["disable", "true"] }]
        }),
        FieldKind::Enum(values) => json!({ "type": "string", "enum": values }),
        FieldKind::PermissionMode => {
            json!({ "type": "string", "enum": PERMISSION_MODES.map(|mode| mode.as_str()) })
        }
        FieldKind::Record { items, .. } => json!({
            "type": "object",
            "patternProperties": { "^.*$": json_field(items, None) },
        }),
        FieldKind::SettingsRecord(SettingsRecord::Env) => json!({
            "type": ["object", "null"],
            "propertyNames": { "minLength": 1, "pattern": "^[^=\\u0000]+$" },
            "additionalProperties": { "type": ["string", "number", "boolean"] },
        }),
        FieldKind::SettingsRecord(SettingsRecord::Profiles) => json!({
            "type": "object",
            "additionalProperties": { "type": "object" },
        }),
        FieldKind::Union(alternatives) => json!({
            "anyOf": alternatives.iter().map(|field| json_field(field, None)).collect::<Vec<_>>(),
        }),
        FieldKind::NonNegativeNumber => json!({ "type": "number", "minimum": 0 }),
        FieldKind::NonNegativeInteger => json!({ "type": "integer", "minimum": 0 }),
        FieldKind::NonNegativeSafeInteger => {
            json!({ "type": "integer", "minimum": 0, "maximum": MAX_SAFE_INTEGER })
        }
        FieldKind::NumberLiterals(values) => json!({ "type": "number", "enum": values }),
        FieldKind::BoolLiteral(value) => json!({ "type": "boolean", "const": value }),
    };
    if let Some(default) = default {
        property["default"] = default.clone();
    }
    property
}
