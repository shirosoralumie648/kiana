use std::path::{Path, PathBuf};

use super::profile::{
    SeatbeltProfile, SeatbeltProfileError, SeatbeltProfileOptions, build_profile_with_scratch,
    working_directory,
};
use crate::{SandboxError, SandboxPolicy};

/// 生产探测与命令包装使用的固定系统路径。
pub const SEATBELT_EXECUTABLE: &str = "/usr/bin/sandbox-exec";

/// 检查系统路径上的 Seatbelt 可执行文件。
pub fn probe_seatbelt() -> Option<PathBuf> {
    probe_seatbelt_at(Path::new(SEATBELT_EXECUTABLE))
}

/// 检查指定路径是否指向带任一 Unix 执行位的普通文件。
pub fn probe_seatbelt_at(path: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let metadata = std::fs::metadata(path).ok()?;
        (metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
            .then(|| path.to_path_buf())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// 以单个 `-p` 参数传入策略，保留 `--` 后的原始程序名和参数边界。
///
/// 调用方可用探针单独检查可执行文件。无效策略路径返回
/// [`SandboxError::Unavailable`]，空程序名返回 [`SandboxError::EmptyCommand`]。
pub fn build_command(
    policy: &SandboxPolicy,
    opts: &SeatbeltProfileOptions,
    program: &str,
    args: &[String],
) -> Result<(String, Vec<String>), SandboxError> {
    let cwd = working_directory().map_err(|error| profile_error(policy, error))?;
    build_command_with_scratch(policy, opts, program, args, &cwd, None)
}

pub(crate) fn build_command_with_scratch(
    policy: &SandboxPolicy,
    opts: &SeatbeltProfileOptions,
    program: &str,
    args: &[String],
    cwd: &Path,
    scratch: Option<&Path>,
) -> Result<(String, Vec<String>), SandboxError> {
    if program.is_empty() {
        return Err(SandboxError::EmptyCommand);
    }

    let SeatbeltProfile { text, definitions } =
        build_profile_with_scratch(policy, opts, cwd, scratch)
            .map_err(|error| profile_error(policy, error))?;

    let mut argv = Vec::with_capacity(4 + definitions.len() + args.len());
    argv.extend(["-p".to_owned(), text]);
    argv.extend(
        definitions
            .into_iter()
            .map(|(key, value)| format!("-D{key}={value}")),
    );
    argv.extend(["--".to_owned(), program.to_owned()]);
    argv.extend(args.iter().cloned());
    Ok((SEATBELT_EXECUTABLE.to_owned(), argv))
}

fn profile_error(policy: &SandboxPolicy, error: SeatbeltProfileError) -> SandboxError {
    SandboxError::Unavailable {
        policy: policy.label(),
        reason: format!("failed to build Seatbelt profile\n{error}"),
    }
}
