//! 将配置文件中的输入限制、推理等级映射和提示缓存选项转换为内部字段。

use super::{
    JsonPromptCache, JsonSamplingParamsByThinkingLevel, JsonThinkingLevelMap, ModelInputLimits,
    Value, input_limits_from_value,
};
use serde::Deserialize;

/// `inputLimits` 的 serde 适配：字段出现就返回 `Some`（内部各字段再各自宽松处理）。
///
/// 在 `load` 的路径上 schema 已保证取值为对象，因此实际不会走「非对象 → 默认值」分支；
/// 保留该分支是为了让反序列化本身不产生额外错误（与 TS 的「schema 是唯一门槛」一致）。
pub(super) fn deserialize_input_limits<'de, D>(
    deserializer: D,
) -> Result<Option<ModelInputLimits>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(Some(input_limits_from_value(&value)))
}

/// `thinkingLevelMap` 的 serde 适配：只保留 `string` 与 `null` 值，非对象 → `None`。
///
/// 未知键（非七个 level 的键）不会被这里过滤，它们在 schema 里不受约束、也不会被 composer
/// 读取；真正的丢弃发生在 `to_thinking_level_map`。
pub(super) fn deserialize_thinking_level_map<'de, D>(
    deserializer: D,
) -> Result<Option<JsonThinkingLevelMap>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let mut map = JsonThinkingLevelMap::new();
    for (key, value) in object {
        match value {
            Value::String(text) => {
                map.insert(key.clone(), Some(text.clone()));
            }
            Value::Null => {
                map.insert(key.clone(), None);
            }
            _ => {}
        }
    }
    Ok(Some(map))
}

/// `promptCache` 的 serde 适配：只保留数字值，非对象 → `None`。
///
/// 未知键保留在 map 中（schema 不约束），composer 转换时丢弃；值不是数字的条目在这里
/// 直接消失，与 TS「未知键从不读取」的行为一致。
pub(super) fn deserialize_prompt_cache<'de, D>(
    deserializer: D,
) -> Result<Option<JsonPromptCache>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let mut map = JsonPromptCache::new();
    for (key, value) in object {
        if let Some(number) = value.as_f64() {
            map.insert(key.clone(), number);
        }
    }
    Ok(Some(map))
}

/// `samplingParamsByThinkingLevel` 的 serde 适配：值不是对象的条目丢弃，非对象 → `None`。
///
/// 外层键不做枚举校验（schema 也没有把七个 level 设为 required），未知 level 会保留到
/// composer 的 `to_sampling_params_by_thinking_level` 再丢弃。
pub(super) fn deserialize_sampling_params_by_thinking_level<'de, D>(
    deserializer: D,
) -> Result<Option<JsonSamplingParamsByThinkingLevel>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let mut map = JsonSamplingParamsByThinkingLevel::new();
    for (key, value) in object {
        if let Some(params) = value.as_object() {
            map.insert(
                key.clone(),
                params
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect(),
            );
        }
    }
    Ok(Some(map))
}
