//! Product analytics are separate from tracing and the legacy install ping.
//! Consent is global, optional and checked again for each append and shipment.
mod queue;
mod session;
use kiana_session::AgentSession;

use std::io::{self, IsTerminal};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::Output;
use kiana_config::settings::{FingerprintExpectation, SettingsManager, SettingsScope};
use kiana_core::config::{get_agent_dir, is_offline_mode_nonempty, parse_bool_str};
use kiana_telemetry::product_events::{
    Command, FrameId, MAX_STACK, ProductEvent as Event, valid_build_id,
};

const KEY: &str = "telemetry.product";
const USAGE: &str = "kiana telemetry show | clear\nkiana config set telemetry.product true|false";
/// 正式版由发布流水线用 `KIANA_BUILD_ID` 编译期注入，和 Release 附件里的符号包一一对应。
const BUILD_ID: Option<&str> = match option_env!("KIANA_BUILD_ID") {
    Some(value) if !value.is_empty() => Some(value),
    _ => None,
};
static CRASH_REPORTING: AtomicBool = AtomicBool::new(false);

pub(crate) async fn start(session: &AgentSession, legacy: bool) -> session::Observer {
    let settings = session.settings_manager();
    let dir = settings.agent_dir();
    if legacy && queue::consent(&dir) != Some(false) {
        crate::install_telemetry::report_install(&dir, &settings, kiana_core::config::VERSION)
            .await;
    }
    session::observe(session)
}

fn blocked() -> bool {
    is_offline_mode_nonempty()
        || std::env::var_os("KIANA_TELEMETRY")
            .is_some_and(|s| s.to_str().and_then(parse_bool_str) != Some(true))
        || std::env::var("OTEL_SDK_DISABLED")
            .ok()
            .as_deref()
            .and_then(parse_bool_str)
            == Some(true)
}

fn write_choice(manager: &SettingsManager, enabled: bool, ask: bool) -> Result<(), String> {
    let expectation = if ask {
        // get_key_info returns no fingerprint when this key is missing, even
        // if the file already contains other settings.
        let fingerprint = manager
            .fingerprint_of_file(SettingsScope::Global)
            .map_err(|_| "无法检查用户设置。".to_string())?;
        let current = manager.get_key_info(KEY, Some(SettingsScope::Global));
        if current.value.is_some() {
            return Ok(());
        }
        fingerprint
            .map(FingerprintExpectation::Sha256)
            .unwrap_or(FingerprintExpectation::Absent)
    } else {
        FingerprintExpectation::Any
    };
    manager
        .set_value(SettingsScope::Global, KEY, enabled.into(), &expectation)
        .map_err(|_| "无法保存使用数据偏好，请检查用户设置文件。".to_owned())?;
    if queue::consent(&manager.agent_dir()) != Some(enabled) {
        return Err("用户设置已变动，请检查 telemetry.product。".into());
    }
    if enabled {
        queue::record(&manager.agent_dir(), Vec::new());
    }
    Ok(())
}

fn user_settings(dir: &Path) -> SettingsManager {
    SettingsManager::create(".", &dir.to_string_lossy())
}

pub(crate) async fn after_login(output: &Output) {
    let dir = get_agent_dir();
    if blocked()
        || !io::stdin().is_terminal()
        || !io::stderr().is_terminal()
        || queue::consent(&dir).is_some()
    {
        return;
    }
    output.write_stderr(
        "是否发送匿名使用数据？仅发送功能计数、耗时和错误类别等，不含对话和路径。[y/N] ",
    );
    output.flush().await;
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer).is_ok_and(|n| n > 0) {
        let yes = matches!(
            answer.trim().to_ascii_lowercase().as_str(),
            "y" | "yes" | "是"
        );
        if let Err(message) = write_choice(&user_settings(&dir), yes, true) {
            output.write_line_stderr(&message);
        }
    }
}

/// Local inspection and deletion never start a session, append events or send.
pub(crate) fn cli(args: &[String], temporary: bool, output: &Output) -> Option<i32> {
    let mut words = args.iter().map(String::as_str);
    let action = match words.next()? {
        "telemetry" => words.next().unwrap_or("help"),
        "config" if words.next() == Some("set") && words.next() == Some(KEY) => "set",
        _ => return None,
    };
    let dir = get_agent_dir();
    let result = match (action, words.next(), words.next()) {
        ("help" | "--help" | "-h", None, None) => Ok(USAGE.into()),
        _ if temporary => Err("临时会话不访问产品遥测设置和队列。".into()),
        ("show", None, None) => queue::show(&dir)
            .map_err(|_| "无法读取队列，请检查文件或运行 kiana telemetry clear。".into()),
        ("clear", None, None) => queue::clear(&dir)
            .map(|_| "已清空产品遥测队列。".into())
            .map_err(|_| "无法清空队列。".into()),
        ("set", Some(value @ ("true" | "false")), None) => {
            write_choice(&user_settings(&dir), value == "true", false)
                .map(|_| format!("{KEY} = {value}"))
        }
        _ => Err(USAGE.to_owned()),
    };
    Some(match result {
        Ok(text) => {
            output.write_line_stdout(&text);
            0
        }
        Err(message) => {
            output.write_line_stderr(&message);
            1
        }
    })
}

pub(crate) fn preference(manager: &SettingsManager) -> bool {
    !manager.load_policy().skip_user_project_local
        && queue::consent(&manager.agent_dir()) == Some(true)
}

pub(crate) fn settings(manager: &SettingsManager, args: &str) -> Result<String, String> {
    if manager.load_policy().skip_user_project_local || manager.load_policy().read_only {
        return Err("临时会话不访问产品遥测设置和队列。".into());
    }
    let mut words = args.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (None, None, None) | (Some(KEY), None, None) => {}
        (Some(KEY), Some(value @ ("true" | "false")), None) => {
            write_choice(manager, value == "true", false)?
        }
        _ => return Err("用法 /settings telemetry.product true|false".into()),
    }
    let choice = match queue::consent(&manager.agent_dir()) {
        Some(true) if blocked() => "已开启，本次由环境或离线模式停用",
        Some(true) => "已开启",
        Some(false) => "已关闭",
        None => "默认关闭",
    };
    Ok(format!(
        "匿名使用数据  ·  {choice}\n/settings telemetry.product true 开启，false 关闭\n在终端运行 kiana telemetry show 查看队列，clear 清空。"
    ))
}

pub(crate) fn slash(manager: &SettingsManager, name: &str) {
    if manager.load_policy().read_only || manager.load_policy().skip_user_project_local {
        return;
    }
    let dir = manager.agent_dir();
    let command = match name.trim_start_matches('/') {
        "settings" => return, // Changing a preference must not itself record an event.
        "help" => Command::Help,
        "login" | "logout" => Command::Auth,
        "model" | "effort" => Command::Model,
        "work" | "team" | "tasks" => Command::Work,
        "new" | "resume" | "fork" | "compact" => Command::Session,
        "tools" | "skills" | "mcp" => Command::Tool,
        _ => Command::Other,
    };
    queue::record(&dir, vec![Event::Command { command, count: 1 }]);
}

pub(crate) fn allow_crash_recording(enabled: bool) {
    CRASH_REPORTING.store(enabled, Ordering::Relaxed);
}

pub(crate) fn crash() {
    if !CRASH_REPORTING.load(Ordering::Relaxed) {
        return;
    }
    let dir = get_agent_dir();
    if queue::permitted(&dir) {
        queue::record(&dir, vec![crash_event(BUILD_ID, captured_frames())]);
    }
}

fn crash_event(build_id: Option<&str>, stack: Vec<FrameId>) -> Event {
    Event::Crash {
        stack,
        build_id: build_id.filter(|id| valid_build_id(id)).map(str::to_owned),
    }
}

/// 只保留主模块里的帧，并把运行时地址换算成相对主模块加载基址的偏移。
fn frame_from_address(address: usize, module_base: usize, main_base: usize) -> Option<FrameId> {
    if module_base == 0 || module_base != main_base || address < module_base {
        return None;
    }
    Some(FrameId::from_offset((address - module_base) as u64))
}

#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos"))]
fn captured_frames() -> Vec<FrameId> {
    let mut addresses = [std::ptr::null_mut::<libc::c_void>(); MAX_STACK];
    // SAFETY: backtrace 只写入我们提供的、长度正确的数组。
    let count = unsafe { libc::backtrace(addresses.as_mut_ptr(), addresses.len() as i32) };
    if count <= 0 {
        return Vec::new();
    }
    let anchor = captured_frames as *const () as *const libc::c_void;
    let Some(main_base) = module_base(anchor) else {
        return Vec::new();
    };
    addresses[..count as usize]
        .iter()
        .filter_map(|&address| {
            let base = module_base(address.cast_const())?;
            frame_from_address(address as usize, base, main_base)
        })
        .take(MAX_STACK)
        .collect()
}

#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos"))]
fn module_base(address: *const libc::c_void) -> Option<usize> {
    // SAFETY: 这些平台的 Dl_info 字段都是裸指针，全零表示空指针。
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    // SAFETY: address 是本进程里的一个地址，dladdr 只读它并填写 info。
    let found = unsafe { libc::dladdr(address, &mut info) };
    if found == 0 || info.dli_fbase.is_null() {
        return None;
    }
    Some(info.dli_fbase as usize)
}

#[cfg(windows)]
fn captured_frames() -> Vec<FrameId> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlCaptureStackBackTrace(
            frames_to_skip: u32,
            frames_to_capture: u32,
            back_trace: *mut *mut std::ffi::c_void,
            back_trace_hash: *mut u32,
        ) -> u16;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut std::ffi::c_void;
        fn GetModuleHandleExW(
            flags: u32,
            address: *const u16,
            module: *mut *mut std::ffi::c_void,
        ) -> i32;
    }

    const FROM_ADDRESS: u32 = 0x0000_0004;
    const UNCHANGED_REFCOUNT: u32 = 0x0000_0002;

    let mut addresses = [std::ptr::null_mut::<std::ffi::c_void>(); MAX_STACK];
    // SAFETY: RtlCaptureStackBackTrace 只写入我们提供的、长度正确的数组。
    let count = unsafe {
        RtlCaptureStackBackTrace(
            0,
            MAX_STACK as u32,
            addresses.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    // SAFETY: 传 null 取主模块句柄，不触碰任何指针。
    let main_base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    if main_base == 0 {
        return Vec::new();
    }
    addresses[..count as usize]
        .iter()
        .filter_map(|&address| {
            let mut module = std::ptr::null_mut();
            // SAFETY: address 是本进程里的一个地址，GetModuleHandleExW 按它查所属模块。
            let ok = unsafe {
                GetModuleHandleExW(
                    FROM_ADDRESS | UNCHANGED_REFCOUNT,
                    address as *const u16,
                    &mut module,
                )
            };
            if ok == 0 || module as usize != main_base {
                return None;
            }
            frame_from_address(address as usize, main_base, main_base)
        })
        .take(MAX_STACK)
        .collect()
}

#[cfg(not(any(
    all(target_os = "linux", target_env = "gnu"),
    target_os = "macos",
    windows
)))]
fn captured_frames() -> Vec<FrameId> {
    Vec::new()
}

pub(crate) async fn flush() {
    queue::flush(&get_agent_dir()).await;
}

#[cfg(test)]
mod tests;
