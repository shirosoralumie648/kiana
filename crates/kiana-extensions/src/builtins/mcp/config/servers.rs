//! Server edits share one lock and one atomic read-modify-write.
use super::*;
/// 往 `mcp.json` 添加一个服务器（文件缺失时创建）。同名的已有条目会被替换；返回是否替换了条目。
/// TS: `config.ts#addMcpServerConfig`。
///
/// # 错误
///
/// 文件解析、形状、加锁或原子写入错误都返回 [`McpConfigError`]。
///
/// # 注意
///
/// `name` 按 JS 普通对象语义查找：命中 `Object.prototype` 的继承属性（如 `constructor`）
/// 也算“已替换”。`__proto__` 例外——赋值不产生自有键，条目不会写进文件，但返回值仍是
/// `true`（`tests/mcp_config.rs` 锁定）。
pub fn add_mcp_server_config(
    path: &Path,
    name: &str,
    config: &McpServerConfig,
) -> Result<bool, McpConfigError> {
    let value =
        serde_json::to_value(config).map_err(|error| McpConfigError::new(format!("{error}")))?;
    let mut replaced = false;
    edit_mcp_servers(path, None, true, |servers| {
        // `target = servers ?? {}`；`target[name] !== undefined` 也看 Object.prototype。
        // 文件没有 `mcpServers` 时 `target` 是一个新的 `{}`，继承属性依然存在。
        let own = servers.as_ref().is_some_and(|map| map.contains_key(name));
        let empty = Map::new();
        let target_lookup = js_property(Some(servers.as_ref().unwrap_or(&empty)), name);
        replaced = !matches!(target_lookup, JsProperty::Missing);
        let target = servers.get_or_insert_with(Map::new);
        // 没有自有 `__proto__` 时，`target["__proto__"] = config` 走继承的 setter：改的是原型，
        // 条目不会写进文件（TS 里它就此丢失）。
        if !(name == "__proto__" && !own) {
            target.insert(name.to_string(), value);
        }
        Ok(true)
    })?;
    Ok(replaced)
}

/// The interactive panel never replaces a concurrently added server.
pub(in crate::builtins::mcp) fn insert_server(
    path: &Path,
    name: &str,
    config: &McpServerConfig,
) -> Result<(), McpConfigError> {
    let value = serde_json::to_value(config).map_err(|e| McpConfigError::new(e.to_string()))?;
    edit_mcp_servers(path, None, true, |servers| {
        let map = servers.get_or_insert_with(Map::new);
        if !matches!(js_property(Some(map), name), JsProperty::Missing)
            || name == "__proto__"
            || map.keys().any(|key| {
                kiana_core::mcp_servers::mcp_namespace(key)
                    == kiana_core::mcp_servers::mcp_namespace(name)
            })
        {
            return Err(McpConfigError::new("服务器名称已存在或不可用。"));
        }
        map.insert(name.into(), value);
        Ok(true)
    })?;
    Ok(())
}

/// 从 `mcp.json` 删除一个服务器。文件不存在或未定义它时返回 `false`（不创建/不改文件）。
/// TS: `config.ts#removeMcpServerConfig`。
///
/// 名字命中 `Object.prototype` 的继承属性（如 `toString`）时按 TS 语义返回 `true` 并重写
/// 文件；实际删除是空操作，因此条目集合不变（若原文件已是本模块的规范排版，字节也不变；
/// `tests/mcp_config.rs` 锁定该场景）。
pub fn remove_mcp_server_config(path: &Path, name: &str) -> Result<bool, McpConfigError> {
    let mut removed = false;
    edit_mcp_servers(path, None, false, |servers| {
        match js_property(servers.as_ref(), name) {
            JsProperty::Missing => Ok(false),
            // `delete servers[name]` 对继承属性是空操作，但 TS 仍报告删除成功并重写文件。
            JsProperty::Inherited => {
                removed = true;
                Ok(true)
            }
            JsProperty::Own => {
                servers
                    .as_mut()
                    .expect("an own property implies a servers object")
                    .shift_remove(name);
                removed = true;
                Ok(true)
            }
        }
    })?;
    Ok(removed)
}
