//! 扩展只能写回它在 `tool_call` 中实际改动的参数。

use kiana_agent_core::types::ToolArguments;
use kiana_ext_api::events::{ToolCallEvent, ToolCallEventResult};
use kiana_extensions::runner::{DispatchError, ExtensionRunner};
use serde_json::{Map, Value};

pub(super) async fn dispatch(
    runner: &ExtensionRunner,
    event: &mut ToolCallEvent,
    args: &ToolArguments,
) -> Result<Option<ToolCallEventResult>, DispatchError> {
    // 比较同一种类型化视图。可选字段的 null 可能在序列化时省略，
    // JS 数字也可能改变表示方式，两者都不意味着扩展修改了原参数。
    let before = input(event)?;
    let result = runner.emit_tool_call(event).await?;
    let after = input(event)?;
    write_changes(args, &before, after);
    Ok(result)
}

fn input(event: &ToolCallEvent) -> Result<Map<String, Value>, DispatchError> {
    match serde_json::to_value(event)?["input"].take() {
        Value::Object(object) => Ok(object),
        _ => Err(DispatchError::InvalidResult(
            "tool_call input must be an object".to_owned(),
        )),
    }
}

fn write_changes(args: &ToolArguments, before: &Map<String, Value>, after: Map<String, Value>) {
    args.update(|current| {
        let Some(current) = current.as_object_mut() else {
            return;
        };
        current.retain(|key, _| !before.contains_key(key) || after.contains_key(key));
        for (key, value) in after {
            if !before
                .get(&key)
                .is_some_and(|old| kiana_json::deep_equal(old, &value))
            {
                current.insert(key, value);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn applies_only_changes_visible_to_the_extension() {
        let args = ToolArguments::new(json!({
            "timeout": null, "command": "pwd", "workdir": "sub",
            "future": 9_007_199_254_740_993_u64, "background": true
        }));
        let before = json!({
            "command": "pwd", "workdir": "sub", "future": 9_007_199_254_740_993_u64, "background": true
        });
        let after = json!({
            "command": "pwd -P", "future": 9_007_199_254_740_992_u64, "background": true, "added": null
        });
        write_changes(
            &args,
            before.as_object().unwrap(),
            after.as_object().unwrap().clone(),
        );
        let expected = json!({
            "timeout": null, "command": "pwd -P",
            "future": 9_007_199_254_740_993_u64, "background": true, "added": null
        });
        assert_eq!(args.get(), expected);
        assert_eq!(
            kiana_json::stringify(&args.get()),
            kiana_json::stringify(&expected)
        );
    }
}
