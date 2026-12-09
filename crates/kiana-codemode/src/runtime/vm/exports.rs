//! 加载并校验 QuickJS Wasm 实例的导出表。
//! 封装求值、调用和属性读取，并沿用原有的 guest 值释放顺序。

use wasmtime::{Extern, Func, Instance, Memory, Store, TypedFunc};

use super::StartVmError;
use super::clock::js_to_uint32;
use super::errors::{Failure, HostFailure, JsException, wasm_failure};
use super::host::{HostApi, VmState, decode_wtf8, wasm_addr};

const JS_EVAL_FLAG_COMPILE_ONLY: i32 = 1 << 5;
use crate::runtime::diagnostics::memory_limit_message;

fn wasm_length(len: usize) -> Result<i32, Failure> {
    i32::try_from(len)
        .map_err(|_| Failure::Host(HostFailure::new("Wasm input length exceeds i32::MAX")))
}

pub(super) fn require_handle(handle: i32, operation: &str) -> Result<i32, Failure> {
    if handle == 0 {
        return Err(Failure::Host(HostFailure::new(format!(
            "{operation} returned a null QuickJS handle"
        ))));
    }
    Ok(handle)
}

// ---- 导出表 ----

/// `QuickJSExports` 里本模块用到的导出（wasm 的 i32 参数在 Rust 侧就是 `i32`）。
pub(super) struct Exports {
    pub(super) memory: Memory,
    pub(super) qjs_get_quickjs_version: TypedFunc<(), i32>,
    qjs_eval: TypedFunc<(i32, i32, i32, i32), i32>,
    qjs_new_string: TypedFunc<(i32, i32), i32>,
    pub(super) qjs_new_number: TypedFunc<f64, i32>,
    pub(super) qjs_get_undefined: TypedFunc<(), i32>,
    pub(super) qjs_get_true: TypedFunc<(), i32>,
    pub(super) qjs_get_false: TypedFunc<(), i32>,
    qjs_get_float64: TypedFunc<i32, f64>,
    qjs_get_string_len: TypedFunc<(i32, i32), i32>,
    qjs_get_value_ptr: TypedFunc<i32, i32>,
    qjs_free_cstring: TypedFunc<i32, ()>,
    qjs_is_exception: TypedFunc<i32, i32>,
    qjs_is_undefined: TypedFunc<i32, i32>,
    qjs_get_bool: TypedFunc<i32, i32>,
    pub(super) qjs_is_proxy: TypedFunc<i32, i32>,
    qjs_get_prop_string: TypedFunc<(i32, i32), i32>,
    qjs_set_prop_string: TypedFunc<(i32, i32, i32), i32>,
    qjs_call: TypedFunc<(i32, i32, i32, i32), i32>,
    pub(super) qjs_new_host_function: TypedFunc<(i32, i32, i32), i32>,
    pub(super) qjs_is_job_pending: TypedFunc<(), i32>,
    pub(super) qjs_execute_pending_job: TypedFunc<(), i32>,
    qjs_get_exception: TypedFunc<(), i32>,
    qjs_new_error: TypedFunc<(), i32>,
    qjs_throw: TypedFunc<i32, i32>,
    pub(super) qjs_set_memory_limit: TypedFunc<i32, ()>,
    pub(super) qjs_set_max_stack_size: TypedFunc<i32, ()>,
    pub(super) qjs_set_interrupt_handler: TypedFunc<i32, ()>,
    pub(super) qjs_set_promise_rejection_handler: TypedFunc<i32, ()>,
    qjs_dup_value: TypedFunc<i32, i32>,
    qjs_free_value: TypedFunc<i32, ()>,
    wasm_malloc: TypedFunc<i32, i32>,
    pub(super) wasm_free: TypedFunc<i32, ()>,
}

impl Exports {
    /// 取并类型检查全部导出；缺一个或签名不符都转成 `StartVmError`。
    ///
    /// 这是「传进来的模块是不是这份 quickjs.wasm」的唯一防线：除了本模块调用的函数，还检查
    /// `memory` 导出与 `__stack_pointer` 全局（后者只用于快照/恢复，这里只确认它存在，
    /// 没有它就不是这份 wasm）。
    pub(super) fn load(
        store: &mut Store<VmState>,
        instance: &Instance,
    ) -> Result<Self, StartVmError> {
        fn missing(name: &str) -> StartVmError {
            StartVmError::new(format!("the QuickJS module does not export `{name}`"))
        }
        fn take(
            store: &mut Store<VmState>,
            instance: &Instance,
            name: &str,
        ) -> Result<Func, StartVmError> {
            match instance.get_export(&mut *store, name) {
                Some(Extern::Func(func)) => Ok(func),
                _ => Err(missing(name)),
            }
        }
        macro_rules! typed {
            ($name:ident, $params:ty, $results:ty) => {
                take(store, instance, stringify!($name))?
                    .typed::<$params, $results>(&*store)
                    .map_err(|error| {
                        StartVmError::new(format!(
                            "the QuickJS module export `{}`: {error}",
                            stringify!($name)
                        ))
                    })?
            };
        }
        let memory = match instance.get_export(&mut *store, "memory") {
            Some(Extern::Memory(memory)) => memory,
            _ => return Err(missing("memory")),
        };
        // `__stack_pointer` 只在快照/恢复时用；这里确认它存在（无它就不是这份 wasm）。
        match instance.get_export(&mut *store, "__stack_pointer") {
            Some(Extern::Global(_)) => {}
            _ => return Err(missing("__stack_pointer")),
        }
        Ok(Exports {
            memory,
            qjs_get_quickjs_version: typed!(qjs_get_quickjs_version, (), i32),
            qjs_eval: typed!(qjs_eval, (i32, i32, i32, i32), i32),
            qjs_new_string: typed!(qjs_new_string, (i32, i32), i32),
            qjs_new_number: typed!(qjs_new_number, f64, i32),
            qjs_get_undefined: typed!(qjs_get_undefined, (), i32),
            qjs_get_true: typed!(qjs_get_true, (), i32),
            qjs_get_false: typed!(qjs_get_false, (), i32),
            qjs_get_float64: typed!(qjs_get_float64, i32, f64),
            qjs_get_string_len: typed!(qjs_get_string_len, (i32, i32), i32),
            qjs_get_value_ptr: typed!(qjs_get_value_ptr, i32, i32),
            qjs_free_cstring: typed!(qjs_free_cstring, i32, ()),
            qjs_is_exception: typed!(qjs_is_exception, i32, i32),
            qjs_is_undefined: typed!(qjs_is_undefined, i32, i32),
            qjs_get_bool: typed!(qjs_get_bool, i32, i32),
            qjs_is_proxy: typed!(qjs_is_proxy, i32, i32),
            qjs_get_prop_string: typed!(qjs_get_prop_string, (i32, i32), i32),
            qjs_set_prop_string: typed!(qjs_set_prop_string, (i32, i32, i32), i32),
            qjs_call: typed!(qjs_call, (i32, i32, i32, i32), i32),
            qjs_new_host_function: typed!(qjs_new_host_function, (i32, i32, i32), i32),
            qjs_is_job_pending: typed!(qjs_is_job_pending, (), i32),
            qjs_execute_pending_job: typed!(qjs_execute_pending_job, (), i32),
            qjs_get_exception: typed!(qjs_get_exception, (), i32),
            qjs_new_error: typed!(qjs_new_error, (), i32),
            qjs_throw: typed!(qjs_throw, i32, i32),
            qjs_set_memory_limit: typed!(qjs_set_memory_limit, i32, ()),
            qjs_set_max_stack_size: typed!(qjs_set_max_stack_size, i32, ()),
            qjs_set_interrupt_handler: typed!(qjs_set_interrupt_handler, i32, ()),
            qjs_set_promise_rejection_handler: typed!(qjs_set_promise_rejection_handler, i32, ()),
            qjs_dup_value: typed!(qjs_dup_value, i32, i32),
            qjs_free_value: typed!(qjs_free_value, i32, ()),
            wasm_malloc: typed!(wasm_malloc, i32, i32),
            wasm_free: typed!(wasm_free, i32, ()),
        })
    }

    /// 宿主回调里可用的克隆（`TypedFunc` 是轻量句柄）。
    pub(super) fn host_api(&self) -> HostApi {
        HostApi {
            qjs_free_value: self.qjs_free_value.clone(),
            qjs_get_value_ptr: self.qjs_get_value_ptr.clone(),
            qjs_dup_value: self.qjs_dup_value.clone(),
            qjs_new_string: self.qjs_new_string.clone(),
            qjs_new_error: self.qjs_new_error.clone(),
            qjs_throw: self.qjs_throw.clone(),
            qjs_set_prop_string: self.qjs_set_prop_string.clone(),
            qjs_get_string_len: self.qjs_get_string_len.clone(),
            qjs_free_cstring: self.qjs_free_cstring.clone(),
            qjs_is_undefined: self.qjs_is_undefined.clone(),
            qjs_get_float64: self.qjs_get_float64.clone(),
            qjs_get_bool: self.qjs_get_bool.clone(),
            wasm_malloc: self.wasm_malloc.clone(),
            wasm_free: self.wasm_free.clone(),
        }
    }

    /// 读一段 NUL 结尾的 C 字符串（版本号、模块名）。
    pub(super) fn read_c_string(&self, store: &mut Store<VmState>, ptr: i32) -> String {
        let mut bytes = Vec::new();
        let mut offset = wasm_addr(ptr);
        loop {
            let mut byte = [0u8; 1];
            if self.memory.read(&mut *store, offset, &mut byte).is_err() {
                break;
            }
            if byte[0] == 0 {
                break;
            }
            bytes.push(byte[0]);
            offset += 1;
        }
        decode_wtf8(&bytes)
    }

    /// `JSValueHandle::toString()`（会话内版本，直接拿 `&mut Store`）。
    pub(super) fn to_string(&self, store: &mut Store<VmState>, ptr: i32) -> String {
        let Ok(len_ptr) = self.wasm_malloc.call(&mut *store, 4) else {
            return String::new();
        };
        if len_ptr == 0 {
            return String::new();
        }
        let cstr = match self.qjs_get_string_len.call(&mut *store, (ptr, len_ptr)) {
            Ok(value) => value,
            Err(_) => {
                let _ = self.wasm_free.call(&mut *store, len_ptr);
                return String::new();
            }
        };
        if cstr == 0 {
            let _ = self.wasm_free.call(&mut *store, len_ptr);
            return "<null>".to_string();
        }
        let mut len_bytes = [0u8; 4];
        let text = self
            .memory
            .read(&*store, wasm_addr(len_ptr), &mut len_bytes)
            .ok()
            .and_then(|()| {
                let start = wasm_addr(cstr);
                let end = start.checked_add(u32::from_le_bytes(len_bytes) as usize)?;
                self.memory.data(&*store).get(start..end)
            })
            .map(decode_wtf8)
            .unwrap_or_default();
        let _ = self.qjs_free_cstring.call(&mut *store, cstr);
        let _ = self.wasm_free.call(&mut *store, len_ptr);
        text
    }

    fn is_undefined(&self, store: &mut Store<VmState>, ptr: i32) -> bool {
        self.qjs_is_undefined
            .call(&mut *store, ptr)
            .map(|value| value != 0)
            .unwrap_or(false)
    }

    pub(super) fn free(&self, store: &mut Store<VmState>, ptr: i32) {
        if ptr != 0 {
            let _ = self.qjs_free_value.call(&mut *store, ptr);
        }
    }

    /// `vm.newString(text)`，将分配失败和 guest 异常交给调用方。
    pub(super) fn new_string(
        &self,
        store: &mut Store<VmState>,
        text: &str,
    ) -> Result<i32, Failure> {
        let len = wasm_length(text.len())?;
        let ptr = self.write_c_string(store, text)?;
        let value = self
            .qjs_new_string
            .call(&mut *store, (ptr, len))
            .map_err(wasm_failure);
        let _ = self.wasm_free.call(&mut *store, ptr);
        let handle = value?;
        if handle == 0 {
            return Err(Failure::Host(HostFailure::new(memory_limit_message(
                store.data().memory_limit_bytes.map(js_to_uint32),
            ))));
        }
        self.check(store, handle)
    }

    /// 把一段文本的 NUL 结尾副本写进 wasm 内存，返回指针（调用方负责 `wasm_free`）。
    pub(super) fn write_c_string(
        &self,
        store: &mut Store<VmState>,
        text: &str,
    ) -> Result<i32, Failure> {
        let ptr = self.allocate(store, text.len().saturating_add(1))?;
        let offset = wasm_addr(ptr);
        let written = self
            .memory
            .write(&mut *store, offset, text.as_bytes())
            .and_then(|()| self.memory.write(&mut *store, offset + text.len(), &[0]));
        if let Err(error) = written {
            let _ = self.wasm_free.call(&mut *store, ptr);
            return Err(Failure::Host(HostFailure::new(format!(
                "failed to write a string to Wasm memory: {error}"
            ))));
        }
        Ok(ptr)
    }

    fn allocate(&self, store: &mut Store<VmState>, len: usize) -> Result<i32, Failure> {
        let ptr = self
            .wasm_malloc
            .call(&mut *store, wasm_length(len)?)
            .map_err(wasm_failure)?;
        if ptr == 0 {
            return Err(Failure::Host(HostFailure::new(memory_limit_message(None))));
        }
        Ok(ptr)
    }

    /// `vm.evalCode(code, filename)`：异常转 `Err(Failure::Js)`。
    pub(super) fn eval(
        &self,
        store: &mut Store<VmState>,
        code: &str,
        filename: &str,
    ) -> Result<i32, Failure> {
        self.eval_with_flags(store, code, filename, 0)
    }

    pub(super) fn validate_syntax(
        &self,
        store: &mut Store<VmState>,
        code: &str,
        filename: &str,
    ) -> Result<(), Failure> {
        let bytecode = self.eval_with_flags(store, code, filename, JS_EVAL_FLAG_COMPILE_ONLY)?;
        self.free(store, bytecode);
        Ok(())
    }

    fn eval_with_flags(
        &self,
        store: &mut Store<VmState>,
        code: &str,
        filename: &str,
        flags: i32,
    ) -> Result<i32, Failure> {
        let len = wasm_length(code.len())?;
        let code_ptr = self.write_c_string(store, code)?;
        let name_ptr = match self.write_c_string(store, filename) {
            Ok(ptr) => ptr,
            Err(error) => {
                let _ = self.wasm_free.call(&mut *store, code_ptr);
                return Err(error);
            }
        };
        let result = self
            .qjs_eval
            .call(&mut *store, (code_ptr, len, name_ptr, flags))
            .map_err(wasm_failure);
        let _ = self.wasm_free.call(&mut *store, code_ptr);
        let _ = self.wasm_free.call(&mut *store, name_ptr);
        self.check(store, require_handle(result?, "qjs_eval")?)
    }

    /// `vm.callFunction(func, this, …args)`：异常转 `Err(Failure::Js)`。
    pub(super) fn call(
        &self,
        store: &mut Store<VmState>,
        func: i32,
        this: i32,
        args: &[i32],
    ) -> Result<i32, Failure> {
        let result = self.raw_call(store, func, this, args)?;
        self.check(store, require_handle(result, "qjs_call")?)
    }

    /// `callFunctionRaw`：不检查异常。
    ///
    /// 失败（trap、宿主抛错、`wasm_malloc` 失败）一律上抛——TS 里 `callFunctionRaw`
    /// 抛出的异常同样不会变成「无异常、返回 null 句柄」。
    fn raw_call(
        &self,
        store: &mut Store<VmState>,
        func: i32,
        this: i32,
        args: &[i32],
    ) -> Result<i32, Failure> {
        let argc = wasm_length(args.len())?;
        let mut argv_ptr = 0i32;
        if argc > 0 {
            let len = args.len().saturating_mul(4);
            let ptr = self.allocate(store, len)?;
            argv_ptr = ptr;
            let mut bytes = Vec::with_capacity(len);
            for arg in args {
                bytes.extend_from_slice(&arg.to_le_bytes());
            }
            if let Err(error) = self.memory.write(&mut *store, wasm_addr(ptr), &bytes) {
                let _ = self.wasm_free.call(&mut *store, ptr);
                return Err(Failure::Host(HostFailure::new(format!(
                    "failed to write arguments to Wasm memory: {error}"
                ))));
            }
        }
        let result = self
            .qjs_call
            .call(&mut *store, (func, this, argc, argv_ptr))
            .map_err(wasm_failure);
        if argv_ptr != 0 {
            let _ = self.wasm_free.call(&mut *store, argv_ptr);
        }
        result
    }

    /// `throwIfException`：异常时取出 `qjs_get_exception()` 并读成 [`JsException`]。
    fn check(&self, store: &mut Store<VmState>, ptr: i32) -> Result<i32, Failure> {
        let is_exception = self
            .qjs_is_exception
            .call(&mut *store, ptr)
            .map_err(wasm_failure)?;
        if is_exception == 0 {
            return Ok(ptr);
        }
        self.free(store, ptr);
        let error = self.take_exception(store)?;
        Err(Failure::Js(error))
    }

    /// Read and release the current QuickJS exception, including a failed job's exception.
    pub(super) fn take_exception(
        &self,
        store: &mut Store<VmState>,
    ) -> Result<JsException, Failure> {
        let handle = self
            .qjs_get_exception
            .call(&mut *store, ())
            .map_err(wasm_failure)?;
        let mut parsed = self.read_exception(store, handle);
        self.free(store, handle);
        if parsed.name == "InternalError" && parsed.message == "out of memory" {
            parsed.message =
                memory_limit_message(store.data().memory_limit_bytes.map(js_to_uint32));
        }
        Ok(parsed)
    }

    /// `new JSException(handle)`：读 `name`/`message`/`stack`。
    ///
    /// 这里已经在错误路径上（QuickJS 已经返回一个异常句柄）：读属性时引擎若再失败，
    /// 按空值降级——`String(undefined)` 一类的兜底与 TS 的 `toString()` 结果一致。
    fn read_exception(&self, store: &mut Store<VmState>, handle: i32) -> JsException {
        let name_handle = self.get_prop(store, handle, "name").unwrap_or(0);
        let name = if name_handle == 0 || self.is_undefined(store, name_handle) {
            "Error".to_string()
        } else {
            self.to_string(store, name_handle)
        };
        self.free(store, name_handle);
        let message_handle = self.get_prop(store, handle, "message").unwrap_or(0);
        let message = if message_handle == 0 || self.is_undefined(store, message_handle) {
            self.to_string(store, handle)
        } else {
            self.to_string(store, message_handle)
        };
        self.free(store, message_handle);
        let stack_handle = self.get_prop(store, handle, "stack").unwrap_or(0);
        let stack = if stack_handle == 0 || self.is_undefined(store, stack_handle) {
            None
        } else {
            Some(self.to_string(store, stack_handle))
        };
        self.free(store, stack_handle);
        JsException {
            name,
            message,
            stack,
        }
    }

    /// `handle.getProp(name)`。
    ///
    /// 分配、内存写入和 wasm 调用错误均交给调用方。
    pub(super) fn get_prop(
        &self,
        store: &mut Store<VmState>,
        object: i32,
        name: &str,
    ) -> Result<i32, Failure> {
        let ptr = self.write_c_string(store, name)?;
        let value = self.qjs_get_prop_string.call(&mut *store, (object, ptr));
        let _ = self.wasm_free.call(&mut *store, ptr);
        require_handle(value.map_err(wasm_failure)?, "qjs_get_prop_string")
    }
}
