//! 为调度器提供整轮模式和单次调用的并发分类。
//! 显式串行优先于参数分类。缺少声明时独占执行，避免未知工具与其他调用重叠。

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
    BoxFuture, JsonValue,
};

/// 整轮或单个工具声明的调度方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolExecutionMode {
    /// 每次独占执行，直到后置钩子也已结束。
    Sequential,
    /// 允许共享调用重叠。用在工具定义上时提供静态的共享声明。
    Parallel,
}

/// 结合实参判定单次调用能否与其他调用并行。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ConcurrencySafety {
    /// 允许与其他共享调用并行。
    Shared,
    /// 等待先前调用收尾后独立执行。
    #[default]
    Exclusive,
}

/// 一轮内同时运行的共享调用数的默认上限。
pub const DEFAULT_MAX_TOOL_CONCURRENCY: usize = 8;

impl AgentTool {
    /// 给执行器附加按参数判断并发能力的分类函数，工具的参数定义保持原样。
    /// 调度器可能在准备前后分别调用它，因此分类不得产生副作用。
    pub fn with_concurrency_safety<F>(mut self, classify: F) -> Self
    where
        F: Fn(&JsonValue) -> ConcurrencySafety + Send + Sync + 'static,
    {
        self.execute = Arc::new(ClassifiedExecutor {
            execute: self.execute,
            classify,
        });
        self
    }

    /// 先检查是否强制串行，再查询执行器。只有未返回分类时才使用静态共享声明。
    pub fn concurrency_safety(&self, params: &JsonValue) -> ConcurrencySafety {
        if self.execution_mode == Some(ToolExecutionMode::Sequential) {
            return ConcurrencySafety::Exclusive;
        }
        self.execute.concurrency_safety(params).unwrap_or({
            match self.execution_mode {
                Some(ToolExecutionMode::Parallel) => ConcurrencySafety::Shared,
                _ => ConcurrencySafety::Exclusive,
            }
        })
    }
}

struct ClassifiedExecutor<F> {
    execute: Arc<dyn AgentToolExecute>,
    classify: F,
}

impl<F> AgentToolExecute for ClassifiedExecutor<F>
where
    F: Fn(&JsonValue) -> ConcurrencySafety + Send + Sync,
{
    fn concurrency_safety(&self, params: &JsonValue) -> Option<ConcurrencySafety> {
        Some((self.classify)(params))
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        self.execute
            .execute(tool_call_id, params, signal, on_update)
    }
}
