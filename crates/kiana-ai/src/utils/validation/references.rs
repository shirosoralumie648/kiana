//! JSON Schema `$ref` 解析及循环引用跟踪。

use serde_json::Value;

/// `$ref` 解析用的栈帧：当前文档根 + 已展开的引用。
///
/// `refs` 记录 `(引用, 被校验值的地址)`：同一引用作用在**同一个值**上才是真环（typebox 会
/// `RangeError: Maximum call stack size exceeded`）；作用在更深的子值上则是正常的递归 schema。
#[derive(Debug, Clone, Copy)]
pub(super) struct RefFrame<'a> {
    pub(super) root: &'a Value,
    pub(super) refs: &'a [(String, usize)],
}

pub(super) fn value_address(value: &Value) -> usize {
    std::ptr::from_ref(value).addr()
}

/// 解析 `$ref`：与 TypeBox 的 `Resolve.Ref`/`FromValue` 一致。
///
/// 对 `#...` 引用，typebox 以**词法根**（没有 `$id` 时就是根 schema）为起点做深度优先遍历：
/// 每访问一个 schema 对象，先按 `$anchor`/`$dynamicAnchor`/JSON Pointer 尝试匹配，再按
/// `Object.getOwnPropertyNames` 的顺序递归其属性值（跳过 `const`/`enum` 的值），数组逐项递归。
/// 因此引用可以命中**任意嵌套子 schema** 里的 `$defs`（例如属性 schema 自己声明的 `$defs`），
/// 而不只是根文档。
pub(super) fn resolve_ref(root: &Value, reference: &str) -> Option<Value> {
    let rest = reference.strip_prefix('#')?;
    if rest.is_empty() {
        return Some(root.clone());
    }
    resolve_fragment(root, rest)
}

/// `FromValue`/`Match` 的等价实现（见 [`resolve_ref`]）。
fn resolve_fragment(node: &Value, fragment: &str) -> Option<Value> {
    match node {
        Value::Object(map) => {
            if map.get("$anchor").and_then(Value::as_str) == Some(fragment) {
                return Some(node.clone());
            }
            if map.get("$dynamicAnchor").and_then(Value::as_str) == Some(fragment) {
                return Some(node.clone());
            }
            if let Some(pointer) = fragment.strip_prefix('/')
                && let Some(found) = pointer_get(node, pointer)
            {
                return Some(found);
            }
            for (key, child) in map {
                // `SkipProperty`：`const`/`enum` 里的对象不是 schema。
                if key == "const" || key == "enum" {
                    continue;
                }
                if let Some(found) = resolve_fragment(child, fragment) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for item in items {
                if let Some(found) = resolve_fragment(item, fragment) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

/// `Pointer.Get`：`~1`/`~0` 解码，数组只接受规范数字下标，`__proto__`/`constructor`/
/// `prototype` 视为不可访问（typebox 的 `IsUnsafePropertyKey`）。
fn pointer_get(node: &Value, pointer: &str) -> Option<Value> {
    if pointer.is_empty() {
        return Some(node.clone());
    }
    let mut current = node.clone();
    for token in pointer.split('/') {
        let token = token.replace("~1", "/").replace("~0", "~");
        if matches!(token.as_str(), "__proto__" | "constructor" | "prototype") {
            return None;
        }
        current = match current {
            Value::Object(map) => map.get(&token)?.clone(),
            Value::Array(items) => {
                if !is_canonical_index(&token) {
                    return None;
                }
                items.get(token.parse::<usize>().ok()?)?.clone()
            }
            _ => return None,
        };
    }
    Some(current)
}

/// `Pointer.IsNumericIndex`：`/^(0|[1-9]\d*)$/`。
fn is_canonical_index(token: &str) -> bool {
    if token == "0" {
        return true;
    }
    let mut bytes = token.bytes();
    matches!(bytes.next(), Some(b'1'..=b'9')) && bytes.all(|byte| byte.is_ascii_digit())
}
