use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_WOW64_64KEY, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW,
    RegOpenKeyExW,
};
use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetVersion(version_info: *mut OSVERSIONINFOW) -> i32;
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 调用 `RtlGetVersion` 填充版本结构体。
///
/// 调用前必须先写入 `dwOSVersionInfoSize`（由该 API 校验结构体版本）；返回值被
/// 忽略，函数总是返回结构体当前内容（失败时不会额外报错，调用方看到的是未写入的值）。
fn os_version_info() -> OSVERSIONINFOW {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..OSVERSIONINFOW::default()
    };
    // SAFETY: `RtlGetVersion` 只会写入这个按引用传入的结构体；size 字段已初始化。
    let _status = unsafe { RtlGetVersion(&mut info) };
    info
}

/// 从注册表 64 位视图读取 `ProductName`；打开键或读取失败返回 `None`。
///
/// 成功时只取缓冲区里第一个 NUL 之前的 UTF-16 码元；随后按 libuv 的 Windows 11
/// workaround，用 `info` 的 major/build 判断是否需要把 `"Windows 10"` 改成
/// `"Windows 11"`。
fn product_name(info: &OSVERSIONINFOW) -> Option<String> {
    let subkey = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let mut key = std::ptr::null_mut();
    // SAFETY: 字符串以 NUL 结尾且在整个调用期间有效；`key` 是有效的出参。
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE | KEY_WOW64_64KEY,
            &mut key,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let value_name = wide("ProductName");
    let mut buffer = [0u16; 256];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: `key` 已打开；`buffer` 在 `size` 字节范围内有效。
    let status = unsafe {
        RegGetValueW(
            key,
            std::ptr::null(),
            value_name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    // SAFETY: `key` 由上面的 RegOpenKeyExW 打开，此后不再使用。
    unsafe {
        RegCloseKey(key);
    }
    if status != ERROR_SUCCESS {
        return None;
    }
    let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let mut product = String::from_utf16_lossy(&buffer[..length]);
    // libuv 的 Windows 11 workaround：ProductName 仍是 "Windows 10 *"。
    if info.dwMajorVersion == 10 && info.dwBuildNumber >= 22000 && product.starts_with("Windows 10")
    {
        product.replace_range(9..10, "1");
    }
    Some(product)
}

/// `szCSDVersion`（Service Pack 文本）中第一个 NUL 之前的副本；为空时返回 `None`。
fn csd_version(info: &OSVERSIONINFOW) -> Option<String> {
    let length = info
        .szCSDVersion
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szCSDVersion.len());
    if length == 0 {
        None
    } else {
        Some(String::from_utf16_lossy(&info.szCSDVersion[..length]))
    }
}

pub(super) fn os_release() -> String {
    let info = os_version_info();
    format!(
        "{}.{}.{}",
        info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
    )
}

pub(super) fn os_version() -> String {
    let info = os_version_info();
    let mut version = product_name(&info).unwrap_or_default();
    if let Some(csd) = csd_version(&info) {
        if !version.is_empty() {
            version.push(' ');
        }
        version.push_str(&csd);
    }
    version
}
