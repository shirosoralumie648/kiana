//! 已求值键、索引和诊断的遍历上下文。

use std::collections::HashSet;

use super::{MAX_ERRORS, ValidationError};

/// `CheckContext` 的一个栈帧：已求值的键/索引（`unevaluated*` 用）。
#[derive(Debug, Default, Clone)]
struct ContextFrame {
    keys: HashSet<String>,
    indices: HashSet<usize>,
}

/// `ErrorContext`/`CheckContext` 的合并体：错误列表 + 已求值的键/索引栈。
///
/// TypeBox 的 `Push`/`Pop` 会压入/弹出新的键集合（嵌套 schema 校验的属性键不能泄漏到外层
/// 对象的 `unevaluated*` 集合）；`Merge` 只合并其他上下文**栈顶**的集合。`errors` 跨帧共享。
#[derive(Debug, Clone)]
pub(super) struct Context {
    pub(super) errors: Vec<ValidationError>,
    frames: Vec<ContextFrame>,
}

impl Context {
    pub(super) fn new() -> Self {
        Context {
            errors: Vec::new(),
            frames: vec![ContextFrame::default()],
        }
    }

    pub(super) fn at_capacity(&self) -> bool {
        self.errors.len() >= MAX_ERRORS
    }

    pub(super) fn add_error(&mut self, error: ValidationError) -> bool {
        // 返回 `false` 是为了对齐 TypeBox `context.AddError(...)` 的调用写法，所有调用点都只
        // 依赖副作用。容量满后静默丢弃，保证列表与 TS 的前 `MAX_ERRORS` 条一致。
        if !self.at_capacity() {
            self.errors.push(error);
        }
        false
    }

    /// `CheckContext.Push`。
    fn push(&mut self) -> bool {
        self.frames.push(ContextFrame::default());
        true
    }

    /// `CheckContext.Pop`。
    fn pop(&mut self) -> bool {
        self.frames.pop();
        true
    }

    fn top(&self) -> &ContextFrame {
        self.frames.last().expect("context always has a frame")
    }

    fn top_mut(&mut self) -> &mut ContextFrame {
        self.frames.last_mut().expect("context always has a frame")
    }

    pub(super) fn keys(&self) -> &HashSet<String> {
        &self.top().keys
    }

    pub(super) fn indices(&self) -> &HashSet<usize> {
        &self.top().indices
    }

    pub(super) fn add_key(&mut self, key: &str) -> bool {
        self.top_mut().keys.insert(key.to_string());
        true
    }

    pub(super) fn add_index(&mut self, index: usize) -> bool {
        self.top_mut().indices.insert(index);
        true
    }

    /// `CheckContext.Merge(results)`：只合并每个上下文栈顶的键/索引。
    pub(super) fn merge(&mut self, other: &Context) -> bool {
        let keys = other.keys().clone();
        let indices = other.indices().clone();
        let top = self.top_mut();
        top.keys.extend(keys);
        top.indices.extend(indices);
        true
    }
}

/// `CheckSchemaPushStack` / `ErrorSchemaPushStack`：`(context.Push() && check(...)) && context.Pop()`。
///
/// 注意与 TypeBox 一致的短路语义：子 schema 校验失败时 **不会** `Pop`，失败分支的帧会留在栈上，
/// 后续 `add_key`/`add_index` 写入该帧，`unevaluated*` 读到的是这个帧（TypeBox 的实测行为，
/// 例如先通过后失败的 `properties` 列表会把先前求值的键一并列为未求值）。
pub(super) fn push_checked(
    context: &mut Context,
    check: impl FnOnce(&mut Context) -> bool,
) -> bool {
    context.push();
    let result = check(context);
    if result {
        context.pop();
    }
    result
}
