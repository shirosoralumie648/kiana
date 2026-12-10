//! 实现 QuickJS 的 env 与 WASI 导入，并按照原顺序注册到 linker。
//! 通过 bridge 在 prelude 与宿主之间转发调用、输出和完成消息。

use std::ops::Range;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use wasmtime::{Caller, Linker};

use super::StartVmError;
use super::clock::{Prng, js_to_uint64, nanos_from_millis, wall_clock_millis};
use super::errors::{HostThrown, describe_guest_memory_error, start_error};
use super::host::{
    VmState, call_argument, host_is_undefined, host_memory, host_return_undefined, host_throw,
    host_to_bool, host_to_number, host_to_string, read_mem_string, read_u32_at, wasm_addr,
    write_u32_at, write_u64_at,
};
use crate::runtime::diagnostics::CallSite;
use crate::runtime::protocol::{CallTarget, WorkerToHostMessage};
use crate::types::{CodemodeDuring, CodemodeOutputItem};

/// `bridge` 宿主函数的注册名。
pub(super) const BRIDGE_NAME: &str = "bridge";

/// WASI 的 `ERRNO_SUCCESS`。
const ERRNO_SUCCESS: i32 = 0;
/// WASI 的 `ERRNO_BADF`。
const ERRNO_BADF: i32 = 8;
/// WASI 的 `ERRNO_FAULT`。
const ERRNO_FAULT: i32 = 21;
/// WASI 的 `ERRNO_NOSYS`。
const ERRNO_NOSYS: i32 = 52;

/// WASI 的 `CLOCK_REALTIME`。
const CLOCK_REALTIME: i32 = 0;
/// WASI 的 `CLOCK_MONOTONIC`。
const CLOCK_MONOTONIC: i32 = 1;

/// `fs_filetype = CHARACTER_DEVICE`（`fd_fdstat_get` 对 fd 1/2 的回答）。
const FILETYPE_CHARACTER_DEVICE: u8 = 2;

pub(super) const MAX_REJECTION_WARNINGS: usize = 10;

pub(super) struct PromiseRejection {
    identity: i32,
    pub(super) promise: i32,
    pub(super) reason: i32,
}

// ---- `bridge` 宿主函数 ----

/// `bridge(kind, a, b, c)`：prelude 与宿主之间**唯一**的通道。
///
/// TS: `startVm` 里的 `vm.newFunction("bridge", …)`。
fn bridge_call(caller: &mut Caller<'_, VmState>, argc: i32, argv_ptr: i32) -> i32 {
    let Some(memory) = host_memory(caller) else {
        return host_throw(caller, "Host callback \"bridge\" is not registered");
    };
    let Some(kind_handle) = call_argument(caller, &memory, argv_ptr, argc, 0) else {
        return host_throw(caller, "Host callback \"bridge\" is not registered");
    };
    // `kind.toString()`；后面的分支还会再读一次（TS 的 `kind.toString() === "call"`）。
    let kind = host_to_string(caller, kind_handle);
    let a = call_argument(caller, &memory, argv_ptr, argc, 1);
    let b = call_argument(caller, &memory, argv_ptr, argc, 2);
    let c = call_argument(caller, &memory, argv_ptr, argc, 3);
    let is_undefined = |caller: &mut Caller<'_, VmState>, value: Option<i32>| match value {
        None => true,
        Some(ptr) => host_is_undefined(caller, ptr),
    };
    // 实参约定（`exit` 的参数与 `done` 一致）：
    // - 缺失实参按 JS 的 `undefined` 处理（`call_argument` 返回 `None`）；
    // - 需要文本而值缺失时退化成空串，而不是抛错；
    // - 未识别的 kind 静默忽略，仍返回 `undefined`。
    match kind.as_str() {
        "call" | "global" | "output" if caller.data().deferred_done.is_some() => {}
        "call" | "global" => {
            let id = js_to_uint64(a.map(|ptr| host_to_number(caller, ptr)).unwrap_or(f64::NAN));
            let name = b.map(|ptr| host_to_string(caller, ptr)).unwrap_or_default();
            let args = if is_undefined(caller, c) {
                None
            } else {
                Some(c.map(|ptr| host_to_string(caller, ptr)).unwrap_or_default())
            };
            let target = if kind == "call" {
                CallTarget::Tool
            } else {
                CallTarget::Global
            };
            let state = caller.data_mut();
            state.issued = state.issued.wrapping_add(1);
            state.pending_calls.insert(
                id,
                CallSite {
                    id,
                    target,
                    name: name.clone(),
                },
            );
            let post = Arc::clone(&state.post);
            post(WorkerToHostMessage::Call {
                id,
                target,
                name,
                args,
            });
        }
        "output" => {
            let output_kind = a.map(|ptr| host_to_string(caller, ptr)).unwrap_or_default();
            let data = b.map(|ptr| host_to_string(caller, ptr)).unwrap_or_default();
            let item = if output_kind == "image" {
                let mime = c.map(|ptr| host_to_string(caller, ptr)).unwrap_or_default();
                CodemodeOutputItem::image(data, mime)
            } else if output_kind == "console" {
                CodemodeOutputItem::console(data)
            } else {
                CodemodeOutputItem::text(data)
            };
            let post = Arc::clone(&caller.data().post);
            post(WorkerToHostMessage::Output { item });
        }
        "done" | "exit" => {
            let during = caller.data().clock.map(|_| CodemodeDuring {
                seq: caller.data().current,
                issued: caller.data().issued,
            });
            let ok = a.map(|ptr| host_to_bool(caller, ptr)).unwrap_or(false);
            let message = if ok {
                let value = if is_undefined(caller, b) {
                    None
                } else {
                    Some(b.map(|ptr| host_to_string(caller, ptr)).unwrap_or_default())
                };
                let writes = c.map(|ptr| host_to_string(caller, ptr)).unwrap_or_default();
                WorkerToHostMessage::done_ok(value, writes, during)
            } else {
                let error = b.map(|ptr| host_to_string(caller, ptr)).unwrap_or_default();
                let state = caller.data();
                let error = describe_guest_memory_error(
                    error,
                    state.memory_limit_bytes,
                    state.active_result.as_ref(),
                );
                WorkerToHostMessage::done_error(error, during)
            };
            // Let the session post rejection warnings before this terminal event.
            let state = caller.data_mut();
            state.deferred_done = Some(message);
            state.exit_requested = kind == "exit";
        }
        _ => {}
    }
    host_return_undefined(caller)
}

/// `env.host_call`：QuickJS 调用宿主函数时的跳板。
///
/// TS: `QuickJS.handleHostCall`。唯一注册的回调名是 [`BRIDGE_NAME`]；未注册的名字按 TS
/// 的文案抛进 guest。
fn host_call_import(
    mut caller: Caller<'_, VmState>,
    name_ptr: i32,
    name_len: i32,
    _this_ptr: i32,
    argc: i32,
    argv_ptr: i32,
) -> i32 {
    let Some(memory) = host_memory(&mut caller) else {
        return 0;
    };
    let name = read_mem_string(&mut caller, &memory, name_ptr, name_len).unwrap_or_default();
    if name != BRIDGE_NAME {
        let message = format!(
            "Host callback \"{name}\" is not registered: it was unregistered, its ephemeral function handle was disposed, or it was never re-registered after a snapshot restore."
        );
        return host_throw(&mut caller, &message);
    }
    bridge_call(&mut caller, argc, argv_ptr)
}

/// `env.host_interrupt`：QuickJS 在脚本运行时轮询。
fn host_interrupt_import(caller: Caller<'_, VmState>) -> i32 {
    let state = caller.data();
    i32::from(state.exit_requested || (state.should_interrupt)())
}

/// QuickJS calls again with `is_handled` when a handler is attached to a rejected promise.
fn host_promise_rejection_import(
    mut caller: Caller<'_, VmState>,
    promise_ptr: i32,
    reason_ptr: i32,
    is_handled: i32,
) {
    let Some(api) = caller.data().host.clone() else {
        return;
    };
    // Each callback owns two fresh handles. Use the object pointer for identity and keep
    // the original promise alive until the checkpoint so its identity cannot be recycled.
    if promise_ptr != 0
        && let Ok(identity) = api.qjs_get_value_ptr.call(&mut caller, promise_ptr)
        && identity != 0
    {
        let state = caller.data_mut();
        if is_handled == 0
            && !state.exit_requested
            && state.rejections.len() + state.reported_rejections < MAX_REJECTION_WARNINGS
        {
            state.rejections.push(PromiseRejection {
                identity,
                promise: promise_ptr,
                reason: reason_ptr,
            });
            return;
        }
        if is_handled != 0
            && let Some(index) = state
                .rejections
                .iter()
                .position(|item| item.identity == identity)
        {
            let previous = state.rejections.remove(index);
            let _ = api.qjs_free_value.call(&mut caller, previous.promise);
            let _ = api.qjs_free_value.call(&mut caller, previous.reason);
        }
    }
    let _ = api.qjs_free_value.call(&mut caller, promise_ptr);
    let _ = api.qjs_free_value.call(&mut caller, reason_ptr);
}

/// `env.host_module_normalize`：没有 normalize handler 时返回 specifier 的副本（malloc 的结果，
/// 调用方负责 free）。
fn host_module_normalize_import(
    mut caller: Caller<'_, VmState>,
    _base_name_ptr: i32,
    name_ptr: i32,
) -> i32 {
    let Some(api) = caller.data().host.clone() else {
        return 0;
    };
    let Some(memory) = host_memory(&mut caller) else {
        return 0;
    };
    let mut bytes = Vec::new();
    let mut offset = wasm_addr(name_ptr);
    loop {
        let mut byte = [0u8; 1];
        if memory.read(&mut caller, offset, &mut byte).is_err() {
            break;
        }
        if byte[0] == 0 {
            break;
        }
        bytes.push(byte[0]);
        offset += 1;
    }
    let Ok(ptr) = api.wasm_malloc.call(&mut caller, bytes.len() as i32 + 1) else {
        return 0;
    };
    if ptr == 0 {
        return 0;
    }
    bytes.push(0);
    let _ = memory.write(&mut caller, wasm_addr(ptr), &bytes);
    ptr
}

/// `env.host_module_load`：没有 loader 时返回 `0`（TS 的同名分支）。
fn host_module_load_import(_caller: Caller<'_, VmState>, _name_ptr: i32, _out_len_ptr: i32) -> i32 {
    0
}

/// `env.host_get_timezone_offset(hi, lo)`：UTC 偏移的**秒**数（正数在东）。
///
/// 确定性模式固定 `timezoneOffset: 0` → 恒 `0`（`-0 * 60`）。
fn host_get_timezone_offset_import(caller: Caller<'_, VmState>, hi: i32, lo: i32) -> i32 {
    if caller.data().clock.is_some() {
        return 0;
    }
    let seconds = ((i64::from(hi)) << 32) | i64::from(lo as u32);
    host_timezone_offset_seconds(seconds)
}

/// 宿主时区在 `unix_seconds` 时刻相对 UTC 的偏移（秒，正数在东）。
///
/// `getTimezoneOffset()` 是「UTC − 本地」的分钟数，quickjs-wasi 取反并乘 60，等价于 libc 的
/// `tm_gmtoff`。没有本地时区信息时（非 unix）返回 0，与 `TZ=UTC` 相同。
///
/// # unsafe
///
/// `localtime_r` 要求 `tm` 可写；`zeroed()` 得到全零的 `libc::tm`（纯数据，无析构），
/// 调用成功后由 libc 填充（本函数只读 `tm_gmtoff`）。`time` 只在调用期间被借用，返回后
/// 不再使用。返回空指针表示时区数据不可用，此时不读 `tm` 的任何字段。
#[cfg(unix)]
fn host_timezone_offset_seconds(unix_seconds: i64) -> i32 {
    let time: libc::time_t = unix_seconds as libc::time_t;
    // SAFETY: an all-zero libc::tm is valid output storage.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: time is readable and tm is writable for the duration of the call.
    let result = unsafe { libc::localtime_r(&time, &mut tm) };
    if result.is_null() {
        return 0;
    }
    tm.tm_gmtoff as i32
}

/// 非 unix 宿主：没有本地时区数据库可用，按 UTC 处理。
#[cfg(not(unix))]
fn host_timezone_offset_seconds(_unix_seconds: i64) -> i32 {
    0
}

// ---- WASI preview1 子集 ----

/// `wasi_snapshot_preview1.clock_time_get`：虚拟时钟或宿主时钟，写**小端 u64** ns。
///
/// TS: `deterministicWasi(clock).clock_time_get` 与 `createWasiShim` 的同名函数。
///
/// 确定性模式下 `BigInt(Math.round(clock.now))` 在 `now` 是 `NaN`/`±Infinity` 时抛
/// `RangeError`（非有限值只能来自非有限的 `startedAt`）。这个异常从 WASI 导入函数抛出，
/// QuickJS 的 C 代码接不住，于是整个 wasm 调用中止、异常冒到宿主——这里用
/// [`HostThrown`] + wasmtime 的宿主错误复刻同样的路径：guest 的 `try/catch` 接不住，
/// `startVm`/`deliver` 把它变成 `crash`。
fn clock_time_get_import(
    mut caller: Caller<'_, VmState>,
    clock_id: i32,
    _precision: i64,
    result_ptr: i32,
) -> Result<i32, wasmtime::Error> {
    let Some(memory) = host_memory(&mut caller) else {
        return Ok(ERRNO_BADF);
    };
    let nanoseconds = match caller.data().clock {
        Some(clock) => {
            if clock.creating {
                // QuickJS 用这次读数（微秒）播种 Math.random()，并把 0 变成 1，所以 seed s 读 s + 1。
                if clock_id == CLOCK_REALTIME {
                    Ok((u64::from(clock.seed) + 1).wrapping_mul(1_000))
                } else {
                    Ok(0)
                }
            } else if clock_id == CLOCK_REALTIME {
                nanos_from_millis(clock.now)
            } else {
                // TS 对 `clockId !== 0` 一律按 monotonic 处理（只看 `clock.startedAt`）。
                nanos_from_millis(clock.now - clock.started_at)
            }
        }
        None => {
            // 非确定性模式两个时钟都读宿主墙钟（这里没有单调时钟源）；其余 clock id 按
            // WASI 的约定返回 NOSYS。
            if clock_id == CLOCK_REALTIME || clock_id == CLOCK_MONOTONIC {
                nanos_from_millis(wall_clock_millis())
            } else {
                return Ok(ERRNO_NOSYS);
            }
        }
    };
    let nanoseconds = match nanoseconds {
        Ok(value) => value,
        Err(error) => {
            return Err(wasmtime::Error::new(HostThrown {
                name: "RangeError",
                message: error.message(),
            }));
        }
    };
    write_u64_at(&mut caller, &memory, result_ptr, nanoseconds);
    Ok(ERRNO_SUCCESS)
}

/// `wasi_snapshot_preview1.random_get`：确定性 PRNG 或宿主熵，按 4 字节一组小端写。
///
/// TS: `deterministicWasi(clock).random_get` 与 `createWasiShim` 的同名函数。
fn random_get_import(mut caller: Caller<'_, VmState>, buf_ptr: i32, buf_len: i32) -> i32 {
    let Some(memory) = host_memory(&mut caller) else {
        return ERRNO_BADF;
    };
    let Some(range) = random_buffer_range(buf_ptr, buf_len, memory.data_size(&caller)) else {
        return ERRNO_FAULT;
    };
    let (data, state) = memory.data_and_store_mut(&mut caller);
    let bytes = &mut data[range];
    if let Some(random) = state.random.as_mut() {
        // 每 4 字节取一个 u32，按小端铺开；最后一组按剩余长度截断。字节序是确定性的
        // 一部分：同样的种子必须给 QuickJS 同样的字节流。
        fill_random(bytes, random);
    } else {
        os_random(bytes);
    }
    ERRNO_SUCCESS
}

fn random_buffer_range(ptr: i32, len: i32, memory_size: usize) -> Option<Range<usize>> {
    let start = usize::try_from(ptr).ok()?;
    let end = start.checked_add(usize::try_from(len).ok()?)?;
    (end <= memory_size).then_some(start..end)
}

/// 宿主随机源：unix 读 `/dev/urandom`，其余平台用时钟 + 计数器的 PRNG。
///
/// TS 用 `crypto.getRandomValues`（见 `createWasiShim` 的 `random_get`）。这里没有
/// 密码学要求：`random_get` 只服务于 WASI libc 的初始化与 QuickJS 的内部种子（
/// `Math.random()` 真正的种子来自时钟，见 `clock_time_get`）。
#[cfg(unix)]
fn os_random(bytes: &mut [u8]) {
    use std::io::Read;
    if let Ok(mut file) = std::fs::File::open("/dev/urandom")
        && file.read_exact(bytes).is_ok()
    {
        return;
    }
    fallback_random(bytes);
}

/// 没有 `/dev/urandom` 时的退化实现（时钟 + 进程内计数）。
#[cfg(not(unix))]
fn os_random(bytes: &mut [u8]) {
    fallback_random(bytes);
}

/// 时钟与计数器混出的伪随机字节（**不是**密码学安全的，只用来让 VM 拿到变化的字节）。
fn fallback_random(bytes: &mut [u8]) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    let tick = COUNTER.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
    let mut random = Prng::new((nanos ^ tick) as u32);
    fill_random(bytes, &mut random);
}

fn fill_random(bytes: &mut [u8], random: &mut Prng) {
    for slot in bytes.chunks_mut(4) {
        let value = random.next_u32().to_le_bytes();
        slot.copy_from_slice(&value[..slot.len()]);
    }
}

/// `wasi_snapshot_preview1.fd_write`：丢弃引擎诊断输出，但如实回报写入字节数。
///
/// TS: `discardOutput(memory).fd_write`（**不检查 fd**：它盖住了 WASI 内建的 BADF 分支）。
fn fd_write_import(
    mut caller: Caller<'_, VmState>,
    _fd: i32,
    iovs_ptr: i32,
    iovs_len: i32,
    nwritten_ptr: i32,
) -> i32 {
    let Some(memory) = host_memory(&mut caller) else {
        return ERRNO_BADF;
    };
    let mut written = 0u32;
    // iovec 是每 8 字节的 `(ptr: u32, len: u32)`；输出直接丢弃，所以只累加 len、不读 ptr，
    // 也不检查 fd。
    for index in 0..iovs_len.max(0) {
        let offset = iovs_ptr.wrapping_add(index.wrapping_mul(8)).wrapping_add(4);
        let len = read_u32_at(&mut caller, &memory, offset);
        written = written.wrapping_add(len);
    }
    write_u32_at(&mut caller, &memory, nwritten_ptr, written);
    ERRNO_SUCCESS
}

/// `wasi_snapshot_preview1.fd_close`：TS 的桩返回 `ERRNO_NOSYS`。
fn fd_close_import(_caller: Caller<'_, VmState>, _fd: i32) -> i32 {
    ERRNO_NOSYS
}

/// `wasi_snapshot_preview1.fd_fdstat_get`：fd 1/2 是字符设备，其余 `ERRNO_BADF`。
fn fd_fdstat_get_import(mut caller: Caller<'_, VmState>, fd: i32, stat_ptr: i32) -> i32 {
    let Some(memory) = host_memory(&mut caller) else {
        return ERRNO_BADF;
    };
    if fd != 1 && fd != 2 {
        return ERRNO_BADF;
    }
    let base = wasm_addr(stat_ptr);
    // wasi_snapshot_preview1 的 fdstat 布局：0 是 filetype(u8)，2 是 fs_flags(u16)，
    // 8 / 16 是 rights_base / rights_inheriting(u64)；其余字节保持 wasm 内存原样。
    let _ = memory.write(&mut caller, base, &[FILETYPE_CHARACTER_DEVICE]);
    let _ = memory.write(&mut caller, base.saturating_add(2), &0u16.to_le_bytes());
    let _ = memory.write(&mut caller, base.saturating_add(8), &0u64.to_le_bytes());
    let _ = memory.write(&mut caller, base.saturating_add(16), &0u64.to_le_bytes());
    ERRNO_SUCCESS
}

/// `wasi_snapshot_preview1.fd_seek`：TS 的桩返回 `ERRNO_NOSYS`。
fn fd_seek_import(
    _caller: Caller<'_, VmState>,
    _fd: i32,
    _offset: i64,
    _whence: i32,
    _result_ptr: i32,
) -> i32 {
    ERRNO_NOSYS
}

/// 把 12 个 import 装进 linker。
///
/// TS: `QuickJS.instantiate` 的 `WebAssembly.instantiate(module, { env, wasi_snapshot_preview1 })`
/// 与 `createWasiShim`。
pub(super) fn install_imports(linker: &mut Linker<VmState>) -> Result<(), StartVmError> {
    let wrap_error = start_error;
    linker
        .func_wrap("env", "host_call", host_call_import)
        .map_err(wrap_error)?;
    linker
        .func_wrap("env", "host_interrupt", host_interrupt_import)
        .map_err(wrap_error)?;
    linker
        .func_wrap(
            "env",
            "host_promise_rejection",
            host_promise_rejection_import,
        )
        .map_err(wrap_error)?;
    linker
        .func_wrap("env", "host_module_normalize", host_module_normalize_import)
        .map_err(wrap_error)?;
    linker
        .func_wrap("env", "host_module_load", host_module_load_import)
        .map_err(wrap_error)?;
    linker
        .func_wrap(
            "env",
            "host_get_timezone_offset",
            host_get_timezone_offset_import,
        )
        .map_err(wrap_error)?;
    linker
        .func_wrap(
            "wasi_snapshot_preview1",
            "clock_time_get",
            clock_time_get_import,
        )
        .map_err(wrap_error)?;
    linker
        .func_wrap("wasi_snapshot_preview1", "fd_close", fd_close_import)
        .map_err(wrap_error)?;
    linker
        .func_wrap(
            "wasi_snapshot_preview1",
            "fd_fdstat_get",
            fd_fdstat_get_import,
        )
        .map_err(wrap_error)?;
    linker
        .func_wrap("wasi_snapshot_preview1", "fd_seek", fd_seek_import)
        .map_err(wrap_error)?;
    linker
        .func_wrap("wasi_snapshot_preview1", "fd_write", fd_write_import)
        .map_err(wrap_error)?;
    linker
        .func_wrap("wasi_snapshot_preview1", "random_get", random_get_import)
        .map_err(wrap_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::random_buffer_range;

    #[test]
    fn random_buffer_range_stays_within_guest_memory() {
        assert_eq!(random_buffer_range(8, 4, 12), Some(8..12));
        assert_eq!(random_buffer_range(12, 0, 12), Some(12..12));
        assert_eq!(random_buffer_range(-1, 0, 12), None);
        assert_eq!(random_buffer_range(0, -1, 12), None);
        assert_eq!(random_buffer_range(13, 0, 12), None);
        assert_eq!(random_buffer_range(8, 5, 12), None);
        assert_eq!(random_buffer_range(0, i32::MAX, 12), None);
    }
}
