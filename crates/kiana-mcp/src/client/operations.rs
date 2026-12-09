//! 实现连接探测以及工具、资源、资源模板和提示模板的类型化客户端操作。
//! 管理列表分页、游标校验以及单页和全量结果的组装。

use std::collections::HashSet;
use std::future::Future;

use serde_json::{Map, Value};
use tokio::sync::oneshot;

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::McpError;
use crate::protocol_types::{
    CallToolResult, GetPromptResult, ListPromptsResult, ListResourceTemplatesResult,
    ListResourcesResult, Prompt, ReadResourceResult, Resource, ResourceTemplate, Tool,
};

use super::requests::await_pending;
use super::validation::{
    to_prompt, to_resource, to_resource_template, to_tool, validate_call_tool_result,
    validate_get_prompt_result, validate_read_resource_result,
};
use super::{MAX_LIST_PAGES, McpClient, McpRequestOptions};

mod modern;

/// 一页分页结果（`validateListPage` 的返回）。
pub(super) struct ListPage {
    items: Vec<Map<String, Value>>,
    pub(super) next_cursor: Option<String>,
}

/// `listPage(...)` 已发出、尚未解析的一页请求。
struct StartedPage {
    request: Result<oneshot::Receiver<Result<Value, McpTransportError>>, McpTransportError>,
}

type ItemValidator = fn(&Map<String, Value>) -> bool;

/// 等一页并校验（`validateListPage`）。
async fn drive_list_page(
    method: &str,
    key: &str,
    is_item: ItemValidator,
    started: StartedPage,
) -> Result<ListPage, McpTransportError> {
    let value = match started.request {
        Ok(receiver) => await_pending(receiver).await?,
        Err(error) => return Err(error),
    };
    validate_list_page(method, key, &value, is_item)
}

/// `listAll(...)`：第一页已同步发出，后续页在 await 里逐页发出。
///
/// 每一页请求都用**同一个** `options`（同一个 signal/timeout/progress 回调，§13.4）。
///
/// 与 TS 的循环形状一致：请求在**每轮开头**发出。第 [`MAX_LIST_PAGES`] 页仍带
/// `nextCursor` 时循环直接结束并抛错，**不会**再发第 1001 个请求（评审 finding 1：
/// 修复前在每轮末尾预取下一页，导致多派发一次、多消耗一个 id）。
async fn drive_list_all(
    client: &McpClient,
    method: &str,
    key: &str,
    is_item: ItemValidator,
    options: &McpRequestOptions,
    first: StartedPage,
) -> Result<Vec<Map<String, Value>>, McpTransportError> {
    let mut items: Vec<Map<String, Value>> = Vec::new();
    let mut cursors: HashSet<String> = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut next = Some(first);
    for _page in 0..MAX_LIST_PAGES {
        let started = match next.take() {
            Some(started) => started,
            None => client.start_list_page(method, key, is_item, cursor.as_deref(), options),
        };
        let page = drive_list_page(method, key, is_item, started).await?;
        items.extend(page.items);
        let Some(next_cursor) = page.next_cursor else {
            return Ok(items);
        };
        if !cursors.insert(next_cursor.clone()) {
            return Err(McpTransportError::new(format!(
                "MCP {method} returned duplicate cursor: {next_cursor}"
            )));
        }
        cursor = Some(next_cursor);
    }
    Err(McpTransportError::new(format!(
        "MCP {method} exceeded {MAX_LIST_PAGES} pages"
    )))
}

/// `validateListPage(method, key, value, isItem)`：校验一页列表并返回元素的原始对象。
///
/// `value` 必须是对象、`value[key]` 必须是数组，每个元素必须是对象且通过 `is_item`
/// （工具/资源/模板的形状检查）；否则分别得到 `Invalid MCP <method> result` 与
/// `Invalid entry in MCP <method> result`。
///
/// `nextCursor` 缺省、`null` 或空串都表示最后一页（有些服务器用它代替省略 cursor）；其他
/// 非字符串值是错误 `Invalid MCP <method> cursor`。元素保留原始键序，类型化转换由调用方
/// （`to_tool`/`to_resource`/...）完成。
pub(super) fn validate_list_page(
    method: &str,
    key: &str,
    value: &Value,
    is_item: ItemValidator,
) -> Result<ListPage, McpTransportError> {
    let Some(map) = value.as_object() else {
        return Err(McpTransportError::from(McpError::invalid_result(method)));
    };
    let Some(Value::Array(items)) = map.get(key) else {
        return Err(McpTransportError::from(McpError::invalid_result(method)));
    };
    let mut validated = Vec::with_capacity(items.len());
    for item in items {
        let Some(object) = item.as_object() else {
            return Err(McpTransportError::from(McpError::invalid_result_entry(
                method,
            )));
        };
        if !is_item(object) {
            return Err(McpTransportError::from(McpError::invalid_result_entry(
                method,
            )));
        }
        validated.push(object.clone());
    }
    // 有些服务器用 `null` 或 `""` 结束分页，而不是省略 cursor。
    let next_cursor = match map.get("nextCursor") {
        None | Some(Value::Null) => None,
        Some(Value::String(cursor)) if cursor.is_empty() => None,
        Some(Value::String(cursor)) => Some(cursor.clone()),
        Some(_) => return Err(McpTransportError::from(McpError::invalid_cursor(method))),
    };
    Ok(ListPage {
        items: validated,
        next_cursor,
    })
}

/// `isTool`：`typeof tool.name === "string" && isObject(tool.inputSchema)`。
pub(super) fn is_tool(tool: &Map<String, Value>) -> bool {
    tool.get("name").is_some_and(Value::is_string)
        && tool.get("inputSchema").is_some_and(Value::is_object)
}

/// `isPrompt`：`name` 是字符串。
///
/// `arguments` 的成员形状在 [`to_prompt`] 里按宽松规则读取（不是对象的成员被跳过）；
/// 列表页校验只要求 prompt 本身可识别，与 TS 的 `isPrompt` 一致。
fn is_prompt(prompt: &Map<String, Value>) -> bool {
    prompt.get("name").is_some_and(Value::is_string)
}

/// `isResource`：`uri` 是字符串且 `name` 缺省或为字符串。
fn is_resource(resource: &Map<String, Value>) -> bool {
    resource.get("uri").is_some_and(Value::is_string)
        && match resource.get("name") {
            None => true,
            Some(Value::String(_)) => true,
            Some(_) => false,
        }
}

/// `isResourceTemplate`：`uriTemplate` 是字符串且 `name` 缺省或为字符串。
fn is_resource_template(template: &Map<String, Value>) -> bool {
    template.get("uriTemplate").is_some_and(Value::is_string)
        && match template.get("name") {
            None => true,
            Some(Value::String(_)) => true,
            Some(_) => false,
        }
}

impl McpClient {
    /// `ping(options?)`。
    ///
    /// 与 TS 一样，请求在**调用时**就发出（`async ping()` 的函数体在第一个 `await` 之前同步
    /// 运行），因此返回的 future 即使立刻被 drop，请求也已经计入 pending。
    pub fn ping(
        &self,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<(), McpTransportError>> + Send + use<> {
        let started = self.start_request("ping", None, options, false);
        async move {
            match started {
                Ok(receiver) => await_pending(receiver).await.map(|_| ()),
                Err(error) => Err(error),
            }
        }
    }

    /// `listTools(options?)`：跟随 `nextCursor` 取完全部分页。
    ///
    /// 元素先按 `isTool`（`name` 字符串 + `inputSchema` 对象）校验，再转成 [`Tool`]。页数
    /// 上限 [`MAX_LIST_PAGES`]；同一 cursor 第二次出现会报
    /// `MCP tools/list returned duplicate cursor: <cursor>`，超过上限报
    /// `MCP tools/list exceeded 1000 pages`。
    pub fn list_tools(
        &self,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<Vec<Tool>, McpTransportError>> + Send + use<> {
        let first = self.start_list_page("tools/list", "tools", is_tool, None, options);
        let client = self.clone();
        let options = options.clone();
        async move {
            let items =
                drive_list_all(&client, "tools/list", "tools", is_tool, &options, first).await?;
            Ok(items.iter().map(to_tool).collect())
        }
    }

    /// `listResources(options?)`：全部资源，`name` 缺失时回退为 `uri`。
    ///
    /// 分页与校验规则同 [`McpClient::list_tools`]（元素按 `isResource`：`uri` 字符串，
    /// `name` 缺省或字符串）。返回类型化 [`Resource`]，服务端的未知键进 `extra`；键序偏差见
    /// 模块文档。
    pub fn list_resources(
        &self,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<Vec<Resource>, McpTransportError>> + Send + use<> {
        let first = self.start_list_page("resources/list", "resources", is_resource, None, options);
        let client = self.clone();
        let options = options.clone();
        async move {
            let items = drive_list_all(
                &client,
                "resources/list",
                "resources",
                is_resource,
                &options,
                first,
            )
            .await?;
            Ok(items.iter().map(to_resource).collect())
        }
    }

    /// 单页资源（从 `cursor` 开始）。
    ///
    /// 只发一次 `resources/list`，不跟随 `nextCursor`；`next_cursor` 原样返回（`null` 与空串
    /// 归一为 `None`），由调用方决定是否继续翻页。顶层的 `_meta` 不会保留：结果结构体的
    /// `meta`/`extra` 固定为空（与列表聚合路径的行为一致）。
    pub fn list_resources_page(
        &self,
        cursor: Option<&str>,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<ListResourcesResult, McpTransportError>> + Send + use<> {
        let first =
            self.start_list_page("resources/list", "resources", is_resource, cursor, options);
        async move {
            let page = drive_list_page("resources/list", "resources", is_resource, first).await?;
            Ok(ListResourcesResult {
                resources: page.items.iter().map(to_resource).collect(),
                next_cursor: page.next_cursor,
                meta: None,
                extra: Map::new(),
            })
        }
    }

    /// `listResourceTemplates(options?)`：全部模板。
    ///
    /// 分页与校验规则同 [`McpClient::list_tools`]（元素按 `isResourceTemplate`：
    /// `uriTemplate` 字符串，`name` 缺省或字符串）。返回类型化 [`ResourceTemplate`]，未知键
    /// 进 `extra`。
    pub fn list_resource_templates(
        &self,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<Vec<ResourceTemplate>, McpTransportError>> + Send + use<> {
        let first = self.start_list_page(
            "resources/templates/list",
            "resourceTemplates",
            is_resource_template,
            None,
            options,
        );
        let client = self.clone();
        let options = options.clone();
        async move {
            let items = drive_list_all(
                &client,
                "resources/templates/list",
                "resourceTemplates",
                is_resource_template,
                &options,
                first,
            )
            .await?;
            Ok(items.iter().map(to_resource_template).collect())
        }
    }

    /// 单页模板（从 `cursor` 开始）。
    ///
    /// 只发一次 `resources/templates/list`；`next_cursor` 归一规则与
    /// [`McpClient::list_resources_page`] 相同，顶层 `_meta` 同样不保留。
    pub fn list_resource_templates_page(
        &self,
        cursor: Option<&str>,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<ListResourceTemplatesResult, McpTransportError>> + Send + use<>
    {
        let first = self.start_list_page(
            "resources/templates/list",
            "resourceTemplates",
            is_resource_template,
            cursor,
            options,
        );
        async move {
            let page = drive_list_page(
                "resources/templates/list",
                "resourceTemplates",
                is_resource_template,
                first,
            )
            .await?;
            Ok(ListResourceTemplatesResult {
                resource_templates: page.items.iter().map(to_resource_template).collect(),
                next_cursor: page.next_cursor,
                meta: None,
                extra: Map::new(),
            })
        }
    }

    /// `listPrompts(options?)`：跟随 `nextCursor` 取完全部分页。
    ///
    /// 元素按 `is_prompt`（`name` 字符串）校验；分页上限与重复 cursor 规则同
    /// [`McpClient::list_tools`]。
    pub fn list_prompts(
        &self,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<Vec<Prompt>, McpTransportError>> + Send + use<> {
        let first = self.start_list_page("prompts/list", "prompts", is_prompt, None, options);
        let client = self.clone();
        let options = options.clone();
        async move {
            let items = drive_list_all(
                &client,
                "prompts/list",
                "prompts",
                is_prompt,
                &options,
                first,
            )
            .await?;
            Ok(items.iter().map(to_prompt).collect())
        }
    }

    /// 单页 prompt（从 `cursor` 开始）。只发一次 `prompts/list`。
    pub fn list_prompts_page(
        &self,
        cursor: Option<&str>,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<ListPromptsResult, McpTransportError>> + Send + use<> {
        let first = self.start_list_page("prompts/list", "prompts", is_prompt, cursor, options);
        async move {
            let page = drive_list_page("prompts/list", "prompts", is_prompt, first).await?;
            Ok(ListPromptsResult {
                prompts: page.items.iter().map(to_prompt).collect(),
                next_cursor: page.next_cursor,
                meta: None,
                extra: Map::new(),
            })
        }
    }

    /// `getPrompt(name, args?, options?)`。
    ///
    /// `params` 是 `{name, arguments?}`（与 `tools/call` 同形，`args: None` 时省略键）。
    /// 结果必须是对象、`messages` 是数组，每条消息是对象、`role` 为 `user`/`assistant`
    /// 且含 `content`；否则返回 `Invalid MCP prompts/get result` 或
    /// `Invalid message in MCP prompts/get result`（`McpError`，code `-32600`）。
    pub fn get_prompt(
        &self,
        name: &str,
        args: Option<Map<String, Value>>,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<GetPromptResult, McpTransportError>> + Send + use<> {
        let mut params = Map::new();
        params.insert("name".to_owned(), Value::String(name.to_owned()));
        if let Some(args) = args {
            params.insert("arguments".to_owned(), Value::Object(args));
        }
        let started =
            self.start_request("prompts/get", Some(Value::Object(params)), options, false);
        async move {
            let value = match started {
                Ok(receiver) => await_pending(receiver).await?,
                Err(error) => return Err(error),
            };
            validate_get_prompt_result(&value)
        }
    }

    /// `readResource(uri, options?)`。
    ///
    /// `params` 只有 `uri`。结果经校验：`contents` 必须是数组，每项是对象且 `uri` 为字符串、
    /// `text` 或 `blob` 至少一个是字符串；否则返回 `Invalid MCP resources/read result` 或
    /// `Invalid contents in MCP resources/read result`（`McpError`，code `-32600`）。
    pub fn read_resource(
        &self,
        uri: &str,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<ReadResourceResult, McpTransportError>> + Send + use<> {
        let mut params = Map::new();
        params.insert("uri".to_owned(), Value::String(uri.to_owned()));
        let started = self.start_request(
            "resources/read",
            Some(Value::Object(params)),
            options,
            false,
        );
        async move {
            let value = match started {
                Ok(receiver) => await_pending(receiver).await?,
                Err(error) => return Err(error),
            };
            validate_read_resource_result(&value)
        }
    }

    /// `callTool(name, args?, options?)`。
    ///
    /// `params` 是 `{name, arguments?}`：`args: None` 时省略 `arguments` 键（TS 的
    /// `callTool(name, undefined)`）；显式 `null` 参数无法表达（见模块文档）。
    /// `content` 缺省时结果补 `[]`；显式 `content: null` 视为非法
    /// （`Invalid MCP tools/call result`）。
    pub fn call_tool(
        &self,
        name: &str,
        args: Option<Map<String, Value>>,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<CallToolResult, McpTransportError>> + Send + use<> {
        let mut params = Map::new();
        params.insert("name".to_owned(), Value::String(name.to_owned()));
        if let Some(args) = args {
            params.insert("arguments".to_owned(), Value::Object(args));
        }
        let started = self.start_request("tools/call", Some(Value::Object(params)), options, false);
        async move {
            let value = match started {
                Ok(receiver) => await_pending(receiver).await?,
                Err(error) => return Err(error),
            };
            validate_call_tool_result(&value)
        }
    }

    /// `listPage(...)` 的第一页：请求在**调用时**发出（见 [`McpClient::start_request`]）。
    ///
    /// 只构造 `params.cursor`（`cursor: None` 时省略整个 `params`）。`key`/`is_item` 在这个
    /// 函数里不参与逻辑（`let _ = (key, is_item)`），元素校验发生在 `drive_list_page` 中。
    fn start_list_page(
        &self,
        method: &str,
        key: &str,
        is_item: ItemValidator,
        cursor: Option<&str>,
        options: &McpRequestOptions,
    ) -> StartedPage {
        let params = cursor.map(|cursor| {
            let mut params = Map::new();
            params.insert("cursor".to_owned(), Value::String(cursor.to_owned()));
            Value::Object(params)
        });
        let _ = (key, is_item);
        StartedPage {
            request: self.start_request(method, params, options, false),
        }
    }
}
