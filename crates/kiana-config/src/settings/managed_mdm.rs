//! 平台托管策略探测与有界子进程读取。

use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

pub const MACOS_MDM_DOMAIN: &str = "com.kiana.agent";
pub const WINDOWS_MDM_REGISTRY_KEY: &str = r"HKLM\SOFTWARE\Policies\Kiana";
pub const WINDOWS_USER_MDM_REGISTRY_KEY: &str = r"HKCU\SOFTWARE\Policies\Kiana";
pub const MDM_PROBE_TIMEOUT_MS: u64 = 5000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdmSourceKind {
    MacPlist(PathBuf),
    WindowsHklm,
    WindowsHkcu,
}

impl MdmSourceKind {
    pub(super) fn path(&self) -> PathBuf {
        match self {
            Self::MacPlist(path) => path.clone(),
            Self::WindowsHklm => WINDOWS_MDM_REGISTRY_KEY.into(),
            Self::WindowsHkcu => WINDOWS_USER_MDM_REGISTRY_KEY.into(),
        }
    }
}

pub enum MdmProbe {
    Json(String),
    Command(Command),
}

/// 提供平台探测顺序及探测输入。实现应立即返回，将阻塞探测交给 `MdmProbe::Command`。
pub trait MdmPolicyReader: Send + Sync {
    fn primary_sources(&self) -> Vec<MdmSourceKind>;
    fn discover_primary_sources(&self) -> io::Result<Vec<MdmSourceKind>> {
        Ok(self.primary_sources())
    }
    fn fallback_source(&self) -> Option<MdmSourceKind> {
        None
    }
    fn probe(&self, source: &MdmSourceKind) -> io::Result<Option<MdmProbe>>;
    fn timeout(&self) -> Duration {
        Duration::from_millis(MDM_PROBE_TIMEOUT_MS)
    }
}

#[derive(Debug, Default)]
pub struct PlatformMdmPolicyReader;

impl MdmPolicyReader for PlatformMdmPolicyReader {
    fn primary_sources(&self) -> Vec<MdmSourceKind> {
        self.discover_primary_sources().unwrap_or_default()
    }

    #[cfg_attr(
        target_os = "macos",
        expect(
            clippy::disallowed_methods,
            reason = "探测 MDM 来源需保留 /usr/bin/id 固定路径与输出解析"
        )
    )]
    fn discover_primary_sources(&self) -> io::Result<Vec<MdmSourceKind>> {
        #[cfg(target_os = "macos")]
        {
            let directory = std::path::Path::new("/Library/Managed Preferences");
            let file = format!("{MACOS_MDM_DOMAIN}.plist");
            // 账户名由系统工具读取，避免把进程环境里的名字作为策略路径。
            let (status, name) =
                run_command(Command::new("/usr/bin/id").arg("-un"), self.timeout())?;
            let name = name.trim();
            if !status.success()
                || name.is_empty()
                || name.contains('/')
                || matches!(name, "." | "..")
            {
                return Err(io::Error::other(
                    "could not determine the macOS managed preferences account",
                ));
            }
            Ok(vec![
                MdmSourceKind::MacPlist(directory.join(name).join(&file)),
                MdmSourceKind::MacPlist(directory.join(&file)),
            ])
        }
        #[cfg(target_os = "windows")]
        {
            Ok(vec![MdmSourceKind::WindowsHklm])
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        Ok(Vec::new())
    }

    fn fallback_source(&self) -> Option<MdmSourceKind> {
        cfg!(target_os = "windows").then_some(MdmSourceKind::WindowsHkcu)
    }

    #[cfg_attr(
        target_os = "macos",
        expect(
            clippy::disallowed_methods,
            reason = "探测 MDM 配置需保留 /usr/bin/plutil 固定路径与输出解析"
        )
    )]
    fn probe(&self, _source: &MdmSourceKind) -> io::Result<Option<MdmProbe>> {
        #[cfg(target_os = "macos")]
        if let MdmSourceKind::MacPlist(path) = _source {
            match std::fs::symlink_metadata(path) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => {
                    return Err(io::Error::other(
                        "expected a regular managed preferences file",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            }
            let mut command = Command::new("/usr/bin/plutil");
            command
                .args(["-convert", "json", "-o", "-", "--"])
                .arg(path);
            return Ok(Some(MdmProbe::Command(command)));
        }
        #[cfg(target_os = "windows")]
        if matches!(
            _source,
            MdmSourceKind::WindowsHklm | MdmSourceKind::WindowsHkcu
        ) {
            return read_windows_registry(_source).map(|policy| policy.map(MdmProbe::Json));
        }
        Ok(None)
    }
}

#[cfg(target_os = "windows")]
fn read_windows_registry(source: &MdmSourceKind) -> io::Result<Option<String>> {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
        RRF_SUBKEY_WOW6464KEY, RegGetValueW,
    };

    let hive = match source {
        MdmSourceKind::WindowsHklm => HKEY_LOCAL_MACHINE,
        MdmSourceKind::WindowsHkcu => HKEY_CURRENT_USER,
        MdmSourceKind::MacPlist(_) => return Ok(None),
    };
    let subkey: Vec<_> = r"SOFTWARE\Policies\Kiana"
        .encode_utf16()
        .chain([0])
        .collect();
    let name: Vec<_> = "Settings".encode_utf16().chain([0]).collect();
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY;
    let read_value = |data: *mut c_void, size: &mut u32| {
        // SAFETY: names are NUL-terminated and data is null or writable for *size bytes.
        unsafe {
            RegGetValueW(
                hive,
                subkey.as_ptr(),
                name.as_ptr(),
                flags,
                null_mut(),
                data,
                size,
            )
        }
    };
    let mut size = 0;
    match read_value(null_mut(), &mut size) {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
        ERROR_SUCCESS => {}
        code => return Err(io::Error::from_raw_os_error(code as i32)),
    }
    if size == 0 || size > 1024 * 1024 || !size.is_multiple_of(2) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid MDM registry value size",
        ));
    }
    let mut data = vec![0_u16; size as usize / 2 + 1];
    size += 2;
    let code = read_value(data.as_mut_ptr().cast(), &mut size);
    if code != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    let value = data
        .get(..size as usize / 2)
        .and_then(|value| value.strip_suffix(&[0]))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid MDM registry string terminator",
            )
        })?;
    String::from_utf16(value)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(super) fn read_payload(
    reader: &dyn MdmPolicyReader,
    source: &MdmSourceKind,
    deadline: std::time::Instant,
) -> io::Result<Option<String>> {
    if std::time::Instant::now() >= deadline {
        return Err(timeout_error());
    }
    let probe = reader.probe(source)?;
    if std::time::Instant::now() >= deadline {
        return Err(timeout_error());
    }
    match probe {
        None => Ok(None),
        Some(MdmProbe::Json(json)) => Ok(Some(json)),
        Some(MdmProbe::Command(mut command)) => {
            let (status, output) = run_command(
                &mut command,
                deadline.saturating_duration_since(std::time::Instant::now()),
            )?;
            let registry = matches!(
                source,
                MdmSourceKind::WindowsHklm | MdmSourceKind::WindowsHkcu
            );
            if !status.success() {
                return Err(io::Error::other(format!(
                    "MDM command failed with {status}"
                )));
            }
            if registry {
                return parse_reg_query(&output).map(|value| Some(value.to_owned()));
            }
            Ok(Some(output))
        }
    }
}

fn parse_reg_query(output: &str) -> io::Result<&str> {
    for line in output.lines() {
        let line = line.trim_start();
        let mut fields = line.splitn(2, char::is_whitespace);
        if !fields
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("Settings"))
        {
            continue;
        }
        let rest = fields.next().unwrap_or_default().trim_start();
        let (kind, value) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if kind.eq_ignore_ascii_case("REG_SZ") || kind.eq_ignore_ascii_case("REG_EXPAND_SZ") {
            return Ok(value.trim());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "registry response has no supported Settings value",
    ))
}

fn timeout_error() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "MDM probe exceeded its deadline")
}

fn run_command(
    command: &mut Command,
    timeout: Duration,
) -> io::Result<(std::process::ExitStatus, String)> {
    use std::io::{Read, Seek};
    use std::process::Stdio;
    use std::time::Instant;

    const MAX_OUTPUT_BYTES: u64 = 1024 * 1024;
    if timeout.is_zero() {
        return Err(timeout_error());
    }
    let deadline = Instant::now() + timeout;
    // 临时文件避免子进程填满管道，或后代进程持有管道导致等待无法结束。
    let mut output = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(Stdio::null())
        .spawn()?;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let result = if remaining.is_zero() {
            Err(timeout_error())
        } else {
            child.try_wait()
        };
        match result {
            Ok(Some(status)) => {
                output.rewind()?;
                let mut text = String::new();
                output
                    .take(MAX_OUTPUT_BYTES + 1)
                    .read_to_string(&mut text)?;
                if text.len() as u64 > MAX_OUTPUT_BYTES {
                    return Err(io::Error::other("MDM response exceeds 1 MiB"));
                }
                return Ok((status, text));
            }
            Ok(None) => std::thread::sleep(remaining.min(Duration::from_millis(5))),
            Err(error) => {
                let _ = child.kill();
                child.wait()?;
                return Err(error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_reg_query;

    #[test]
    fn parse_reg_query_stdout() {
        for value_type in ["REG_SZ", "reg_expand_sz"] {
            let output = format!(
                "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Policies\\Kiana\r\n    sEtTiNgS    {value_type}    {{\"theme\":\"dark\"}}   \r\n"
            );
            assert_eq!(parse_reg_query(&output).unwrap(), r#"{"theme":"dark"}"#);
        }
        assert!(parse_reg_query("    Settings    REG_DWORD    0").is_err());
        assert!(parse_reg_query("    Other    REG_SZ    {}").is_err());
    }
}
