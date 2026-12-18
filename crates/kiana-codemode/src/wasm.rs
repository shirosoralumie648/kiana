//! Prepares the embedded QuickJS Wasm or a caller-supplied source file on a background thread.
//! The default and inline stack profiles use separate engines and native cache entries.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[cfg(feature = "wasm")]
pub use wasmtime_impl::CodemodeWasmModule;
#[cfg(all(feature = "wasm", target_os = "linux"))]
mod disk_cache;

/// 编译好的 QuickJS 模块（TS: `WebAssembly.Module` 的不透明句柄）。
#[cfg(feature = "wasm")]
mod wasmtime_impl;

/// feature `wasm` 关闭时的占位模块类型（不可构造，`load_quickjs_wasm` 永远失败）。
#[cfg(not(feature = "wasm"))]
#[derive(Clone)]
pub struct CodemodeWasmModule {
    _private: (),
}

#[cfg(not(feature = "wasm"))]
impl fmt::Debug for CodemodeWasmModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CodemodeWasmModule")
    }
}

#[cfg(not(feature = "wasm"))]
impl CodemodeWasmModule {
    /// 非 wasm 构建没有可用模块，也没有栈档之分：原样返回。
    ///
    /// 该类型在 feature 关闭时不可构造（`load_quickjs_wasm` 永远失败），所以这份实现只为让
    /// 无条件的 `runtime::inline` 通过编译；执行在启动 VM 之前就以 `sandbox` 错误结算。
    pub(crate) async fn with_inline_stack(&self) -> LoadResult {
        Ok(self.clone())
    }
}

/// Embedded `quickjs.wasm` from the pinned `quickjs-wasi@3.6.2` release.
#[cfg(feature = "wasm")]
pub const QUICKJS_WASM_BYTES: &[u8] = include_bytes!("../js/quickjs.wasm");

/// 嵌入的 `quickjs.wasm`（feature `wasm` 关闭时不嵌入，避免 637 KB 的死重量）。
#[cfg(not(feature = "wasm"))]
pub const QUICKJS_WASM_BYTES: &[u8] = &[];

/// 加载/编译 `quickjs.wasm` 失败。
///
/// `Display` 是去掉 `Failed to load QuickJS: ` 前缀的原因文本；调用方（launcher）加上前缀后
/// 成为 `kind: "sandbox"` 的 `message`，与 TS 的 `` `Failed to load QuickJS: ${errorMessage(error)}` ``
/// 一致（`errorMessage` 对 `Error` 取 `message`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodemodeWasmError {
    /// 原因文本（TS 的 `error.message`）。
    pub message: String,
}

impl CodemodeWasmError {
    /// 用原因文本构造。
    pub fn new(message: impl Into<String>) -> Self {
        CodemodeWasmError {
            message: message.into(),
        }
    }
}

impl fmt::Display for CodemodeWasmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CodemodeWasmError {}

type LoadResult = Result<CodemodeWasmModule, CodemodeWasmError>;
type Slot = Arc<LoadSlot>;

/// 槽位独立于等待者。取消最早的加载调用时，并发调用者仍共享已经开始的编译。
struct LoadSlot {
    started: OnceLock<()>,
    source_stamp: OnceLock<SourceStamp>,
    compiling: tokio::sync::watch::Sender<bool>,
    result: tokio::sync::watch::Sender<Option<LoadResult>>,
}

impl Default for LoadSlot {
    fn default() -> Self {
        Self {
            started: OnceLock::new(),
            source_stamp: OnceLock::new(),
            compiling: tokio::sync::watch::channel(false).0,
            result: tokio::sync::watch::channel(None).0,
        }
    }
}

/// Detect replacements and in-place edits before reusing a path's in-memory module.
#[derive(PartialEq, Eq)]
struct SourceStamp {
    modified: std::time::SystemTime,
    len: u64,
    #[cfg(unix)]
    file_id: (u64, u64, i64, i64),
}

impl SourceStamp {
    fn from_metadata(metadata: std::fs::Metadata) -> std::io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        Ok(Self {
            modified: metadata.modified()?,
            len: metadata.len(),
            #[cfg(unix)]
            file_id: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
        })
    }
}

async fn current_slot(path: Option<&Path>) -> Slot {
    let slot = slot_for(path);
    let successful = slot.result.borrow().as_ref().is_some_and(Result::is_ok);
    if let Some(path) = path.filter(|_| successful) {
        let current = if tokio::runtime::Handle::try_current().is_ok() {
            tokio::fs::metadata(path).await
        } else {
            std::fs::metadata(path)
        };
        let current = current.and_then(SourceStamp::from_metadata).ok();
        if current.is_none() || current.as_ref() != slot.source_stamp.get() {
            evict(Some(path), &slot);
            return slot_for(Some(path));
        }
    }
    slot
}

/// 进程级缓存表（对应 TS 的模块缓存 Map，见模块文档）。
///
/// `OnceLock` 保证全进程只有一份；锁只在查表/插槽的瞬间持有，文件读取与编译都在锁外进行，
/// 因此一条路径的慢编译不会阻塞另一条路径的缓存查找。锁中毒时 [`slot_for`] / [`evict`]
/// 会 panic（锁内只有 HashMap 操作，正常不会中毒）。
fn modules() -> &'static Mutex<HashMap<Option<PathBuf>, Slot>> {
    static MODULES: OnceLock<Mutex<HashMap<Option<PathBuf>, Slot>>> = OnceLock::new();
    MODULES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 取得（或创建）某路径的缓存槽位（TS: `modules.get` / `modules.set`）。
fn slot_for(key: Option<&Path>) -> Slot {
    let mut map = modules().lock().expect("wasm module cache poisoned");
    map.entry(key.map(Path::to_path_buf)).or_default().clone()
}

/// 摘掉失败的槽位，让下一次调用重试（TS: `modules.delete(resolved)`）。
///
/// 只删除**同一个**槽位：另一个调用者可能已经因为更早的失败摘过槽并建了新槽（甚至已经
/// 编译成功），不能把它的槽位删掉。
fn evict(key: Option<&Path>, slot: &Slot) {
    let mut map = modules().lock().expect("wasm module cache poisoned");
    let key = key.map(Path::to_path_buf);
    if map
        .get(&key)
        .is_some_and(|current| Arc::ptr_eq(current, slot))
    {
        map.remove(&key);
    }
}

/// `loadQuickJSWasm(path?)`：读取并编译 QuickJS 的 wasm，同一路径的未变更模块在进程内复用。
///
/// `path == None` 时用嵌入的 `js/quickjs.wasm`（TS 的默认是已安装 `quickjs-wasi` 包里的文件）；
/// `Some(path)` 时读该文件。失败的加载不缓存，下次调用重试。
///
/// Tokio 中的文件读取与编译由阻塞线程池运行。其他异步执行器使用后台线程。
///
/// # 错误
///
/// 失败都包成 [`CodemodeWasmError`]，`Display` 是完整的 Node 风格原因文本：
///
/// - 路径含 NUL：Node 的 `ERR_INVALID_ARG_VALUE` 文本，发生在建槽之前，不占缓存；
/// - 读取失败：`read_error` 生成的 `CODE: <libuv 文案>, open '<path>'`（目录是 `read`）；
/// - 编译失败：`compile_error` 压成单行的 `WebAssembly.compile` 对应文本；
/// - feature `wasm` 关闭：固定的“后端已禁用”文本，由 launcher 加上同一个前缀。
///
/// 失败不写入缓存；并发调用者共享同一次失败，失败后槽位被摘掉，下一次调用重试。
///
pub async fn load_quickjs_wasm(
    path: Option<&Path>,
) -> Result<CodemodeWasmModule, CodemodeWasmError> {
    warm_quickjs_wasm(path, None).await
}

/// Stages reported while warming the default QuickJS engine profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodemodeWasmLoadProgress {
    /// The engine is checking the memory and native disk caches.
    CheckingCache,
    /// A compatible cached module was unavailable and Cranelift is compiling.
    Compiling,
    /// The default engine can instantiate QuickJS.
    Ready,
}

/// Prepare the default QuickJS engine on a background thread and optionally report progress.
///
/// Concurrent callers share the underlying work. The callback runs in the caller's task.
pub async fn warm_quickjs_wasm(
    path: Option<&Path>,
    on_progress: Option<&(dyn Fn(CodemodeWasmLoadProgress) + Send + Sync)>,
) -> Result<CodemodeWasmModule, CodemodeWasmError> {
    // Node 的 `fs` 在读文件之前就拒绝含 NUL 的路径（`validatePath` → `ERR_INVALID_ARG_VALUE`），
    // 所以这条错误不经过缓存，也不经过 libuv 的 EINVAL 分支。
    if let Some(message) = path.and_then(nul_path_error) {
        return Err(CodemodeWasmError::new(message));
    }
    let slot = current_slot(path).await;
    let mut result = slot.result.subscribe();
    let already_ready = result.borrow().is_some();
    slot.started
        .get_or_init(|| begin_load(path.map(Path::to_path_buf), Arc::clone(&slot)));
    let wait_for_result = async {
        let outcome = result
            .wait_for(Option::is_some)
            .await
            .map_err(|error| CodemodeWasmError::new(error.to_string()))?;
        outcome.clone().expect("load result is ready")
    };
    let Some(progress) = on_progress else {
        return wait_for_result.await;
    };
    progress(CodemodeWasmLoadProgress::CheckingCache);
    let outcome = if already_ready {
        wait_for_result.await
    } else {
        wait_with_progress(wait_for_result, slot.compiling.subscribe(), progress).await
    };
    if outcome.is_ok() {
        progress(CodemodeWasmLoadProgress::Ready);
    }
    outcome
}

async fn wait_with_progress(
    wait_for_result: impl Future<Output = LoadResult>,
    mut compiling: tokio::sync::watch::Receiver<bool>,
    progress: &(dyn Fn(CodemodeWasmLoadProgress) + Send + Sync),
) -> LoadResult {
    tokio::pin!(wait_for_result);
    let completed = tokio::select! {
        () = async { let _ = compiling.wait_for(|compiling| *compiling).await; } => None,
        outcome = &mut wait_for_result => Some(outcome)
    };
    if *compiling.borrow() {
        progress(CodemodeWasmLoadProgress::Compiling);
    }
    match completed {
        Some(outcome) => outcome,
        None => wait_for_result.await,
    }
}

fn begin_load(path: Option<PathBuf>, slot: Slot) {
    let attempt = LoadAttempt {
        path,
        slot,
        pending: true,
    };
    let load = move || attempt.run();
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(load);
    } else {
        let _ = std::thread::Builder::new()
            .name("kiana-quickjs-compile".into())
            .spawn(load);
    }
}

struct LoadAttempt {
    path: Option<PathBuf>,
    slot: Slot,
    pending: bool,
}

impl LoadAttempt {
    fn run(mut self) {
        let result = std::panic::catch_unwind(|| {
            compile(
                self.path.as_deref(),
                true,
                Some(&self.slot.source_stamp),
                || {
                    self.slot.compiling.send_replace(true);
                },
            )
        })
        .unwrap_or_else(|_| Err(CodemodeWasmError::new("QuickJS compilation panicked")));
        self.complete(result);
    }

    fn complete(&mut self, result: LoadResult) {
        self.pending = false;
        if result.is_err() {
            evict(self.path.as_deref(), &self.slot);
        }
        self.slot.result.send_replace(Some(result));
    }
}

impl Drop for LoadAttempt {
    fn drop(&mut self) {
        // 关闭 Tokio 运行时可能会丢弃仍在等待阻塞线程的任务。
        if self.pending {
            self.complete(Err(CodemodeWasmError::new(
                "QuickJS compilation did not start",
            )));
        }
    }
}

/// Synchronously compile QuickJS from its Wasm source without reading or writing either cache.
pub fn compile_quickjs_wasm(path: Option<&Path>) -> Result<CodemodeWasmModule, CodemodeWasmError> {
    if let Some(message) = path.and_then(nul_path_error) {
        return Err(CodemodeWasmError::new(message));
    }
    compile(path, false, None, || {})
}

#[cfg(feature = "wasm")]
fn compile(
    path: Option<&Path>,
    cache: bool,
    source_stamp: Option<&OnceLock<SourceStamp>>,
    on_compile: impl FnOnce(),
) -> LoadResult {
    #[cfg(test)]
    test_hooks::before_compile(path);
    let bytes: Arc<[u8]> = match path {
        Some(path) => read_source(path, source_stamp)?.into(),
        None => Arc::from(QUICKJS_WASM_BYTES),
    };
    let default = prepare_profile(
        wasmtime_impl::StackProfile::Default,
        &bytes,
        cache,
        on_compile,
    )?;
    Ok(CodemodeWasmModule::new(bytes, default, cache))
}

#[cfg(feature = "wasm")]
fn read_source(
    path: &Path,
    source_stamp: Option<&OnceLock<SourceStamp>>,
) -> Result<Vec<u8>, CodemodeWasmError> {
    use std::io::Read;

    let to_error = |error| CodemodeWasmError::new(read_error(&error, path));
    let mut file = std::fs::File::open(path).map_err(to_error)?;
    let stamp = || file.metadata().and_then(SourceStamp::from_metadata).ok();
    let before = stamp();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(to_error)?;
    let after = file.metadata().and_then(SourceStamp::from_metadata).ok();
    if let Some((slot, after)) = source_stamp.zip(after)
        && before.as_ref() == Some(&after)
    {
        let _ = slot.set(after);
    }
    Ok(bytes)
}

#[cfg(feature = "wasm")]
fn prepare_profile(
    profile: wasmtime_impl::StackProfile,
    bytes: &[u8],
    cache_enabled: bool,
    on_compile: impl FnOnce(),
) -> Result<Arc<wasmtime::Module>, CodemodeWasmError> {
    let engine = profile.engine();
    #[cfg(not(target_os = "linux"))]
    let _ = cache_enabled;
    #[cfg(target_os = "linux")]
    if cache_enabled
        && let Some(cache) = disk_cache::DiskCache::open(engine, profile.cache_name(), bytes)
    {
        if let Some(module) = cache.load(engine) {
            return Ok(Arc::new(module));
        }
        if let Ok(_fill) = cache.lock() {
            if let Some(module) = cache.load(engine) {
                return Ok(Arc::new(module));
            }
            on_compile();
            let module = compile_bytes(engine, bytes)?;
            let _ = cache.publish(&module);
            return Ok(module);
        }
    }
    on_compile();
    compile_bytes(engine, bytes)
}

/// 用指定 Engine 编译一份模块（`WebAssembly.compile(bytes)`）。
///
/// 两档栈预算各有一份编译结果（见 [`CodemodeWasmModule`]）；失败的错误文本与
/// `WebAssembly.compile` 的 `CompileError.message` 对齐（[`compile_error`]）。
#[cfg(feature = "wasm")]
fn compile_bytes(
    engine: &wasmtime::Engine,
    bytes: &[u8],
) -> Result<Arc<wasmtime::Module>, CodemodeWasmError> {
    wasmtime::Module::from_binary(engine, bytes)
        .map(Arc::new)
        .map_err(|error| CodemodeWasmError::new(compile_error(&error)))
}

/// feature `wasm` 关闭时的替身：不读文件也不编译，永远返回“后端已禁用”。
///
/// 文本有意不含 `Failed to load QuickJS: ` 前缀——由调用方（launcher 的加载路径）拼上，
/// 与 TS 在加载失败时的可观察行为一致。`_path` 完全不被使用：NUL 校验已由两个公开入口
/// （[`load_quickjs_wasm`] / [`compile_quickjs_wasm`]）完成。
#[cfg(not(feature = "wasm"))]
fn compile(
    _path: Option<&Path>,
    _cache: bool,
    _source_stamp: Option<&OnceLock<SourceStamp>>,
    _on_compile: impl FnOnce(),
) -> LoadResult {
    Err(CodemodeWasmError::new(
        "the wasm backend is disabled (enable the \"wasm\" feature)",
    ))
}

/// `WebAssembly.compile` 拒绝值的 `message`，逐条保留原因。
///
/// TS 抛的是 V8 的 `CompileError`，`message` 一行，形如
/// `WebAssembly.compile(): expected magic word 00 61 73 6d, found 6e 6f 74 20 @+0`。Rust 侧
/// 引擎是 wasmtime，文案不可能相同（docs/wiki/reference/ARCHITECTURE.md §8 的诚实清单允许引擎措辞不同），但
/// **必须**保留“到底哪里坏了”：wasmtime 的 `Display` 只有顶层上下文
/// （`failed to parse WebAssembly module`），原因在 `source()` 链里，`{:#}` 把它拼成
/// `上下文: 原因`。TS 的 message 是单行，所以把换行与连续空白压成单个空格。
#[cfg(feature = "wasm")]
fn compile_error(error: &wasmtime::Error) -> String {
    let detail = format!("{error:#}");
    let mut collapsed = String::with_capacity(detail.len());
    let mut pending_space = false;
    for ch in detail.chars() {
        if ch.is_whitespace() {
            pending_space = !collapsed.is_empty();
            continue;
        }
        if pending_space {
            collapsed.push(' ');
            pending_space = false;
        }
        collapsed.push(ch);
    }
    collapsed
}

/// Reject a path that the operating system cannot open before attempting to load it.
fn nul_path_error(path: &Path) -> Option<String> {
    path.as_os_str().as_encoded_bytes().contains(&0).then(|| {
        format!("QuickJS Wasm path contains a NUL byte. Provide a path without NUL bytes. Received {path:?}.")
    })
}

/// Node 的 `readFile` 错误消息：`CODE: <libuv 文案>, <syscall> '<path>'`。
///
/// TS 侧 `errorMessage(error)` 取 Node `Error` 的 `message`，即 `UVException` 拼出的这一行
/// （`internal/errors.js`：`` `${code}: ${uvmsg}, ${syscall}` ``，有 `path` 时追加
/// ` '${path}'`）。`code`/`uvmsg` 来自 libuv 的 errno 表（`uv_err_name`/`uv_strerror`），
/// 未收录的 errno 退回 `UNKNOWN: unknown error`。文案表与 `kiana-env::errors` 相同（本 crate
/// 零 kiana 依赖，所以本地保留一份）。
#[cfg(feature = "wasm")]
fn read_error(error: &std::io::Error, path: &Path) -> String {
    let (code, description, syscall) = describe_read_error(error);
    format!("{code}: {description}, {syscall} '{}'", path.display())
}

/// `readFile` 先 `open` 再 `read`：只有目录是在 `read` 上失败（Node 报 `EISDIR … , read`），
/// 其余错误都发生在 `open` 上。
#[cfg(all(feature = "wasm", unix))]
fn describe_read_error(error: &std::io::Error) -> (&'static str, &'static str, &'static str) {
    let Some(errno) = error.raw_os_error() else {
        return describe_error_kind(error.kind());
    };
    let (code, description) = match errno {
        libc::EPERM => ("EPERM", "operation not permitted"),
        libc::ENOENT => ("ENOENT", "no such file or directory"),
        libc::EIO => ("EIO", "i/o error"),
        libc::ENXIO => ("ENXIO", "no such device or address"),
        libc::EBADF => ("EBADF", "bad file descriptor"),
        libc::EAGAIN => ("EAGAIN", "resource temporarily unavailable"),
        libc::ENOMEM => ("ENOMEM", "not enough memory"),
        libc::EACCES => ("EACCES", "permission denied"),
        libc::EFAULT => ("EFAULT", "bad address in system call argument"),
        libc::EBUSY => ("EBUSY", "resource busy or locked"),
        libc::EEXIST => ("EEXIST", "file already exists"),
        libc::EXDEV => ("EXDEV", "cross-device link not permitted"),
        libc::ENODEV => ("ENODEV", "no such device"),
        libc::ENOTDIR => ("ENOTDIR", "not a directory"),
        libc::EISDIR => ("EISDIR", "illegal operation on a directory"),
        libc::EINVAL => ("EINVAL", "invalid argument"),
        libc::ENFILE => ("ENFILE", "file table overflow"),
        libc::EMFILE => ("EMFILE", "too many open files"),
        libc::ENOTTY => ("ENOTTY", "inappropriate ioctl for device"),
        libc::ETXTBSY => ("ETXTBSY", "text file is busy"),
        libc::EFBIG => ("EFBIG", "file too large"),
        libc::ENOSPC => ("ENOSPC", "no space left on device"),
        libc::ESPIPE => ("ESPIPE", "invalid seek"),
        libc::EROFS => ("EROFS", "read-only file system"),
        libc::EMLINK => ("EMLINK", "too many links"),
        libc::EPIPE => ("EPIPE", "broken pipe"),
        libc::ERANGE => ("ERANGE", "result too large"),
        libc::ENAMETOOLONG => ("ENAMETOOLONG", "name too long"),
        libc::ENOSYS => ("ENOSYS", "function not implemented"),
        libc::ENOTEMPTY => ("ENOTEMPTY", "directory not empty"),
        libc::ELOOP => ("ELOOP", "too many symbolic links encountered"),
        libc::EOVERFLOW => ("EOVERFLOW", "value too large for defined data type"),
        libc::EILSEQ => ("EILSEQ", "illegal byte sequence"),
        // libuv 不认识的 errno：`uvErrmapGet(errno) || uvUnmappedError`。
        _ => ("UNKNOWN", "unknown error"),
    };
    let syscall = if code == "EISDIR" { "read" } else { "open" };
    (code, description, syscall)
}

/// 非 unix 平台：按 [`std::io::ErrorKind`] 退回（Windows 的 libuv 表在 `kiana-env::sys::windows`，
/// 但本 crate 不依赖它；这里覆盖 `readFile` 会遇到的常见种类）。
#[cfg(all(feature = "wasm", not(unix)))]
fn describe_read_error(error: &std::io::Error) -> (&'static str, &'static str, &'static str) {
    describe_error_kind(error.kind())
}

/// 没有 errno 可用时的映射（与上面的 libuv 文案一致）。
#[cfg(feature = "wasm")]
fn describe_error_kind(kind: std::io::ErrorKind) -> (&'static str, &'static str, &'static str) {
    use std::io::ErrorKind;
    let (code, description, syscall) = match kind {
        ErrorKind::NotFound => ("ENOENT", "no such file or directory", "open"),
        ErrorKind::PermissionDenied => ("EACCES", "permission denied", "open"),
        ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory", "read"),
        ErrorKind::NotADirectory => ("ENOTDIR", "not a directory", "open"),
        ErrorKind::InvalidFilename => ("ENAMETOOLONG", "name too long", "open"),
        ErrorKind::InvalidInput => ("EINVAL", "invalid argument", "open"),
        ErrorKind::OutOfMemory => ("ENOMEM", "not enough memory", "open"),
        _ => ("UNKNOWN", "unknown error", "open"),
    };
    (code, description, syscall)
}

/// 模块编译共享的 `wasmtime::Engine`（`Module` 与 `Engine` 必须属于同一引擎才能
/// 实例化；`load_quickjs_wasm` 与 `runtime::vm` 必须用同一个）。
///
/// `Engine` 是 `Send + Sync` 且创建开销小但非零；`wasmtime::Module::new` 需要它。
///
/// # 为什么抬高 `max_wasm_stack`
///
/// QuickJS 对**自己的 JS 栈**有个守卫（`qjs_set_max_stack_size`，默认 512 KiB，见
/// [`crate::runtime::vm::MAX_STACK_SIZE`]），普通的 JS 递归因此是一个可 catch 的
/// `RangeError`；但 QuickJS 的 C 递归（`JSON.parse`/`JSON.stringify`、解析器）同样消耗
/// wasm 帧，而这些帧用的是宿主的原生栈。wasmtime 自己的栈上限（默认 512 KiB）远小于
/// QuickJS 守卫换算出的 wasm 栈需求，深递归会先撞上 wasmtime 的 trap——TS 侧（V8 的 4 MB
/// worker 栈）约 2 万层才 trap，2 MiB 的旧配置在 9000 层就误报 `crash`。
///
/// 实测（quickjs 0.17.0 的 `quickjs.wasm`，Node worker 默认 4 MB 栈）：
/// - `JSON.stringify` 21000/22000 层成功、23000 层 trap；嵌套数组字面量 2600 层成功、
///   2800 层 trap。TS worker 实测同一组阈值。
/// - wasmtime 要复现同一组阈值：给 `crate::runtime::vm::WASM_STACK_SIZE`（6.05 MB）后
///   Rust worker 后端的成功/崩溃边界与 TS 逐点对齐（见 `crates/kiana-codemode/tests/vm.rs`）。
///
/// 因此这里给 `crate::runtime::vm::WASM_STACK_SIZE`，并且 **VM 跑在 `runtime::vm` 自己的
/// 16 MiB 线程上**（`VM_THREAD_STACK_SIZE`）：`max_wasm_stack` 只是 wasmtime 的「允许用量」，
/// 真正耗尽原生栈仍是 SIGSEGV（进程 abort），所以原生线程栈必须显著大于它。
/// `async_stack_size` 保持在 `max_wasm_stack` 之上（8 MiB），宿主函数仍有
/// `async_stack_size - max_wasm_stack` 的余量。
///
#[cfg(feature = "wasm")]
pub fn shared_engine() -> &'static wasmtime::Engine {
    static ENGINE: OnceLock<wasmtime::Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = wasmtime::Config::new();
        config.max_wasm_stack(crate::runtime::vm::WASM_STACK_SIZE);
        config.async_stack_size(8 * 1024 * 1024);
        epoch_engine(config)
    })
}

/// inline/remote 后端用的 `Engine`：wasm 栈预算小到足以复现 TS 在调用线程（Node 主线程约
/// 1 MB 原生栈）上跑 VM 的边界（见 [`crate::runtime::vm::INLINE_WASM_STACK_SIZE`]）。
///
/// 与 [`shared_engine`] 是两个 Engine，所以模块要各编译一份（[`CodemodeWasmModule`]）。
/// `max_wasm_stack` 必须 ≤ `async_stack_size`（wasmtime 的校验），8 MiB 的 async 栈对
/// 1.1 MB 的 wasm 预算绰绰有余。
///
#[cfg(feature = "wasm")]
pub(crate) fn inline_engine() -> &'static wasmtime::Engine {
    static ENGINE: OnceLock<wasmtime::Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = wasmtime::Config::new();
        config.max_wasm_stack(crate::runtime::vm::INLINE_WASM_STACK_SIZE);
        config.async_stack_size(8 * 1024 * 1024);
        epoch_engine(config)
    })
}

#[cfg(feature = "wasm")]
fn epoch_engine(mut config: wasmtime::Config) -> wasmtime::Engine {
    config.epoch_interruption(true);
    let engine = wasmtime::Engine::new(&config).expect("codemode Wasmtime engine");
    let clock = engine.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(50));
            clock.increment_epoch();
        }
    });
    engine
}

/// 嵌入模块的字节数（校验用：637405）。
///
/// 与 [`EMBEDDED_WASM_SHA256`] 一起由单元测试 `embedded_bytes_match_the_pinned_fingerprint`
/// 钉住：替换 `js/quickjs.wasm` 时必须在同一提交里同步更新这两个常量，否则测试失败
/// （测试只在 feature `wasm` 下做长度与摘要校验；关闭时只检查字节数组为空）。
pub const EMBEDDED_WASM_LEN: usize = 637_405;

/// 嵌入模块的 SHA-256（小写十六进制，校验用）。
///
/// The 64 lowercase hex digits identify the embedded module supplied by `quickjs-wasi@3.6.2`.
pub const EMBEDDED_WASM_SHA256: &str =
    "d4c9375f2b1ca4dc95f72c8aa2982a7a9951ac8011490d79c6582df732b4bbd9";

/// 测试钩子：记录每次 `compile()` 的路径，并可注入人为延迟来制造并发重叠。
///
/// 只用于验证「并发调用同一路径只编译一次」。`cfg(test)` 下才存在，不影响发布面。
#[cfg(all(test, feature = "wasm"))]
mod test_hooks {
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    /// 每次 `compile()` 的路径（嵌入模块记为 `<embedded>`）。
    fn compiles() -> &'static Mutex<Vec<String>> {
        static COMPILES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
        COMPILES.get_or_init(|| Mutex::new(Vec::new()))
    }

    /// `compile()` 内的人为延迟（毫秒）。
    pub static DELAY_MS: AtomicU64 = AtomicU64::new(0);

    /// `compile()` 开头调用：记录路径；按 [`DELAY_MS`] 阻塞（同步睡眠，模拟慢编译）。
    pub fn before_compile(path: Option<&Path>) {
        let label = match path {
            Some(path) => path.to_string_lossy().into_owned(),
            None => "<embedded>".to_string(),
        };
        compiles().lock().expect("compile log poisoned").push(label);
        let delay = DELAY_MS.load(Ordering::SeqCst);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
    }

    /// 某路径被编译了几次。
    pub fn count_for(path: &Path) -> usize {
        let label = path.to_string_lossy();
        compiles()
            .lock()
            .expect("compile log poisoned")
            .iter()
            .filter(|entry| **entry == *label)
            .count()
    }
}

#[cfg(all(test, feature = "wasm"))]
mod cache_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_bytes_match_the_pinned_fingerprint() {
        #[cfg(feature = "wasm")]
        {
            use sha2::{Digest, Sha256};
            assert_eq!(QUICKJS_WASM_BYTES.len(), EMBEDDED_WASM_LEN);
            let digest = Sha256::digest(QUICKJS_WASM_BYTES);
            let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(hex, EMBEDDED_WASM_SHA256);
        }
        #[cfg(not(feature = "wasm"))]
        {
            assert!(QUICKJS_WASM_BYTES.is_empty());
        }
    }

    #[cfg(feature = "wasm")]
    #[tokio::test]
    async fn embedded_module_compiles() {
        let module = compile_quickjs_wasm(None).expect("embedded quickjs.wasm compiles");
        let inline = module.with_inline_stack().await.unwrap();
        assert!(Arc::ptr_eq(&module.module(), &module.module()));
        assert!(!Arc::ptr_eq(&module.module(), &inline.module()));
        assert!(Arc::ptr_eq(
            &inline.module(),
            &module.with_inline_stack().await.unwrap().module()
        ));
    }

    #[cfg(feature = "wasm")]
    #[test]
    fn missing_path_reports_an_error_and_is_not_cached() {
        let path = Path::new("/nonexistent/kiana/quickjs.wasm");
        let first = compile_quickjs_wasm(Some(path));
        assert!(first.is_err());
        // 第二次仍然尝试（不是缓存的错误）。
        assert!(compile_quickjs_wasm(Some(path)).is_err());
        assert_eq!(
            first.err().unwrap().message,
            "ENOENT: no such file or directory, open '/nonexistent/kiana/quickjs.wasm'"
        );
    }

    #[cfg(feature = "wasm")]
    #[test]
    fn invalid_bytes_report_a_parse_error_with_the_cause() {
        let dir = std::env::temp_dir().join(format!("kiana-codemode-wasm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.wasm");
        std::fs::write(&path, b"not wasm").unwrap();
        let error = compile_quickjs_wasm(Some(&path)).expect_err("bad bytes must fail");
        assert!(
            !error.message.contains('\n'),
            "message must be one line: {error}"
        );
        // TS 的 V8 文本是 `WebAssembly.compile(): expected magic word …`；引擎措辞不同，
        // 但原因（魔数不匹配）必须保留，不能只剩 `failed to parse WebAssembly module`。
        assert!(
            error.message.contains("failed to parse WebAssembly module"),
            "unexpected message: {error}"
        );
        assert!(
            error.message.contains("magic header not detected"),
            "the compile cause must survive: {error}"
        );
        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    // 与 Node 的 `readFile` 逐字对齐（golden 值由 node 26 实测：见测试里的路径构造）。
    #[cfg(all(feature = "wasm", unix))]
    #[test]
    fn read_errors_match_node_text() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir =
            std::env::temp_dir().join(format!("kiana-codemode-readerr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("file"), b"x").unwrap();

        // ENOTDIR：路径的父组件是普通文件（Node: `ENOTDIR: not a directory, open '<path>'`；
        // 实测 `readFile("/etc/passwd/quickjs.wasm")` 给出逐字相同的这一行）。
        let not_dir = dir.join("file/quickjs.wasm");
        let error = compile_quickjs_wasm(Some(&not_dir)).expect_err("ENOTDIR");
        assert_eq!(
            error.message,
            format!("ENOTDIR: not a directory, open '{}'", not_dir.display())
        );

        // EISDIR：路径是目录；Node 是 open 成功、read 失败，所以 syscall 是 `read`。
        let error = compile_quickjs_wasm(Some(&dir)).expect_err("EISDIR");
        assert_eq!(
            error.message,
            format!(
                "EISDIR: illegal operation on a directory, read '{}'",
                dir.display()
            )
        );

        // ENAMETOOLONG。
        let long = dir.join("a".repeat(300));
        let error = compile_quickjs_wasm(Some(&long)).expect_err("ENAMETOOLONG");
        assert_eq!(
            error.message,
            format!("ENAMETOOLONG: name too long, open '{}'", long.display())
        );

        // ELOOP（符号链接环）。
        let loop_a = dir.join("loop-a");
        let loop_b = dir.join("loop-b");
        symlink(&loop_b, &loop_a).unwrap();
        symlink(&loop_a, &loop_b).unwrap();
        let error = compile_quickjs_wasm(Some(&loop_a)).expect_err("ELOOP");
        assert_eq!(
            error.message,
            format!(
                "ELOOP: too many symbolic links encountered, open '{}'",
                loop_a.display()
            )
        );

        // ENOENT。
        let missing = dir.join("missing.wasm");
        let error = compile_quickjs_wasm(Some(&missing)).expect_err("ENOENT");
        assert_eq!(
            error.message,
            format!(
                "ENOENT: no such file or directory, open '{}'",
                missing.display()
            )
        );

        // SAFETY: geteuid takes no arguments. Skip the EACCES case as root.
        if unsafe { libc::geteuid() } != 0 {
            let locked = dir.join("locked");
            std::fs::create_dir_all(&locked).unwrap();
            std::fs::write(locked.join("x.wasm"), b"x").unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let denied = locked.join("x.wasm");
            let error = compile_quickjs_wasm(Some(&denied)).expect_err("EACCES");
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(
                error.message,
                format!("EACCES: permission denied, open '{}'", denied.display())
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(all(feature = "wasm", unix))]
    #[test]
    fn nul_paths_report_a_rust_path_validation_error() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/nul_path_cases.json"))
                .expect("fixture parses");
        let cases = fixture.as_array().expect("fixture is an array");
        assert!(cases.len() >= 15);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let path = Path::new(case["path"].as_str().unwrap());
            let error = compile_quickjs_wasm(Some(path)).expect_err(name);
            assert!(
                error
                    .message
                    .starts_with("QuickJS Wasm path contains a NUL byte."),
                "case {name}: {error}"
            );
            assert!(!error.message.contains('\0'), "case {name}: {error}");
            assert!(!error.message.contains('\n'), "case {name}: {error}");
            let cached_error = poll_once(load_quickjs_wasm(Some(path))).expect_err(name);
            assert_eq!(cached_error.message, error.message, "case {name}");
        }
    }

    /// 最小的单次 poll：`load_quickjs_wasm` 的 NUL 分支在第一个 `await` 之前返回，
    /// 因此不需要 tokio 运行时（测试线程里构造 runtime 会与 `#[tokio::test]` 冲突）。
    #[cfg(all(feature = "wasm", unix))]
    fn poll_once<F: std::future::Future>(future: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        let mut future = std::pin::pin!(future);
        let waker = Waker::noop();
        let mut context = Context::from_waker(waker);
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("nul-path validation must not await"),
        }
    }

    #[cfg(all(feature = "wasm", unix))]
    #[test]
    fn non_utf8_paths_get_distinct_cache_slots() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let dir =
            std::env::temp_dir().join(format!("kiana-codemode-nonutf8-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 两个文件名只在非法 UTF-8 字节上不同，`to_string_lossy` 都是 "bad<U+FFFD>.wasm"。
        let first = dir.join(OsStr::from_bytes(b"bad\xff.wasm"));
        let second = dir.join(OsStr::from_bytes(b"bad\xfe.wasm"));
        assert_eq!(
            first.to_string_lossy(),
            second.to_string_lossy(),
            "the lossy forms must collide, or this test proves nothing"
        );
        std::fs::write(&first, b"\0asm\x01\0\0\0").unwrap();
        std::fs::write(&second, b"\0asm\x01\0\0\0").unwrap();

        let module = compile_quickjs_wasm(None).expect("embedded quickjs.wasm compiles");
        let first_slot = slot_for(Some(&first));
        first_slot.result.send_replace(Some(Ok(module)));
        let second_slot = slot_for(Some(&second));
        assert!(
            !Arc::ptr_eq(&first_slot, &second_slot),
            "distinct paths must not share a slot"
        );
        assert!(second_slot.result.borrow().is_none());

        evict(Some(&first), &first_slot);
        evict(Some(&second), &second_slot);
        std::fs::remove_dir_all(&dir).ok();
    }
}
