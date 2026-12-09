use crate::remote::ssh_diagnostics::{
    SshOperation, posix_fallback_evidence, ssh_cancelled_message, ssh_operation_message,
};

use super::process::{RunSshOptions, run_ssh};
use super::progress::{SshOperationControl, SshProgressStage};
use super::shell::powershell;
use super::{SshFailure, SshTarget};

/// 本包提供 daemon 的远端系统。
///
/// TS: packages/env/src/ssh.ts#RemotePlatform
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RemotePlatformName {
    /// Linux。
    Linux,
    /// Android（Termux）。
    Android,
    /// macOS。
    Darwin,
    /// Windows。
    Windows,
}

impl RemotePlatformName {
    /// TS 字面量拼写。
    pub fn as_str(self) -> &'static str {
        match self {
            RemotePlatformName::Linux => "linux",
            RemotePlatformName::Android => "android",
            RemotePlatformName::Darwin => "darwin",
            RemotePlatformName::Windows => "windows",
        }
    }
}

/// 远端架构。
///
/// TS: packages/env/src/ssh.ts#RemotePlatform
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RemoteArch {
    /// x86-64。
    X64,
    /// ARM64。
    Arm64,
}

impl RemoteArch {
    /// TS 字面量拼写。
    pub fn as_str(self) -> &'static str {
        match self {
            RemoteArch::X64 => "x64",
            RemoteArch::Arm64 => "arm64",
        }
    }
}

/// Windows 上 `sshd` 运行命令用的 shell（`DefaultShell`）。
///
/// TS: packages/env/src/ssh.ts#RemoteShell
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RemoteShell {
    /// cmd.exe。
    Cmd,
    /// PowerShell。
    Powershell,
}

impl RemoteShell {
    /// TS 字面量拼写。
    pub fn as_str(self) -> &'static str {
        match self {
            RemoteShell::Cmd => "cmd",
            RemoteShell::Powershell => "powershell",
        }
    }
}

/// 一个远端系统。
///
/// `detect_platform` 产出的值里，`shell` 只在 Windows 上是 `Some`，`warnings` 目前只由
/// Android/Termux 产生；其它平台这两个字段分别是 `None` 与空 Vec。
///
/// TS: packages/env/src/ssh.ts#RemotePlatform
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePlatform {
    /// 系统。
    pub platform: RemotePlatformName,
    /// 架构。
    pub arch: RemoteArch,
    /// 远端 home 目录（远端系统自己的拼写）。
    pub home: String,
    /// Windows：`sshd` 运行命令用的 shell。
    pub shell: Option<RemoteShell>,
    /// 值得告诉所有者的注意事项，例如没有 `termux-exec` 的 Termux。
    pub warnings: Vec<String>,
}

/// POSIX 探测，由远端登录 shell 执行；Windows 主机改用 PowerShell 回答。
///
/// 先输出标记行 `KIANA-ENV-PROBE`，之后固定 6 个字段：`uname -s`、`uname -m`、`uname -o`
/// （不支持时 `-`）、`$HOME`、`$TMPDIR`、`$LD_PRELOAD`（后两个未设置时都是 `-`）。整个脚本包在
/// `sh -c '...'` 里，
/// cmd.exe 或 PowerShell 报告 `sh` 缺失时，可以改用 Windows 探测。
const POSIX_PROBE: &str = r#"sh -c 'echo KIANA-ENV-PROBE; uname -s; uname -m; uname -o 2>/dev/null || echo -; printf "%s\n" "$HOME" "${TMPDIR:--}" "${LD_PRELOAD:--}"'"#;

/// Windows 版探测：标记行之后与 `POSIX_PROBE` 同样的 6 个字段，system 固定为 `Windows`，
/// `uname -o`、TMPDIR、LD_PRELOAD 三个位置都是 `-`。
fn windows_probe() -> String {
    powershell(
        "'KIANA-ENV-PROBE'; 'Windows'; [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString(); '-'; $HOME; '-'; '-'",
    )
}

/// 把 `uname -m` / PowerShell 给出的架构名归一化：`x86_64`、`amd64`、`x64` → [`RemoteArch::X64`]，
/// `aarch64`、`arm64` → [`RemoteArch::Arm64`]（大小写不敏感）。
///
/// 其它值返回 `Unsupported remote architecture: <原样>`，消息里保留调用方传入的拼写。
pub(super) fn normalize_arch(machine: &str) -> Result<RemoteArch, SshFailure> {
    let lower = machine.to_lowercase();
    if matches!(lower.as_str(), "x86_64" | "amd64" | "x64") {
        return Ok(RemoteArch::X64);
    }
    if matches!(lower.as_str(), "aarch64" | "arm64") {
        return Ok(RemoteArch::Arm64);
    }
    Err(SshFailure::Other(format!(
        "Unsupported remote architecture: {machine}"
    )))
}

/// 探测输出的 6 个字段（布局见 `POSIX_PROBE` 与 `windows_probe`）；缺失的行由
/// [`parse_probe`] 补默认值。
#[derive(Debug)]
pub(super) struct Probe {
    pub(super) system: String,
    pub(super) machine: String,
    pub(super) os: String,
    pub(super) home: String,
    pub(super) tmpdir: String,
    pub(super) preload: String,
}

/// 在输出里找标记行 `KIANA-ENV-PROBE`（登录 shell 可能先打印 banner），取它之后的 6 行并去掉
/// 行尾 `\r`。
///
/// 字段不足时前四个（system/machine/os/home）补空串，`tmpdir`/`preload` 补 `-`；找不到标记时
/// 返回诊断。登录横幅可能含敏感信息，因此诊断不包含远端输出。
pub(super) fn parse_probe(
    target: &SshTarget,
    output: &str,
    operation: SshOperation,
) -> Result<Probe, SshFailure> {
    // Login shells may print a banner first.
    let lines: Vec<&str> = output
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let Some(start) = lines.iter().position(|line| *line == "KIANA-ENV-PROBE") else {
        return Err(SshFailure::Other(ssh_operation_message(
            target,
            operation,
            "The remote shell did not return a platform probe response.",
        )));
    };
    let field = |index: usize, default: &str| {
        lines
            .get(start + 1 + index)
            .map(|line| (*line).to_owned())
            .unwrap_or_else(|| default.to_owned())
    };
    Ok(Probe {
        system: field(0, ""),
        machine: field(1, ""),
        os: field(2, ""),
        home: field(3, ""),
        tmpdir: field(4, "-"),
        preload: field(5, "-"),
    })
}

/// Termux 只有用自己的 `TMPDIR` 与 `termux-exec`（让 `#!/usr/bin/env` shebang 工作）才正常。
///
/// 顺序固定：TMPDIR 缺失 → termux-exec 未加载 → Termux 可能被系统挂起；第三条无条件加入。
/// 只有 [`detect_platform`] 判定为 Android 时调用，结果写进 [`RemotePlatform::warnings`]。
pub(super) fn termux_warnings(probe: &Probe) -> Vec<String> {
    let mut warnings = Vec::new();
    if probe.tmpdir == "-" {
        warnings
            .push("TMPDIR is not set; Termux's sshd normally sets it to $PREFIX/tmp.".to_owned());
    }
    if !probe.preload.contains("termux-exec") {
        warnings.push(
            "termux-exec is not loaded (LD_PRELOAD); scripts with #!/usr/bin/env shebangs will fail."
                .to_owned(),
        );
    }
    warnings.push(
        "Android may suspend Termux; run termux-wake-lock on the device to keep the connection alive."
            .to_owned(),
    );
    warnings
}

/// 目标运行什么系统：经登录 shell 的 `uname`，或 Windows 上的 PowerShell。
pub async fn detect_platform(target: &SshTarget) -> Result<RemotePlatform, SshFailure> {
    detect_platform_with_control(target, &SshOperationControl::default()).await
}

/// Detects the remote platform with progress reporting and cancellation.
///
/// PowerShell is used when the authenticated remote shell reports that `sh` is missing, or when
/// `uname` identifies a Windows compatibility environment. The probe byte total is unknown.
pub async fn detect_platform_with_control(
    target: &SshTarget,
    control: &SshOperationControl,
) -> Result<RemotePlatform, SshFailure> {
    let operation = SshOperation::ProbePlatform;
    let posix = run_probe_command(
        target,
        control,
        SshProgressStage::ProbingPlatform,
        operation,
        POSIX_PROBE,
    )
    .await;
    let (probe, operation) = match posix {
        Ok(output) => {
            let probe = parse_probe(target, &output, operation)?;
            if ["MINGW", "MSYS", "CYGWIN"]
                .iter()
                .any(|prefix| probe.system.starts_with(prefix))
            {
                // Use Windows' own architecture and home path when Git Bash answered uname.
                probe_windows(target, control).await?
            } else {
                (probe, operation)
            }
        }
        Err(SshFailure::Ssh(ref error))
            if posix_fallback_evidence(error.exit_code, &error.stderr) =>
        {
            probe_windows(target, control).await?
        }
        Err(error) => return Err(error),
    };
    let arch = normalize_arch(&probe.machine).map_err(|_| {
        SshFailure::Other(ssh_operation_message(
            target,
            operation,
            "The remote platform probe did not report a supported architecture. The daemon supports x86-64 and ARM64.",
        ))
    })?;
    if probe.system == "Windows" {
        // cmd.exe expands %OS%; PowerShell prints it as is.
        let shell = if run_probe_command(
            target,
            control,
            SshProgressStage::DetectingWindowsShell,
            SshOperation::DetectWindowsShell,
            "echo %OS%",
        )
        .await?
        .lines()
        .any(|line| line.trim() == "Windows_NT")
        {
            RemoteShell::Cmd
        } else {
            RemoteShell::Powershell
        };
        return Ok(RemotePlatform {
            platform: RemotePlatformName::Windows,
            arch,
            home: probe.home,
            shell: Some(shell),
            warnings: Vec::new(),
        });
    }
    if probe.system == "Darwin" {
        return Ok(RemotePlatform {
            platform: RemotePlatformName::Darwin,
            arch,
            home: probe.home,
            shell: None,
            warnings: Vec::new(),
        });
    }
    if probe.system == "Linux" {
        let android = probe.os == "Android";
        let warnings = if android {
            termux_warnings(&probe)
        } else {
            Vec::new()
        };
        return Ok(RemotePlatform {
            platform: if android {
                RemotePlatformName::Android
            } else {
                RemotePlatformName::Linux
            },
            arch,
            home: probe.home,
            shell: None,
            warnings,
        });
    }
    Err(SshFailure::Other(ssh_operation_message(
        target,
        operation,
        "The remote platform probe did not report a supported system. The daemon supports Linux, Android, macOS, and Windows.",
    )))
}

async fn probe_windows(
    target: &SshTarget,
    control: &SshOperationControl,
) -> Result<(Probe, SshOperation), SshFailure> {
    let operation = SshOperation::ProbeWindows;
    let output = run_probe_command(
        target,
        control,
        SshProgressStage::ProbingWindows,
        operation,
        &windows_probe(),
    )
    .await?;
    Ok((parse_probe(target, &output, operation)?, operation))
}

async fn run_probe_command(
    target: &SshTarget,
    control: &SshOperationControl,
    stage: SshProgressStage,
    operation: SshOperation,
    command: &str,
) -> Result<String, SshFailure> {
    control
        .check_cancelled()
        .map_err(|_| SshFailure::Cancelled {
            message: ssh_cancelled_message(target, operation),
        })?;
    control.emit(stage, 0, None);
    run_ssh(
        target,
        command,
        RunSshOptions {
            control: Some(control),
            operation,
            ..RunSshOptions::default()
        },
    )
    .await
}
