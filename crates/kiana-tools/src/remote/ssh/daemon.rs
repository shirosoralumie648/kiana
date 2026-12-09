use std::path::{Path, PathBuf};

use base64::Engine;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::remote::ssh_diagnostics::{
    SshOperation, ssh_cancelled_message, ssh_daemon_binary_message, ssh_daemon_hash_message,
};

use super::platform::normalize_arch;
use super::process::{RunSshOptions, UPLOAD_TIMEOUT_MS, run_ssh};
use super::progress::{SshOperationControl, SshProgressStage};
use super::shell::{powershell, quote_posix, quote_powershell};
use super::{RemotePlatform, RemotePlatformName, SshFailure, SshTarget, js_trim};

/// 本包为远端系统提供的 daemon 二进制。
///
/// 布局沿用 TS 的 npm 包结构：`<root>/bin/kiana-env-<platform>-<arch>/kiana-env[.exe]`。Rust 里
/// 没有 npm 包目录，`<root>` 取当前可执行文件所在目录（见 `package_root`），所以这个路径在开发
/// 环境通常不存在；测试与嵌入方应通过 `binary` 参数显式给出。
///
/// TS: packages/env/src/ssh.ts#packagedDaemon
pub fn packaged_daemon(remote: &RemotePlatform) -> String {
    let name = format!(
        "kiana-env-{}-{}",
        remote.platform.as_str(),
        remote.arch.as_str()
    );
    let root = package_root();
    let binary = if remote.platform == RemotePlatformName::Windows {
        "kiana-env.exe"
    } else {
        "kiana-env"
    };
    root.join("bin")
        .join(name)
        .join(binary)
        .to_string_lossy()
        .into_owned()
}

/// Prefer a packaged daemon, with a same-platform sibling for workspace builds.
pub(super) fn daemon_for_target(remote: &RemotePlatform) -> String {
    let packaged = packaged_daemon(remote);
    if Path::new(&packaged).is_file() || !local_daemon().is_ok_and(|local| local == packaged) {
        return packaged;
    }
    let sibling = package_root().join(format!("kiana-env{}", std::env::consts::EXE_SUFFIX));
    if sibling.is_file() {
        sibling.to_string_lossy().into_owned()
    } else {
        packaged
    }
}

/// npm 包根目录在 Rust 里不存在：用当前可执行文件的目录（生产路径；测试总是显式给出 `binary`）。
///
/// `current_exe()` 失败或没有父目录时退化为 `.`（相对进程当前工作目录）。
fn package_root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 这台机器本身对应的 daemon 二进制（例如本地会话的终端）。
///
/// 把 `std::env::consts::OS`/`ARCH` 翻译成 Node 的 `process.platform`/`process.arch` 拼写后复用
/// [`packaged_daemon`]；不支持的平台/架构分别返回 `No kiana-env daemon for ...` 与
/// `Unsupported remote architecture: ...`。只计算路径，不检查文件是否存在。
///
/// TS: packages/env/src/ssh.ts#localDaemon
pub fn local_daemon() -> Result<String, SshFailure> {
    let os = std::env::consts::OS;
    let platform = match os {
        "windows" => RemotePlatformName::Windows,
        "macos" => RemotePlatformName::Darwin,
        "linux" => RemotePlatformName::Linux,
        "android" => RemotePlatformName::Android,
        other => {
            return Err(SshFailure::Other(format!(
                "No kiana-env daemon for {}",
                node_platform_name(other)
            )));
        }
    };
    let arch = normalize_arch(node_arch_name(std::env::consts::ARCH))?;
    Ok(packaged_daemon(&RemotePlatform {
        platform,
        arch,
        home: String::new(),
        shell: None,
        warnings: Vec::new(),
    }))
}

/// Rust 的 OS 名 → `process.platform` 的拼写（错误消息里用）。
///
/// Node 的 `process.platform` 是 `sunos`（Solaris/illumos）、`darwin`、`win32`，不是 Rust 的
/// `solaris`/`illumos`/`macos`/`windows`。
pub(super) fn node_platform_name(os: &str) -> &str {
    match os {
        "macos" => "darwin",
        "windows" => "win32",
        "solaris" | "illumos" => "sunos",
        other => other,
    }
}

/// Rust 的 `std::env::consts::ARCH` → `process.arch` 的拼写。
///
/// TS 的 `localDaemon` 用 `normalizeArch(process.arch)`，未知架构的错误消息带 Node 的名字
/// （`ia32`、`ppc`、`ppc64`、`loong64`），不是 Rust 的 `x86`/`powerpc*`/`loongarch64`。
pub(super) fn node_arch_name(arch: &str) -> &str {
    match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "powerpc" => "ppc",
        "powerpc64" | "powerpc64le" => "ppc64",
        "loongarch64" => "loong64",
        other => other,
    }
}

/// 同样内容的 daemon 在远端机器上的位置：以 SHA-256 命名，版本不会互相覆盖。
///
/// 只取哈希的前 32 个十六进制字符（与 TS 相同）；`.min(len)` 防止调用方给出更短的字符串时切片
/// panic。Windows 用反斜杠与 `.exe` 后缀。
pub(super) fn daemon_path(remote: &RemotePlatform, sha256: &str) -> String {
    let name = format!("kiana-env-{}", &sha256[..32.min(sha256.len())]);
    if remote.platform == RemotePlatformName::Windows {
        format!("{}\\.kiana\\mobile\\tools\\{name}.exe", remote.home)
    } else {
        format!("{}/.kiana/mobile/tools/{name}", remote.home)
    }
}

/// 远端 POSIX 哈希函数：依次尝试 `sha256sum`、`shasum -a 256`、`openssl dgst -sha256`，
/// 都没有时输出 `none`。校验与上传两条远端脚本都把它拼进去，保证「先校验、再落位」。
const POSIX_HASH: &str = r#"hash() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | cut -d' ' -f1; elif command -v openssl >/dev/null 2>&1; then openssl dgst -sha256 "$1" | sed 's/.*= //'; else echo none; fi; }"#;

/// 远端文件是否是这份内容：`present`、`missing`，或（POSIX 上没有哈希工具）`nohash`。
///
/// Windows 用 PowerShell 的 `Test-Path` + `Get-FileHash`，输出只做 `trim().endsWith("present")`
/// 判断（照搬 TS）。POSIX 用一个远端 `sh -c` 跑 `POSIX_HASH`：先看文件存在且哈希相等，再检查
/// `hash /dev/null` 是否为 `none`；输出取 `trim()` 后的最后一行（空输出得到空串，调用方会按
/// 「不是 present、也不是 nohash」继续部署）。
async fn check_daemon(
    target: &SshTarget,
    remote: &RemotePlatform,
    file: &str,
    sha256: &str,
    control: &SshOperationControl,
) -> Result<String, SshFailure> {
    let options = RunSshOptions {
        control: Some(control),
        operation: SshOperation::CheckDaemon,
        ..RunSshOptions::default()
    };
    if remote.platform == RemotePlatformName::Windows {
        let check = powershell(&format!(
            "$f = {}; if ((Test-Path -LiteralPath $f) -and ((Get-FileHash -Algorithm SHA256 -LiteralPath $f).Hash.ToLower() -eq '{}')) {{ 'present' }} else {{ 'missing' }}",
            quote_powershell(file),
            sha256,
        ));
        // TS: `(await runSsh(…)).trim().endsWith("present")`（JS 的 `trim`）。
        let output = run_ssh(target, &check, options).await?;
        return Ok(if js_trim(&output).ends_with("present") {
            "present".to_owned()
        } else {
            "missing".to_owned()
        });
    }
    let check = format!(
        "{POSIX_HASH}; f={}; if [ -f \"$f\" ] && [ \"$(hash \"$f\")\" = {sha256} ]; then echo present; elif [ \"$(hash /dev/null)\" = none ]; then echo nohash; else echo missing; fi",
        quote_posix(file)
    );
    let output = run_ssh(target, &format!("sh -c {}", quote_posix(&check)), options).await?;
    // TS: `(await runSsh(…)).trim().split("\n").at(-1) ?? "missing"`。
    Ok(js_trim(&output)
        .split('\n')
        .next_back()
        .unwrap_or("missing")
        .to_owned())
}

/// 确保 daemon 在远端机器上、在运行之前用 SHA-256 校验过，并删除其它内容的 daemon。上传写到新的
/// 临时文件，只有哈希匹配才改名到位。返回二进制的远端路径。
///
/// 前置条件：`binary`（缺省为 [`packaged_daemon`]）在本地存在且可读。
///
/// 流程：
/// 1. 本地读整个二进制并算 SHA-256；远端路径由哈希前缀决定（`daemon_path`）。
/// 2. `check_daemon`：`present` 直接返回；`nohash` 拒绝部署（不能验证就不落位）；`missing`
///    继续。
/// 3. Windows：二进制先 base64、按 76 列折行、以 `KIANA-ENV-END` 结束，PowerShell 侧逐行收集
///    到标记、解码、写临时文件、校验哈希、必要时重试 `Move-Item`，最后删除其它
///    `kiana-env-*.exe`。POSIX：远端 `set -e` 脚本用 `cat > $t` 收原始字节，`hash` 校验后
///    `chmod 700`、`mv -f`，再删除其它 `kiana-env-*`。
/// 4. 上传用 `UPLOAD_TIMEOUT_MS`；返回远端路径（不保证远端能执行它）。
///
/// 使用 [`deploy_daemon_with_control`] 可以取消操作并观察部署进度。
///
/// TS: packages/env/src/ssh.ts#deployDaemon
pub async fn deploy_daemon(
    target: &SshTarget,
    remote: &RemotePlatform,
    binary: Option<&str>,
) -> Result<String, SshFailure> {
    deploy_daemon_with_control(target, remote, binary, &SshOperationControl::default()).await
}

/// Verifies and, if needed, uploads the remote daemon with progress and cancellation.
///
/// Upload events count daemon bytes written to the local SSH process. OpenSSH and the
/// remote shell may still be processing those bytes until this function returns successfully.
pub async fn deploy_daemon_with_control(
    target: &SshTarget,
    remote: &RemotePlatform,
    binary: Option<&str>,
    control: &SshOperationControl,
) -> Result<String, SshFailure> {
    control.check_cancelled()?;
    control.emit(SshProgressStage::CheckingDaemon, 0, None);
    let binary = match binary {
        Some(binary) => binary.to_owned(),
        None => packaged_daemon(remote),
    };
    let bytes = tokio::select! {
        biased;
        () = control.cancelled() => return Err(SshFailure::Cancelled {
            message: ssh_cancelled_message(target, SshOperation::CheckDaemon),
        }),
        result = tokio::fs::read(&binary) => result.map_err(|error| {
            let platform = format!("{}-{}", remote.platform.as_str(), remote.arch.as_str());
            SshFailure::Other(ssh_daemon_binary_message(target, &platform, &error))
        })?,
    };
    let sha256 = hex::encode(Sha256::digest(&bytes));
    let file = daemon_path(remote, &sha256);
    let state = check_daemon(target, remote, &file, &sha256, control).await?;
    if state == "present" {
        return Ok(file);
    }
    if state == "nohash" {
        return Err(SshFailure::Other(ssh_daemon_hash_message(target)));
    }

    let windows = remote.platform == RemotePlatformName::Windows;
    let command = if windows {
        windows_upload_command(&file, &sha256)
    } else {
        posix_upload_command(&file, &sha256)
    };
    let upload = DaemonUpload {
        bytes: &bytes,
        windows,
    };
    control.check_cancelled()?;
    control.emit(
        SshProgressStage::UploadingDaemon,
        0,
        Some(bytes.len() as u64),
    );
    run_ssh(
        target,
        &command,
        RunSshOptions {
            upload: Some(upload),
            timeout_ms: Some(UPLOAD_TIMEOUT_MS),
            control: Some(control),
            operation: SshOperation::UploadDaemon,
            ..RunSshOptions::default()
        },
    )
    .await?;
    Ok(file)
}

fn windows_upload_command(file: &str, sha256: &str) -> String {
    let script = [
        "$ErrorActionPreference = 'Stop'".to_owned(),
        format!("$f = {}", quote_powershell(file)),
        "$d = Split-Path -Parent $f".to_owned(),
        "New-Item -ItemType Directory -Force -Path $d | Out-Null".to_owned(),
        "$t = Join-Path $d ('.kiana-env-' + [guid]::NewGuid().ToString() + '.tmp')".to_owned(),
        "$text = New-Object System.Text.StringBuilder".to_owned(),
        "$complete = $false".to_owned(),
        "foreach ($line in $input) { if ($line -eq 'KIANA-ENV-END') { $complete = $true; break }; [void]$text.Append($line) }"
            .to_owned(),
        "if (-not $complete) { throw 'kiana-env upload was interrupted' }".to_owned(),
        "$bytes = [Convert]::FromBase64String($text.ToString())".to_owned(),
        "$out = [IO.File]::Open($t, 'CreateNew', 'Write', 'None'); $out.Write($bytes, 0, $bytes.Length); $out.Close()"
            .to_owned(),
        format!(
            "if ((Get-FileHash -Algorithm SHA256 -LiteralPath $t).Hash.ToLower() -ne '{sha256}') {{ Remove-Item -LiteralPath $t; throw 'kiana-env upload is corrupt' }}"
        ),
        "for ($i = 0; ; $i++) { try { Move-Item -Force -LiteralPath $t -Destination $f; break } catch { if ($i -ge 20) { throw }; Start-Sleep -Milliseconds 250 } }"
            .to_owned(),
        "Get-ChildItem -LiteralPath $d -Filter 'kiana-env-*.exe' | Where-Object { $_.FullName -ne $f } | ForEach-Object { Remove-Item -LiteralPath $_.FullName -ErrorAction SilentlyContinue }"
            .to_owned(),
        "'deployed'".to_owned(),
    ]
    .join("; ");
    powershell(&script)
}

fn posix_upload_command(file: &str, sha256: &str) -> String {
    let upload = [
        "set -e".to_owned(),
        POSIX_HASH.to_owned(),
        format!("f={}", quote_posix(file)),
        "d=$(dirname \"$f\")".to_owned(),
        "mkdir -p \"$d\"".to_owned(),
        "chmod 700 \"$d\"".to_owned(),
        "t=$(mktemp \"$d/.kiana-env.XXXXXX\")".to_owned(),
        "trap 'rm -f \"$t\"' EXIT".to_owned(),
        "trap 'exit 1' HUP INT TERM".to_owned(),
        "cat > \"$t\"".to_owned(),
        format!(
            "if [ \"$(hash \"$t\")\" != {sha256} ]; then echo \"kiana-env upload is corrupt\" >&2; exit 1; fi"
        ),
        "chmod 700 \"$t\"".to_owned(),
        "mv -f \"$t\" \"$f\"".to_owned(),
        // Older daemons; running ones keep their file open until they exit.
        "for old in \"$d\"/kiana-env-*; do [ \"$old\" = \"$f\" ] || rm -f \"$old\"; done".to_owned(),
        "echo deployed".to_owned(),
    ]
    .join("\n");
    format!("sh -c {}", quote_posix(&upload))
}

const UPLOAD_CHUNK_BYTES: usize = 64 * 1024;
const BASE64_LINE_LENGTH: usize = 76;
// Whole base64 lines keep all intermediate chunks unpadded and independently encodable.
const WINDOWS_RAW_LINE_LENGTH: usize = BASE64_LINE_LENGTH / 4 * 3;
const WINDOWS_CHUNK_BYTES: usize =
    UPLOAD_CHUNK_BYTES / WINDOWS_RAW_LINE_LENGTH * WINDOWS_RAW_LINE_LENGTH;
const WINDOWS_UPLOAD_END: &[u8] = b"KIANA-ENV-END\n";

pub(super) struct DaemonUpload<'a> {
    bytes: &'a [u8],
    windows: bool,
}

impl DaemonUpload<'_> {
    pub(super) async fn write(
        self,
        stdin: &mut (impl AsyncWrite + Unpin),
        control: &SshOperationControl,
    ) -> std::io::Result<()> {
        let chunk_size = if self.windows {
            WINDOWS_CHUNK_BYTES
        } else {
            UPLOAD_CHUNK_BYTES
        };
        let total_bytes = Some(self.bytes.len() as u64);
        let mut transferred = 0;
        for chunk in self.bytes.chunks(chunk_size) {
            check_upload_cancellation(control)?;
            if self.windows {
                stdin.write_all(&wrap_base64_lines(chunk)).await?;
            } else {
                stdin.write_all(chunk).await?;
            }
            transferred += chunk.len() as u64;
            control.emit(SshProgressStage::UploadingDaemon, transferred, total_bytes);
        }
        if self.windows {
            check_upload_cancellation(control)?;
            stdin.write_all(WINDOWS_UPLOAD_END).await?;
        }
        Ok(())
    }
}

fn check_upload_cancellation(control: &SshOperationControl) -> std::io::Result<()> {
    control
        .check_cancelled()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::Interrupted, error))
}

fn wrap_base64_lines(bytes: &[u8]) -> Vec<u8> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut wrapped =
        Vec::with_capacity(encoded.len() + encoded.len().div_ceil(BASE64_LINE_LENGTH));
    for line in encoded.as_bytes().chunks(BASE64_LINE_LENGTH) {
        wrapped.extend_from_slice(line);
        wrapped.push(b'\n');
    }
    wrapped
}

#[cfg(test)]
mod tests;
