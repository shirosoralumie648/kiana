//! Public keys and descriptions shared by config editing, validation and schema output.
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

const SESSION_AND_OPS_SETTINGS: [SchemaFieldMeta; 5] = [
    SchemaFieldMeta {
        key: "sessionRetention",
        description: "会话保留、试运行及回收站设置。",
        ..PLANNING
    },
    SchemaFieldMeta {
        key: "pm",
        description: "个人管家位置。默认 local，可使用 cloud 或自托管地址。仅由用户设置指定。",
        ..PLANNING
    },
    SchemaFieldMeta {
        key: "backup",
        description: "加密备份默认关闭。仅全局用户文件可授权。content 默认为 text，full 增加工具历史和摘要。includeThinking 默认关闭。",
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

pub(in crate::settings) const MODEL_AND_TOOL_SETTINGS: [SchemaFieldMeta; 9] = [
    SchemaFieldMeta {
        key: "fallbackDisabled",
        description: "按原因关闭备用模型切换：insufficient_balance、quota_exhausted、service_error、network_error、model_offline、overloaded。",
        ..PLANNING
    },
    SchemaFieldMeta {
        key: "fallbackModels",
        default_path: Some("fallbackModels"),
        description: "按声明顺序尝试的备用模型。",
        ..PLANNING
    },
    SchemaFieldMeta {
        key: "fastModel",
        description: "使用 /fast 切换的模型，格式为 provider/model。",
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
