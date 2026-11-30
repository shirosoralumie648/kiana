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
        #[cfg(target_os = "macos")]
        {
            let directory = std::path::Path::new("/Library/Managed Preferences");
            let file = format!("{MACOS_MDM_DOMAIN}.plist");
            // 账户名由系统工具读取，避免把进程环境里的名字作为策略路径。
            let user = run_command(Command::new("/usr/bin/id").arg("-un"), self.timeout())
                .ok()
                .filter(|(status, _)| status.success())
                .map(|(_, name)| name.trim().to_owned())
                .filter(|name| {
                    !name.is_empty() && !name.contains('/') && name != "." && name != ".."
                });
            user.into_iter()
                .map(|name| MdmSourceKind::MacPlist(directory.join(name).join(&file)))
                .chain(std::iter::once(MdmSourceKind::MacPlist(
                    directory.join(&file),
                )))
                .collect()
        }
        #[cfg(target_os = "windows")]
        {
            vec![MdmSourceKind::WindowsHklm]
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        Vec::new()
    }

    fn fallback_source(&self) -> Option<MdmSourceKind> {
        cfg!(target_os = "windows").then_some(MdmSourceKind::WindowsHkcu)
    }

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
            let mut command = Command::new(windows_registry_executable()?);
            command
                .arg("query")
                .arg(_source.path())
                .args(["/v", "Settings"]);
            return Ok(Some(MdmProbe::Command(command)));
        }
        Ok(None)
    }
}

#[cfg(target_os = "windows")]
fn windows_registry_executable() -> io::Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, length: u32) -> u32;
    }

    let mut buffer = [0u16; 32768];
    // 从系统 API 获取目录，避免从调用进程的环境选择要执行的程序。
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    let directory = buffer
        .get(..length as usize)
        .ok_or_else(|| io::Error::other("Windows system directory is too long"))?;
    Ok(PathBuf::from(OsString::from_wide(directory)).join("reg.exe"))
}

pub(super) fn read_payload(
    reader: &dyn MdmPolicyReader,
    source: &MdmSourceKind,
    deadline: std::time::Instant,
) -> io::Result<Option<String>> {
    if std::time::Instant::now() >= deadline {
        return Err(timeout_error());
    }
    match reader.probe(source)? {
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
            if registry && status.code() == Some(1) {
                return Ok(None);
            }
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
