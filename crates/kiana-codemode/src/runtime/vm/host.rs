//! 保存 Wasm Store 的宿主回调状态与缓存的 QuickJS 导出句柄。
//! 提供线性内存访问与 QuickJS 值转换，沿用原有句柄所有权约定。

use std::sync::Arc;
use std::{collections::HashMap, fmt};

use wasmtime::{Caller, Extern, Memory, TypedFunc};

use super::StartVmOptions;
use super::clock::{Prng, VirtualClock, js_to_uint32};
use super::imports::PromiseRejection;
use crate::runtime::diagnostics::{CallSite, WASM_MEMORY_LIMIT_BYTES};
use crate::runtime::protocol::WorkerToHostMessage;

// ---- 宿主回调需要克隆的 wasm 导出句柄 ----

/// 从宿主回调内调用 wasm 导出所需的一小撮函数（`TypedFunc` 是 `Send + Sync` 的轻量句柄）。
#[derive(Clone)]
pub(super) struct HostApi {
    pub(super) qjs_free_value: TypedFunc<i32, ()>,
    pub(super) qjs_get_value_ptr: TypedFunc<i32, i32>,
    pub(super) qjs_dup_value: TypedFunc<i32, i32>,
    pub(super) qjs_new_string: TypedFunc<(i32, i32), i32>,
    pub(super) qjs_new_error: TypedFunc<(), i32>,
    pub(super) qjs_throw: TypedFunc<i32, i32>,
    pub(super) qjs_set_prop_string: TypedFunc<(i32, i32, i32), i32>,
    pub(super) qjs_get_string_len: TypedFunc<(i32, i32), i32>,
    pub(super) qjs_free_cstring: TypedFunc<i32, ()>,
    pub(super) qjs_is_undefined: TypedFunc<i32, i32>,
    pub(super) qjs_get_float64: TypedFunc<i32, f64>,
    pub(super) qjs_get_bool: TypedFunc<i32, i32>,
    pub(super) wasm_malloc: TypedFunc<i32, i32>,
    pub(super) wasm_free: TypedFunc<i32, ()>,
}

/// VM 的 `Store` 数据：宿主回调需要的全部状态。
pub(super) struct VmState {
    pub(super) limits: wasmtime::StoreLimits,
    pub(super) memory_limit_bytes: Option<f64>,
    pub(super) pending_calls: HashMap<u64, CallSite>,
    pub(super) active_result: Option<CallSite>,
    /// 发往宿主的消息（同步调用，不得重入 VM）。
    pub(super) post: Arc<dyn Fn(WorkerToHostMessage) + Send + Sync>,
    pub(super) rejections: Vec<PromiseRejection>,
    pub(super) reported_rejections: usize,
    pub(super) deferred_done: Option<WorkerToHostMessage>,
    pub(super) exit_requested: bool,
    /// QuickJS 的 interrupt handler。
    pub(super) should_interrupt: Arc<dyn Fn() -> bool + Send + Sync>,
    /// 确定性模式的时钟；`None` 即非确定性（宿主时钟、宿主随机、宿主时区）。
    pub(super) clock: Option<VirtualClock>,
    /// 确定性模式的随机源（种子 `seed ^ 0x9e3779b9`）。
    pub(super) random: Option<Prng>,
    /// 已发出的调用总数（tools + globals）。
    pub(super) issued: u64,
    /// 正在处理的结果号（0 = 脚本的首次运行）。
    pub(super) current: u64,
    /// 实例化之后填入；宿主回调据此调用 wasm 导出。
    pub(super) host: Option<Arc<HostApi>>,
    pub(super) memory: Option<Memory>,
    // One guest length word per active conversion. Nested conversions can
    // allocate another word while the outer callback holds the cached one.
    string_length_word: Option<i32>,
    /// 缓存的一次性 `undefined` 句柄（npm 的 `vm.undefined` 单例）。
    ///
    /// `host_call` 的返回值归 C 跳板所有，所以每次都 `qjs_dup_value` 这个句柄；它本身
    /// 与 VM 同寿，绝不 `qjs_free_value`（free 了会让 `dup` 出来的引用悬空）。
    pub(super) undefined: i32,
}

impl fmt::Debug for VmState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VmState")
            .field("clock", &self.clock)
            .field("issued", &self.issued)
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

impl VmState {
    /// 从启动选项派生初始状态。
    ///
    /// 确定性模式同时建虚拟时钟与 PRNG：时钟保留原始 `seed`（创建期读数时 +1），PRNG 用
    /// `seed ^ 0x9e3779b9` 另起一个种子。非确定性时两者都是 `None`，对应的导入函数改读
    /// 宿主时钟与宿主熵。
    pub(super) fn new(options: &StartVmOptions) -> Self {
        let clock = options
            .data
            .deterministic
            .map(|deterministic| VirtualClock {
                creating: true,
                started_at: deterministic.started_at,
                now: deterministic.started_at,
                seed: js_to_uint32(deterministic.seed),
            });
        let random = clock.map(|clock| Prng::new(clock.seed ^ 0x9e37_79b9));
        VmState {
            limits: wasmtime::StoreLimitsBuilder::new()
                .memory_size(WASM_MEMORY_LIMIT_BYTES)
                .build(),
            memory_limit_bytes: options.data.memory_limit_bytes,
            pending_calls: HashMap::new(),
            active_result: None,
            post: Arc::clone(&options.post),
            rejections: Vec::new(),
            reported_rejections: 0,
            deferred_done: None,
            exit_requested: false,
            should_interrupt: Arc::clone(&options.should_interrupt),
            clock,
            random,
            issued: 0,
            current: 0,
            host: None,
            memory: None,
            string_length_word: None,
            undefined: 0,
        }
    }
}

// ---- 宿主回调内的内存读写 ----

/// 栈上的宿主回调一律用 `i32` 表示 wasm 指针（wasm 的 i32 在 Rust 侧就是 `i32`）。
///
/// 取不到实例的 `memory` 导出时返回 `None`。返回 `i32` 的宿主回调（`host_call`/`bridge`、
/// WASI 的文件与随机数导入）没有 `Result` 通道，调用方只能走保守分支（返回哨兵值/空串/
/// `ERRNO_BADF`），不能 panic。`clock_time_get_import` 是例外：它返回
/// `Result<i32, wasmtime::Error>`（非有限时钟的 `RangeError` 走 `Err`），但取不到 `memory`
/// 时同样只能 `Ok(ERRNO_BADF)`。
pub(super) fn host_memory(caller: &mut Caller<'_, VmState>) -> Option<Memory> {
    if let Some(memory) = caller.data().memory {
        return Some(memory);
    }
    match caller.get_export("memory") {
        Some(Extern::Memory(memory)) => Some(memory),
        _ => None,
    }
}

/// 将 wasm32 的地址位模式解释为无符号偏移。
pub(super) fn wasm_addr(ptr: i32) -> usize {
    ptr as u32 as usize
}

/// 读 4 字节小端 u32；越界或读失败时返回 0（`memory.read` 的错误被丢弃）。
///
/// `offset` 是 guest 传入的 wasm32 地址。这里不做完整性校验：回调没有可回报错误的通道，
/// 需要区分「读到 0」与「读失败」的调用方请用 [`read_bytes_at`]。
pub(super) fn read_u32_at(caller: &mut Caller<'_, VmState>, memory: &Memory, offset: i32) -> u32 {
    let mut bytes = [0u8; 4];
    let _ = memory.read(&*caller, wasm_addr(offset), &mut bytes);
    u32::from_le_bytes(bytes)
}

/// 写 4 字节小端；越界或写失败被静默丢弃（原因同上）。
pub(super) fn write_u32_at(
    caller: &mut Caller<'_, VmState>,
    memory: &Memory,
    offset: i32,
    value: u32,
) {
    let _ = memory.write(&mut *caller, wasm_addr(offset), &value.to_le_bytes());
}

/// 写 8 字节小端（WASI 时钟结果的布局，见模块文档）。
pub(super) fn write_u64_at(
    caller: &mut Caller<'_, VmState>,
    memory: &Memory,
    offset: i32,
    value: u64,
) {
    let _ = memory.write(&mut *caller, wasm_addr(offset), &value.to_le_bytes());
}

/// 读一段定长字节；越界或读失败返回 `None`。
///
/// 与上面的定长读写不同，这里把失败暴露给调用方：字符串内容是否完整会影响后续语义
/// （`host_call_import` 因此把 `None` 当空串，而不是补零当成真实文本）。
fn read_bytes_at(
    caller: &mut Caller<'_, VmState>,
    memory: &Memory,
    offset: i32,
    len: u32,
) -> Option<Vec<u8>> {
    let start = wasm_addr(offset);
    let end = start.checked_add(len as usize)?;
    Some(memory.data(&*caller).get(start..end)?.to_vec())
}

/// WTF-8 → UTF-8：把 QuickJS 字符串的字节解码成 Rust `String`。
///
/// quickjs-wasi 的 `decodeWtf8` 把孤立代理项（`0xED 0xA0..0xBF 0x80..0xBF`）解回 JS 字符串
/// 里的**单个**代理项码元；Rust 的 `String` 不是 WTF-8，装不下代理项，所以按
/// `kiana_json::js_parse` 同一条既定策略（docs/wiki/reference/ARCHITECTURE.md §8 第 31 条：孤立代理项 → U+FFFD）
/// 把每个代理项换成**一个** U+FFFD。
///
/// 不能直接用 `String::from_utf8_lossy`：它按非法**字节**替换，一个 3 字节的代理项会变成
/// 3 个 U+FFFD，文本长度进一步偏离既定策略。合法 UTF-8（含 4 字节的星平面字符）逐字节一致。
pub(super) fn decode_wtf8(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    // 快路径：没有 `ED A0..BF` 开头的代理项序列时，标准 UTF-8 解码已经正确。
    if !bytes
        .windows(2)
        .any(|pair| pair[0] == 0xED && (0xA0..=0xBF).contains(&pair[1]))
    {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut text = String::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let first = bytes[index];
        let width = match first {
            0x00..=0x7F => 1,
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 0,
        };
        let mut code = 0u32;
        let valid = width > 0
            && index + width <= bytes.len()
            && bytes[index + 1..index + width]
                .iter()
                .all(|byte| (0x80..=0xBF).contains(byte));
        if valid {
            code = match width {
                1 => u32::from(first),
                2 => (u32::from(first & 0x1F) << 6) | u32::from(bytes[index + 1] & 0x3F),
                3 => {
                    (u32::from(first & 0x0F) << 12)
                        | (u32::from(bytes[index + 1] & 0x3F) << 6)
                        | u32::from(bytes[index + 2] & 0x3F)
                }
                _ => {
                    (u32::from(first & 0x07) << 18)
                        | (u32::from(bytes[index + 1] & 0x3F) << 12)
                        | (u32::from(bytes[index + 2] & 0x3F) << 6)
                        | u32::from(bytes[index + 3] & 0x3F)
                }
            };
        }
        // 代理项与超范围码点（`char::from_u32` 拒绝）各换一个 U+FFFD。
        match char::from_u32(code).filter(|_| valid) {
            Some(ch) => text.push(ch),
            None => text.push(char::REPLACEMENT_CHARACTER),
        }
        // 非法序列只前进一个字节（与 `TextDecoder` 一样不吞掉后续的 ASCII 字节）。
        index += if valid { width } else { 1 };
    }
    text
}

/// 读 `(offset, len)` 指定的一段 wasm 内存，并按 WTF-8 解码成 `String`
/// （`host_call` 传入的函数名走这里）。
///
/// `len < 0` 按 0 处理；越界/读失败返回 `None`，不从这段内存里猜内容。
pub(super) fn read_mem_string(
    caller: &mut Caller<'_, VmState>,
    memory: &Memory,
    offset: i32,
    len: i32,
) -> Option<String> {
    let bytes = read_bytes_at(caller, memory, offset, len.max(0) as u32)?;
    Some(decode_wtf8(&bytes))
}

/// `JSValueHandle::toString()`：长度感知的 WTF-8 读取。
///
/// 孤立代理项在 WTF-8 里是 `0xED 0xA0..0xBF` 开头的 3 字节序列；Rust 的 `String` 装不下
/// 代理项，按 [`decode_wtf8`] 换成一个 U+FFFD（spec 附录 A.6 同族偏差）。
pub(super) fn host_to_string(caller: &mut Caller<'_, VmState>, ptr: i32) -> String {
    let Some(api) = caller.data().host.clone() else {
        return String::new();
    };
    let Some(memory) = host_memory(caller) else {
        return String::new();
    };
    let len_ptr = caller
        .data_mut()
        .string_length_word
        .take()
        .unwrap_or_else(|| api.wasm_malloc.call(&mut *caller, 4).unwrap_or_default());
    if len_ptr == 0 {
        return String::new();
    }
    let text = match api.qjs_get_string_len.call(&mut *caller, (ptr, len_ptr)) {
        Ok(0) => "<null>".to_string(),
        Ok(cstr) => {
            let len = read_u32_at(caller, &memory, len_ptr) as usize;
            let start = wasm_addr(cstr);
            let bytes = memory.data(&*caller).get(start..start.saturating_add(len));
            let text = decode_wtf8(bytes.unwrap_or_default());
            let _ = api.qjs_free_cstring.call(&mut *caller, cstr);
            text
        }
        Err(_) => String::new(),
    };
    if let Some(nested_word) = caller.data_mut().string_length_word.replace(len_ptr) {
        let _ = api.wasm_free.call(&mut *caller, nested_word);
    }
    text
}

/// 以下四个是 `HostApi` 的薄包装：wasm 调用失败时一律给保守值（`undefined` 判定为 false、
/// 数字为 `NaN`、布尔为 false、释放静默跳过），因为宿主回调里没有别的失败通道。
///
/// 实参缺失（`argc` 不够）在 `imports::bridge_call` 上游已经按 JS 的 `undefined` 处理，不依赖这里。
pub(super) fn host_is_undefined(caller: &mut Caller<'_, VmState>, ptr: i32) -> bool {
    match caller.data().host.clone() {
        Some(api) => api
            .qjs_is_undefined
            .call(&mut *caller, ptr)
            .map(|value| value != 0)
            .unwrap_or(false),
        None => false,
    }
}

pub(super) fn host_to_number(caller: &mut Caller<'_, VmState>, ptr: i32) -> f64 {
    match caller.data().host.clone() {
        Some(api) => api
            .qjs_get_float64
            .call(&mut *caller, ptr)
            .unwrap_or(f64::NAN),
        None => f64::NAN,
    }
}

pub(super) fn host_to_bool(caller: &mut Caller<'_, VmState>, ptr: i32) -> bool {
    match caller.data().host.clone() {
        Some(api) => api
            .qjs_get_bool
            .call(&mut *caller, ptr)
            .map(|value| value != 0)
            .unwrap_or(false),
        None => false,
    }
}

fn host_free(caller: &mut Caller<'_, VmState>, ptr: i32) {
    if let Some(api) = caller.data().host.clone() {
        let _ = api.qjs_free_value.call(&mut *caller, ptr);
    }
}

/// 把一段文本写进 wasm 内存并生成 guest 字符串值（`writeString` + `qjs_new_string`）。
fn host_new_string(caller: &mut Caller<'_, VmState>, text: &str) -> Option<i32> {
    let api = caller.data().host.clone()?;
    let memory = host_memory(caller)?;
    let bytes = text.as_bytes();
    let ptr = api
        .wasm_malloc
        .call(&mut *caller, bytes.len() as i32 + 1)
        .ok()?;
    if ptr == 0 {
        return None;
    }
    let mut buffer = bytes.to_vec();
    buffer.push(0);
    let _ = memory.write(&mut *caller, wasm_addr(ptr), &buffer);
    let value = api
        .qjs_new_string
        .call(&mut *caller, (ptr, bytes.len() as i32))
        .ok();
    let _ = api.wasm_free.call(&mut *caller, ptr);
    value
}

/// `newError(message)`：造一个 `Error`，把 `message` 设成自有属性。
fn host_new_error(caller: &mut Caller<'_, VmState>, message: &str) -> Option<i32> {
    let api = caller.data().host.clone()?;
    let Ok(error) = api.qjs_new_error.call(&mut *caller, ()) else {
        return None;
    };
    let Some(message_value) = host_new_string(caller, message) else {
        return Some(error);
    };
    let Some(memory) = host_memory(caller) else {
        host_free(caller, message_value);
        return Some(error);
    };
    let Ok(key_ptr) = api.wasm_malloc.call(&mut *caller, 8) else {
        host_free(caller, message_value);
        return Some(error);
    };
    if key_ptr != 0 {
        let _ = memory.write(&mut *caller, wasm_addr(key_ptr), b"message\0");
        let _ = api
            .qjs_set_prop_string
            .call(&mut *caller, (error, key_ptr, message_value));
        let _ = api.wasm_free.call(&mut *caller, key_ptr);
    }
    host_free(caller, message_value);
    Some(error)
}

/// `handleHostCall` 的错误路径：把消息作为 guest 的 `Error` 抛出，返回 `0`。
pub(super) fn host_throw(caller: &mut Caller<'_, VmState>, message: &str) -> i32 {
    let Some(api) = caller.data().host.clone() else {
        return 0;
    };
    let Some(error) = host_new_error(caller, message) else {
        return 0;
    };
    let _ = api.qjs_throw.call(&mut *caller, error);
    host_free(caller, error);
    0
}

/// 取 undefined 的 **dup**。
///
/// `host_call` 的返回值归 C 跳板所有（它负责释放），所以这里给出一份新的引用；缓存的
/// 单例本身绝不释放（见 [`VmState::undefined`]）。
pub(super) fn host_return_undefined(caller: &mut Caller<'_, VmState>) -> i32 {
    let Some(api) = caller.data().host.clone() else {
        return 0;
    };
    let undefined = caller.data().undefined;
    if undefined == 0 {
        return 0;
    }
    api.qjs_dup_value.call(&mut *caller, undefined).unwrap_or(0)
}

/// 第 `index` 个实参的指针；缺省（`argc` 不够）时是 `None`（JS 侧的 `undefined`）。
pub(super) fn call_argument(
    caller: &mut Caller<'_, VmState>,
    memory: &Memory,
    argv_ptr: i32,
    argc: i32,
    index: i32,
) -> Option<i32> {
    if index >= argc || argv_ptr == 0 {
        return None;
    }
    Some(read_u32_at(caller, memory, argv_ptr + index * 4) as i32)
}
