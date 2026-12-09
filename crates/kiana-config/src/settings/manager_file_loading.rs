//! Settings file parsing, migration on load, and write formatting.

use std::io::Read;
use std::path::Path;

use indexmap::IndexMap;
use kiana_core::text::strip_bom;
use serde_json::Value;

use super::manager_layers::StorageLayerLoad;
use super::manager_state::ScopeSnapshot;
use super::migrations::{migrate_settings, migrate_settings_for_load, migrate_shell};
use super::versioning::{ensure_supported_version, settings_version};
use super::{
    CURRENT_SETTINGS_VERSION, SettingsScope, SettingsStorage, SettingsStorageError,
    SettingsValueError, VersioningError, migrate_to_current, storage,
};

pub(super) fn read_settings_file_bytes(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let Some(mut file) = storage::open_settings_file(path)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

pub(super) fn stringify_settings_for_write(
    value: Value,
    version: u64,
    current: Option<&str>,
) -> String {
    let version_was_first = current.is_some_and(|text| {
        strip_bom(text)
            .trim_start()
            .strip_prefix('{')
            .is_some_and(|body| body.trim_start().starts_with(r#""settingsVersion""#))
    });
    let preserve_trust = has_hook_trust_values(&value);
    let mut text = if version == CURRENT_SETTINGS_VERSION && !version_was_first {
        kiana_json::stringify_pretty(&value, 2)
    } else {
        stringify_settings_with_version_first(value)
    };
    if preserve_trust && let Some(current) = current {
        preserve_hook_trust_values(current, &mut text);
    }
    text
}

const HOOK_TRUST_KEYS: [&str; 2] = ["hookTrust", "hookTrustV2"];

pub(super) fn has_hook_trust_values(value: &Value) -> bool {
    HOOK_TRUST_KEYS.iter().any(|key| value.get(key).is_some())
}

pub(super) fn preserve_hook_trust_values(current: &str, written: &mut String) {
    use serde_json::value::RawValue;

    let current = current.strip_prefix('\u{feff}').unwrap_or(current);
    // 只用借用的原始值定位字节。新内容仍由 kiana_json 序列化。
    let (Ok(before), Ok(after)) = (
        serde_json::from_str::<IndexMap<String, &RawValue>>(current),
        serde_json::from_str::<IndexMap<String, &RawValue>>(written),
    ) else {
        return;
    };
    let mut replacements = Vec::new();
    for key in HOOK_TRUST_KEYS {
        if let (Some(old), Some(new)) = (before.get(key), after.get(key)) {
            let (old, new) = (old.get(), new.get());
            if old != new
                && let (Ok(old_value), Ok(new_value)) =
                    (kiana_json::parse(old), kiana_json::parse(new))
                && old_value == new_value
            {
                let start = new.as_ptr() as usize - written.as_ptr() as usize;
                replacements.push((start..start + new.len(), old));
            }
        }
    }
    replacements.sort_unstable_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, original) in replacements {
        written.replace_range(range, original);
    }
}

pub(super) fn stringify_settings_with_version_first(mut value: Value) -> String {
    // JSON 序列化会把整数键提前，因此将首位版本字段单独序列化。
    value
        .as_object_mut()
        .expect("settings write requires an object")
        .shift_remove("settingsVersion");
    let body = kiana_json::stringify_pretty(&value, 2);
    let mut text = kiana_json::stringify_pretty(
        &serde_json::json!({ "settingsVersion": CURRENT_SETTINGS_VERSION }),
        2,
    );
    if body != "{}" {
        text.truncate(text.len() - "\n}".len());
        text.push(',');
        text.push_str(&body[1..]);
    }
    text
}

pub(super) fn observed_settings_bytes<'a>(
    current: &'a str,
    path: Option<&Path>,
) -> Result<std::borrow::Cow<'a, [u8]>, SettingsStorageError> {
    // 存储回调提供 UTF-8 文本。可能发生有损解码时，持锁取回已知路径的源字节。
    match path {
        Some(path) if current.contains('\u{fffd}') => {
            storage::read_settings_bytes(path).map(std::borrow::Cow::Owned)
        }
        _ => Ok(std::borrow::Cow::Borrowed(current.as_bytes())),
    }
}

pub(super) fn prepare_settings_for_write(
    content: &str,
) -> Result<(Value, bool), SettingsStorageError> {
    let mut value = kiana_json::js_parse::parse(&strip_bom(content))?;
    let version = settings_version(&value)?;
    ensure_supported_version(version)?;
    let backup = has_shell_aliases(&value);
    if version == 0 {
        migrate_settings(&mut value)?;
    } else if let Some(object) = value.as_object_mut() {
        migrate_shell(object);
    }
    Ok((value, backup))
}

/// `loadFromStorage` / `tryLoadFromStorage`：读取并迁移一个作用域。
///
/// 阶段：
/// 1. 借 `storage.with_lock` 以只读方式取当前内容（回调返回 `Ok(None)`，不会写回）；
///    文件不存在 → `Ok(None)`；文件内容为空串 → 空设置；加锁或读文件失败 → `Err`；
/// 2. 去 BOM、解析 JSON、在内存迁移到当前版本；任一步失败 → `Err`，错误处理（记录还是
///    保留旧值）由调用方决定；
/// 3. 顶层是 JSON 数组时先展开成下标键对象，再宽松反序列化成 [`super::Settings`]：TS 的
///    `deepMergeSettings` 对顶层值做 `{...base}`，数组会变成 `{"0":…}` 这样的对象。
///
/// 本函数**不**记录错误，也不修改 manager 状态。
pub(super) fn try_load_from_storage(
    storage: &dyn SettingsStorage,
    scope: SettingsScope,
    path: Option<&Path>,
) -> StorageLayerLoad {
    let mut original_bytes = None;
    storage
        .with_lock(scope, &mut |current| {
            if let Some(current) = current {
                original_bytes = Some(observed_settings_bytes(current, path)?.into_owned());
            }
            Ok(None)
        })
        .map_err(|error| SettingsValueError::new(error.to_string()))?;

    let Some(original_bytes) = original_bytes else {
        return Ok(None);
    };
    if original_bytes.is_empty() {
        return Ok(Some(ScopeSnapshot {
            original_bytes: Some(original_bytes.into()),
            ..ScopeSnapshot::default()
        }));
    }

    let content = String::from_utf8_lossy(&original_bytes);
    let text = strip_bom(&content);
    let value = kiana_json::parse(&text).map_err(|error| {
        if path.is_some()
            && error.position.is_none()
            && error.message == "Unexpected end of JSON input"
        {
            let line = text.split(['\r', '\n']).count() - text.matches("\r\n").count();
            let last_line = text.rsplit(['\r', '\n']).next().unwrap_or_default();
            let column = last_line.encode_utf16().count() + 1;
            return SettingsValueError::new(format!(
                "{} (line {line} column {column})",
                error.message
            ));
        }
        SettingsValueError::new(error.message)
    })?;
    ScopeSnapshot::from_raw(migrate_scope_value(value)?, original_bytes).map(Some)
}

pub(super) fn migrate_scope_value(mut value: Value) -> Result<Value, SettingsValueError> {
    if !value.is_object() {
        // 标量沿用原有错误文案，数组沿用旧作用域合并的下标展开规则。
        migrate_settings_for_load(&mut value)
            .map_err(|error| SettingsValueError::new(error.message))?;
        return Ok(Value::Object(spread_object(value)));
    }
    // 保留显式 null，供配置层区分非法信任值和缺失键。
    let has_null_hook_trust = value.get("hookTrust").is_some_and(Value::is_null);
    match migrate_to_current(&mut value) {
        Ok(_) | Err(VersioningError::TooNew { .. }) => {
            if has_null_hook_trust {
                value["hookTrust"] = Value::Null;
            }
            Ok(value)
        }
        Err(error) => Err(SettingsValueError::new(error.to_string())),
    }
}

fn has_shell_aliases(value: &Value) -> bool {
    value.get("shellPath").is_some() || value.get("shellCommandPrefix").is_some()
}

/// `{...value}`（JS 对象展开）：对象原样；数组展开成下标键；字符串按索引展开成字符
/// （JS 的 String 对象每个 UTF-16 code unit 是一个索引属性；这里按 Unicode 码点近似，
/// 非 BMP 字符在 JS 里是两个代理半区，无法用 UTF-8 字符串表示）；其它类型得到空对象。
///
/// 两个调用点都依赖这一语义：`persist_scoped_settings` 用它合并嵌套字段
/// （TS `{...currentFileSettings[field]}`），`try_load_from_storage` 用它把顶层数组变成
/// 下标键对象。
pub(super) fn spread_object(value: Value) -> serde_json::Map<String, Value> {
    match value {
        Value::Object(object) => object,
        Value::Array(items) => items
            .into_iter()
            .enumerate()
            .map(|(index, item)| (index.to_string(), item))
            .collect(),
        Value::String(text) => text
            .chars()
            .enumerate()
            .map(|(index, character)| (index.to_string(), Value::String(character.to_string())))
            .collect(),
        _ => serde_json::Map::new(),
    }
}
