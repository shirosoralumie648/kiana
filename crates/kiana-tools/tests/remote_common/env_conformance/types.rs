use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use kiana_tools::remote::env::ExecutionEnv;
use serde_json::Value as JsonValue;

/// 用例返回的 future（TS 的 `run(): Promise<void>`）。
///
/// 输出类型是 `()`：用例没有错误通道，失败必须通过 panic（断言或 `unwrap` 辅助函数）
/// 表现出来；`'static` 允许 runner 先保存再执行。
pub type CaseFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// 一个用例的执行函数；可重复调用。
///
/// 一致性套件构造的 `CaseRun` 每次调用都会重新向 provider 申请实例并创建新的 future，因此
/// 同一用例的多次执行互不共享实例状态；调用方决定执行一次还是多次。
pub type CaseRun = Arc<dyn Fn() -> CaseFuture + Send + Sync>;

/// 测试代码可注入的断言集合（TS: `EnvConformanceAssertions`）。
///
/// 实现通过 `Arc` 与所有用例共享，因此要求 `Send + Sync`；断言失败如何表示由实现决定
/// （仓库测试用的 `PanicAssertions` 直接 panic，记录型实现可以只记录并在事后汇总）。
pub trait EnvConformanceAssertions: Send + Sync {
    /// `expect(value).toBeTruthy()`。
    fn ok(&self, value: bool, message: Option<&str>);
    /// `expect(actual).toBe(expected)`。
    fn strict_equal(&self, actual: &JsonValue, expected: &JsonValue);
    /// `expect(actual).toEqual(expected)`。
    fn deep_equal(&self, actual: &JsonValue, expected: &JsonValue);
    /// `expect(actual).toMatchObject(expected)`。
    fn partial_deep_equal(&self, actual: &JsonValue, expected: &JsonValue);
}

/// 一个把 environment 交给测试体的回调（TS 的 `use: (env: ExecutionEnv) => Promise<void>`）。
///
/// 由 provider 调用；套件只在回调存续期间使用这个 environment。
pub type EnvUse = Arc<dyn Fn(Arc<dyn ExecutionEnv>) -> CaseFuture + Send + Sync>;

pub type EnvConformanceProvider = Arc<dyn Fn(EnvUse) -> CaseFuture + Send + Sync>;

/// 要覆盖默认值（例如在不能创建符号链接的环境里关闭 symlink 用例）必须显式传 `Some(false)`，
/// 传 `None` 不会关闭。
#[derive(Clone)]
pub struct EnvConformanceOptions {
    /// 断言集合。
    pub assertions: Arc<dyn EnvConformanceAssertions>,
    /// 每个用例拿到的环境；`cwd` 必须是全新的空可写目录。
    pub with_env: EnvConformanceProvider,
    /// 运行 POSIX shell 脚本的程序与标志；默认 `["sh", "-c"]`。
    pub shell: Option<Vec<String>>,
    /// shell 的 `ln -s` 是否创建符号链接；默认 true。
    pub symlinks: Option<bool>,
    /// 环境是否实现了可选的 `listFiles`；默认 false。
    pub list_files: Option<bool>,
}

impl std::fmt::Debug for EnvConformanceOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EnvConformanceOptions")
            .field("shell", &self.shell)
            .field("symlinks", &self.symlinks)
            .field("list_files", &self.list_files)
            .finish_non_exhaustive()
    }
}

/// 一个与测试 runner 无关的 `ExecutionEnv` 一致性用例。
#[derive(Clone)]
pub struct EnvConformanceCase {
    /// 用例名（逐字来自 TS 的 `it` 标题）。
    pub name: String,
    /// 等待环境 watch 延迟的用例需要比 runner 默认更长的超时；单位毫秒，`None` 表示不指定。
    ///
    /// 这只是元数据：套件本身不计时，是否应用、如何应用由 runner 或直接执行用例的调用方决定。
    pub timeout_ms: Option<u64>,
    /// 执行体。
    pub run: CaseRun,
}

impl std::fmt::Debug for EnvConformanceCase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EnvConformanceCase")
            .field("name", &self.name)
            .field("timeout_ms", &self.timeout_ms)
            .finish_non_exhaustive()
    }
}
