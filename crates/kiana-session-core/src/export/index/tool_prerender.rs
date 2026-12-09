//! 从原始会话条目预渲染工具，并保留 JS 对象的合并语义。

use indexmap::IndexMap;
use kiana_ai::types::{JsonValue, UserContentBlock};
use kiana_json::js_string::{is_truthy as js_truthy, js_string};

use super::{ExportError, RenderedToolHtml, RenderedToolResult, ToolHtmlRenderer};

/// 模板直接渲染的工具集合（不走 TUI→ANSI→HTML 预渲染管线）。
///
/// TS: `index.ts#TEMPLATE_RENDERED_TOOLS`。`template.js` 只为这五个工具提供内联
/// HTML 分支；`grep`/`find`/`powershell` 与所有扩展工具都走预渲染（没有预渲染时
/// 退化为工具名 + `JSON.stringify(args, null, 2)` + 文本结果）。
const TEMPLATE_RENDERED_TOOLS: [&str; 5] = ["bash", "read", "write", "edit", "ls"];

/// `Object.prototype` 上的自有属性名（含 `__proto__` 访问器）。
///
/// TS 的 `renderedTools` 是普通对象字面量 `{}`，`renderedTools[id]` 的读取会走原型链：
/// `hasOwnProperty`/`constructor`/`toString`/`valueOf` 等键即使从未被赋值也返回真值，
/// 于是 `existing || !TEMPLATE_RENDERED_TOOLS.has(toolName)` 成立（模板内联渲染的工具
/// 也会调用 `renderResult`）。赋值时只有 `__proto__` 特殊：它是访问器，赋值改写原型而
/// **不会**创建自有可枚举键，`JSON.stringify` 因而看不到它。
const OBJECT_PROTOTYPE_PROPERTIES: [&str; 12] = [
    "__proto__",
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// 该键是否命中 `Object.prototype`（读取结果为真值）。
fn is_object_prototype_property(key: &str) -> bool {
    OBJECT_PROTOTYPE_PROPERTIES.contains(&key)
}

/// `renderedTools` 普通对象的原型语义。
///
/// TS 的 `renderedTools` 是对象字面量 `{}`：读取走原型链（`Object.prototype` 的成员，
/// 以及 `__proto__` 赋值换上的自定义原型对象），赋值只有 `__proto__` 走访问器（改写
/// 原型、不建自有键）。导出只序列化自有可枚举键，因此把「自有键」与「自定义原型」分开。
#[derive(Debug, Default)]
struct RenderedToolsMap {
    /// 自有可枚举键（顺序 = 首次赋值顺序）。
    own: IndexMap<String, RenderedToolHtml>,
    /// `renderedTools["__proto__"] = {...}` 换上的原型对象。
    proto: Option<RenderedToolHtml>,
}

/// `renderedTools[key]` 读到的一个值。
///
/// 真值判断与对象展开的语义不同：继承到的字符串 `""` 是假值，展开则按字符建索引键。
#[derive(Debug, Clone)]
enum ExistingTool {
    /// 自有键 / `Object.prototype` 成员 / `__proto__` getter：按对象处理。
    Object(RenderedToolHtml),
    /// 从自定义原型继承到的字符串字段（`callHtml` 等）。
    String(String),
}

impl ExistingTool {
    /// JS 真值：对象恒真；字符串非空为真。
    fn is_truthy(&self) -> bool {
        match self {
            ExistingTool::Object(_) => true,
            ExistingTool::String(value) => !value.is_empty(),
        }
    }

    /// `{...existing}` 的自有可枚举字段。
    ///
    /// 字符串按索引展开成字符键（`{"0":"a",...}`）；JS 按 UTF-16 code unit 展开，
    /// 这里按 Unicode 标量展开（孤立代理项无法用 Rust `String` 表示，与 §8 决定 31 一致）。
    fn spread(&self) -> RenderedToolHtml {
        match self {
            ExistingTool::Object(object) => object.clone(),
            ExistingTool::String(value) => RenderedToolHtml {
                spread_character_keys: value
                    .chars()
                    .enumerate()
                    .map(|(index, character)| (index.to_string(), character.to_string()))
                    .collect(),
                ..Default::default()
            },
        }
    }
}

impl RenderedToolsMap {
    /// `renderedTools[key]`（原型链读取）。
    fn read(&self, key: &str) -> Option<ExistingTool> {
        if let Some(own) = self.own.get(key) {
            return Some(ExistingTool::Object(own.clone()));
        }
        if key == "__proto__" {
            // `Object.prototype.__proto__` 的 getter 返回当前原型（未换原型时是
            // Object.prototype）；结果总是对象（真值）。
            return Some(ExistingTool::Object(self.proto.clone().unwrap_or_default()));
        }
        if let Some(value) = self.proto.as_ref().and_then(|proto| match key {
            "callHtml" => proto.call_html.clone(),
            "resultHtmlCollapsed" => proto.result_html_collapsed.clone(),
            "resultHtmlExpanded" => proto.result_html_expanded.clone(),
            // 原型对象上只有这三类自有键：命名字段与字符串展开出的索引键。
            _ => proto.spread_character_keys.get(key).cloned(),
        }) {
            return Some(ExistingTool::String(value));
        }
        is_object_prototype_property(key).then(|| ExistingTool::Object(RenderedToolHtml::default()))
    }

    /// `renderedTools[key] = value`：`__proto__` 走访问器，其余建自有键。
    fn write(&mut self, key: &str, value: RenderedToolHtml) {
        if key == "__proto__" {
            self.proto = Some(value);
        } else {
            self.own.insert(key.to_string(), value);
        }
    }
}

/// `msg.content` → `Vec<UserContentBlock>`（TS 原样把数组传给渲染器）。
///
/// 跨 crate 的渲染器接口冻结为 `&[UserContentBlock]`，因此只保留能解析成
/// `TextContent`/`ImageContent` 的块；未知块类型与未知字段无法穿过该接口
/// （残余偏差，见模块报告）。
fn user_content_blocks(value: Option<&JsonValue>) -> Vec<UserContentBlock> {
    let Some(JsonValue::Array(blocks)) = value else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| serde_json::from_value(block.clone()).ok())
        .collect()
}

/// V8 解引用 `null` / `undefined` 的 `TypeError.message`。
///
/// TS 的 `preRenderCustomTools` 对 `msg.role`、`block.type` 不做防护：`undefined`
/// 与 `null` 都会抛出（原始值/数组的属性访问只得到 `undefined`，不抛）。
fn js_null_deref_error(receiver: Option<&JsonValue>, property: &str) -> ExportError {
    // 只在 `entry.message` 缺失（undefined）或为 null、以及内容块为 null 时调用。
    let receiver_name = match receiver {
        Some(JsonValue::Null) => "null",
        _ => "undefined",
    };
    ExportError::Session {
        message: format!(
            include_str!("../assets/legacy_property_read_error.txt"),
            receiver = receiver_name,
            property = property,
        ),
    }
}

/// 预渲染自定义工具（TS `preRenderCustomTools`，内部函数）。
///
/// 按 TS 原样遍历**原始 JSON 条目**（`sm.getEntries()` 是 `JSON.parse` 的结果，
/// 不经过 typed 视图）：typed 模型无法解析的消息（未知内容块、缺省字段）仍会走到
/// 渲染器。`TEMPLATE_RENDERED_TOOLS` 里的工具不预渲染；已存在的 `renderedTools[id]`
/// 在合并结果时保留 `callHtml`。
///
/// `renderedTools` 在 TS 里是普通对象，这里复刻其原型语义（见 [`RenderedToolsMap`]）；
/// 字符串展开按 Unicode 标量而非 UTF-16 code unit（孤立代理项不可表示，§8 决定 31）。
///
/// TS 对 `msg.role` / `block.type` 的**无防护**解引用在畸形数据上是可观察行为：
/// `message` 缺失或为 `null`、assistant 内容数组里出现 `null` 块时抛出
/// `TypeError` 并中止导出（[`ExportError::Session`] 承载逐字消息）。
pub(super) fn pre_render_custom_tools(
    entries: &[JsonValue],
    tool_renderer: &mut dyn ToolHtmlRenderer,
) -> Result<IndexMap<String, RenderedToolHtml>, ExportError> {
    let mut rendered_tools = RenderedToolsMap::default();

    for entry in entries {
        if entry.get("type").and_then(JsonValue::as_str) != Some("message") {
            continue;
        }
        // TS: `const msg = entry.message;` 后立刻读 `msg.role`。
        let Some(message) = entry.get("message").filter(|message| !message.is_null()) else {
            return Err(js_null_deref_error(entry.get("message"), "role"));
        };
        match message.get("role").and_then(JsonValue::as_str) {
            Some("assistant") => {
                // TS: `Array.isArray(msg.content)`。
                let Some(content) = message.get("content").and_then(JsonValue::as_array) else {
                    continue;
                };
                for block in content {
                    // TS 不跳过 `null` 块：`block.type` 直接抛 TypeError。
                    if block.is_null() {
                        return Err(js_null_deref_error(Some(block), "type"));
                    }
                    if block.get("type").and_then(JsonValue::as_str) != Some("toolCall") {
                        continue;
                    }
                    let name_value = block.get("name");
                    // `TEMPLATE_RENDERED_TOOLS.has(block.name)`：只有字符串能命中集合
                    // （非字符串值在 Set 里永远不相等）。
                    if name_value
                        .and_then(JsonValue::as_str)
                        .is_some_and(|name| TEMPLATE_RENDERED_TOOLS.contains(&name))
                    {
                        continue;
                    }
                    // TS 把 id/name 原值作为对象键与渲染器入参；Rust 的渲染器接口是
                    // `&str`，按 JS `String()` 语义转换（对象键本来就是 ToPropertyKey）。
                    let tool_call_id = js_string(block.get("id"));
                    let tool_name = js_string(name_value);
                    // 借用原始值（TS 也原样传引用）：克隆深嵌套 `arguments` 会递归。
                    let null_arguments = JsonValue::Null;
                    let arguments = block.get("arguments").unwrap_or(&null_arguments);
                    let call_html = tool_renderer.render_call(&tool_call_id, &tool_name, arguments);
                    // TS 的 `if (callHtml)`：空串为假值，不写入。
                    if let Some(call_html) = call_html.filter(|html| !html.is_empty()) {
                        rendered_tools.write(
                            &tool_call_id,
                            RenderedToolHtml {
                                call_html: Some(call_html),
                                ..Default::default()
                            },
                        );
                    }
                }
            }
            Some("toolResult") => {
                let tool_call_id_value = message.get("toolCallId");
                // TS `msg.toolCallId &&`：`undefined`/`null`/`""`/`0`/`false` 跳过。
                if !js_truthy(tool_call_id_value) {
                    continue;
                }
                let tool_call_id = js_string(tool_call_id_value);
                // TS `msg.toolName || ""`（空串与其它假值都变成空串）。
                let tool_name = match message.get("toolName") {
                    Some(value) if js_truthy(Some(value)) => js_string(Some(value)),
                    _ => String::new(),
                };
                let existing = rendered_tools.read(&tool_call_id);
                // `existing || !TEMPLATE_RENDERED_TOOLS.has(toolName)`
                let existing_truthy = existing.as_ref().is_some_and(ExistingTool::is_truthy);
                if !existing_truthy && TEMPLATE_RENDERED_TOOLS.contains(&tool_name.as_str()) {
                    continue;
                }
                let content = user_content_blocks(message.get("content"));
                // 借用 `details`（TS 原样传引用）；克隆深嵌套值会递归。
                let null_details = JsonValue::Null;
                let details = message.get("details").unwrap_or(&null_details);
                let is_error = js_truthy(message.get("isError"));
                let rendered = tool_renderer.render_result(
                    &tool_call_id,
                    &tool_name,
                    &content,
                    details,
                    is_error,
                );
                if let Some(RenderedToolResult {
                    collapsed,
                    expanded,
                }) = rendered
                {
                    // `{...existing, resultHtmlCollapsed, resultHtmlExpanded}`：展开
                    // 保留 `callHtml`，两个结果字段覆盖。
                    let mut value = existing
                        .as_ref()
                        .map(ExistingTool::spread)
                        .unwrap_or_default();
                    value.result_html_collapsed = collapsed;
                    value.result_html_expanded = Some(expanded);
                    rendered_tools.write(&tool_call_id, value);
                }
            }
            _ => {}
        }
    }

    Ok(rendered_tools.own)
}
