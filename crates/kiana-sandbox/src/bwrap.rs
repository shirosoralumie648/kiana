//! bubblewrap 后端：参数构造与可用性探测。

use std::io::ErrorKind;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};

use crate::{SandboxError, SandboxPolicy};

mod probe;
pub(crate) mod proxy_transport;
mod wsl;

pub use probe::trusted_executable;
pub(crate) use probe::{BwrapDiscovery, invalidate_probe_cache, working_bwrap};
pub use wsl::WslVersion;
use wsl::current_wsl_version;
pub(crate) use wsl::{WSL_PROTECTED_PATHS, ensure_supported_wsl};

/// 构造 `bwrap` 的完整参数（不包含 `bwrap` 自身）。
///
/// 顺序遵循 Codex 的挂载模型：
/// 1. 先 `--ro-bind / /`，让整个文件系统只读；
/// 2. 逐个 `--bind` 可写根，再逐个 `--ro-bind` 保护子路径（后绑定的规则胜出）；
/// 3. `/tmp` 用 tmpfs 覆盖（除非策略显式把 `/tmp` 当可写根/只读子路径）；
/// 4. `--dev /dev` / `--proc /proc` 提供最小设备与进程视图，然后屏蔽敏感路径；
/// 5. 命名空间：user / pid / ipc，按需 net；
/// 6. `--chdir` 到策略工作目录，`--cap-drop ALL`，`--` 分隔原始命令。
pub(crate) fn build_args(
    policy: &SandboxPolicy,
    cwd: &Path,
    program: &str,
    args: &[String],
) -> Result<Vec<String>, SandboxError> {
    build_args_with_wsl(policy, cwd, program, args, current_wsl_version(policy)?)
}

/// Generate bubblewrap arguments for a specified kernel environment.
pub fn build_args_with_wsl(
    policy: &SandboxPolicy,
    cwd: &Path,
    program: &str,
    args: &[String],
    wsl: WslVersion,
) -> Result<Vec<String>, SandboxError> {
    if program.is_empty() {
        return Err(SandboxError::EmptyCommand);
    }
    wsl::check_version(policy, wsl)?;
    if wsl == WslVersion::Wsl2 {
        wsl::check_arguments(policy, cwd, program, args)?;
    }

    let mut output = filesystem_args(policy, cwd)?;
    mask_unreadable(&mut output, policy, cwd, wsl)?;
    for flag in ["--unshare-user", "--unshare-pid", "--unshare-ipc"] {
        push(&mut output, flag);
    }
    if !policy.network_access() {
        push(&mut output, "--unshare-net");
    }
    let cwd = path_string(cwd)?;
    output.extend(["--chdir", &cwd, "--cap-drop", "ALL", "--", program].map(String::from));
    output.extend(args.iter().cloned());
    Ok(output)
}

pub(crate) fn insert_filter_args(args: &mut Vec<String>, fd: RawFd) {
    // Bubblewrap reads the program during setup and installs it immediately before exec.
    args.splice(..0, ["--seccomp".to_owned(), fd.to_string()]);
}

pub(crate) fn use_prepared_network(args: &mut Vec<String>) {
    // The pre-exec hook creates a private namespace and its loopback listener.
    // Keep that namespace instead of having bwrap replace it with an empty one.
    if let Some(index) = args
        .iter()
        .take_while(|arg| *arg != "--")
        .position(|arg| arg == "--unshare-net")
    {
        args.remove(index);
    }
}

fn filesystem_args(policy: &SandboxPolicy, cwd: &Path) -> Result<Vec<String>, SandboxError> {
    let mut output = Vec::new();
    // `--new-session` 让子进程脱离调用方的控制终端：否则沙箱里的程序仍能向用户终端
    // 写入转义序列或 TIOCSTI 注入。调用方自己的 `detached` 只影响宿主进程的会话，
    // 不能替代这一层。
    push(&mut output, "--new-session");
    push(&mut output, "--die-with-parent");
    push(&mut output, "--ro-bind");
    push(&mut output, "/");
    push(&mut output, "/");

    let git = crate::git_worktree::access(policy, cwd);
    // tmpfs 会遮住宿主 /tmp。只有策略明确把 /tmp 或其子路径列为可写根/保护子路径时
    // 才放弃覆盖（否则后面的 bind 目标会不存在）；cwd 落在 /tmp 时在 tmpfs 之后用
    // 只读 bind 把真实目录挂回原位。
    let tmp_is_policy_visible = policy
        .writable_roots()
        .iter()
        .chain(policy.read_only_subpaths().iter())
        .chain(&git.writable)
        .any(|path| path == Path::new("/tmp") || path.starts_with("/tmp/"));
    let cwd_under_tmp = cwd == Path::new("/tmp") || cwd.starts_with("/tmp/");
    for root in policy.writable_roots().iter().chain(&git.writable) {
        if !root.exists() {
            // 与 Codex 一致：不存在于本机的根目录跳过，让跨平台配置可以共用一份策略。
            continue;
        }
        let root = path_string(root)?;
        push(&mut output, "--bind");
        push(&mut output, &root);
        push(&mut output, &root);
    }

    let tmpfs_added = !tmp_is_policy_visible && Path::new("/tmp").is_dir();
    if tmpfs_added {
        push(&mut output, "--tmpfs");
        push(&mut output, "/tmp");
    }

    for protected in &git.read_only {
        if protected.exists() && !policy.read_only_subpaths().contains(protected) {
            let protected = path_string(protected)?;
            output.extend(["--ro-bind", &protected, &protected].map(String::from));
        }
    }
    for subpath in policy.read_only_subpaths() {
        if git.relaxed.contains(subpath) {
            continue;
        }
        let subpath = path_string(subpath)?;
        if Path::new(&subpath).exists() {
            push(&mut output, "--ro-bind");
            push(&mut output, &subpath);
            push(&mut output, &subpath);
        } else {
            // 目标还不存在时也要保护：`git init && … > .git/hooks/post-checkout`
            // 会在同一个沙箱里先创建再写入。挂一个空的只读 tmpfs 占位，既让路径
            // 存在，又阻止在其下创建任何内容。
            push(&mut output, "--tmpfs");
            push(&mut output, &subpath);
            push(&mut output, "--remount-ro");
            push(&mut output, &subpath);
        }
    }

    // cwd 被 tmpfs 遮住时用 bind 把真实目录挂回来，命令才能 `--chdir` 进去；
    // cwd 位于可写根内（典型是 `workspace_write("/")`）时必须用读写 bind，
    // 否则会把自己声明为可写的工作目录变成只读。
    if tmpfs_added && cwd_under_tmp {
        let cwd_text = path_string(cwd)?;
        let cwd_writable = policy
            .writable_roots()
            .iter()
            .any(|root| cwd == root || cwd.starts_with(root));
        push(
            &mut output,
            if cwd_writable { "--bind" } else { "--ro-bind" },
        );
        push(&mut output, &cwd_text);
        push(&mut output, &cwd_text);
    }

    // Keep host process fds and device nodes outside the sandbox, even when a
    // policy bind covers these prefixes through an alias or grants the whole root.
    output.extend(["--dev", "/dev", "--proc", "/proc"].map(String::from));
    Ok(output)
}

fn mask_unreadable(
    output: &mut Vec<String>,
    policy: &SandboxPolicy,
    cwd: &Path,
    wsl: WslVersion,
) -> Result<(), SandboxError> {
    let paths =
        policy
            .unreadable_path_variants(cwd)
            .map_err(|error| SandboxError::Unavailable {
                policy: policy.label(),
                reason: format!("could not resolve unreadable sandbox paths: {error}"),
            })?;
    let mut targets = Vec::new();
    for path in paths {
        match path.canonicalize() {
            Ok(resolved) => targets.push((resolved, false)),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(mask_error(policy, &path, error)),
        }
    }
    if wsl == WslVersion::Wsl2 {
        targets.extend(WSL_PROTECTED_PATHS.map(|path| (PathBuf::from(path), true)));
    }
    targets.sort_unstable_by(|(left, _), (right, _)| {
        left.components()
            .count()
            .cmp(&right.components().count())
            .then_with(|| left.cmp(right))
    });
    let mut masked = Vec::<PathBuf>::new();
    for (path, wsl_directory) in targets {
        if masked.iter().any(|parent| path.starts_with(parent)) {
            continue;
        }
        let is_directory = match path.metadata() {
            Ok(metadata) => metadata.is_dir(),
            Err(error) if error.kind() == ErrorKind::NotFound && wsl_directory => true,
            Err(error) => return Err(mask_error(policy, &path, error)),
        };
        let target = path_string(&path)?;
        if is_directory {
            output.extend(
                [
                    "--perms",
                    "000",
                    "--tmpfs",
                    &target,
                    "--remount-ro",
                    &target,
                ]
                .map(String::from),
            );
        } else {
            output.extend(["--ro-bind", "/dev/null", &target].map(String::from));
        }
        masked.push(path);
    }
    Ok(())
}

fn mask_error(policy: &SandboxPolicy, path: &Path, error: std::io::Error) -> SandboxError {
    SandboxError::Unavailable {
        policy: policy.label(),
        reason: format!("could not mask unreadable path {}: {error}", path.display()),
    }
}

fn push(output: &mut Vec<String>, value: &str) {
    output.push(value.to_string());
}

fn path_string(path: &Path) -> Result<String, SandboxError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| SandboxError::NonUtf8Path(path.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn args_for(policy: &SandboxPolicy, cwd: &Path) -> Vec<String> {
        build_args(
            policy,
            cwd,
            "/bin/sh",
            &["-c".to_string(), "true".to_string()],
        )
        .expect("build args")
    }

    #[test]
    fn masks_credentials_inside_writable_root() {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        let auth = home.path().join("auth.json");
        std::fs::create_dir(&ssh).unwrap();
        std::fs::write(&auth, "{}").unwrap();
        let policy = SandboxPolicy::workspace_write(home.path())
            .with_unreadable_paths(vec![ssh.clone(), auth.clone()]);
        let args = args_for(&policy, home.path());
        let ssh = ssh.to_str().unwrap();
        assert!(
            args.windows(6)
                .any(|w| w == ["--perms", "000", "--tmpfs", ssh, "--remount-ro", ssh])
        );
        assert!(
            args.windows(3)
                .any(|w| w == ["--ro-bind", "/dev/null", auth.to_str().unwrap()])
        );
    }

    #[test]
    fn read_only_mounts_root_and_isolates_network() {
        let args = args_for(&SandboxPolicy::read_only(), Path::new("/workspace"));
        assert!(args.contains(&"--new-session".to_string()));
        assert!(args.windows(3).any(|w| w == ["--ro-bind", "/", "/"]));
        assert!(args.windows(2).any(|w| w == ["--tmpfs", "/tmp"]));
        assert!(args.contains(&"--unshare-net".to_string()));
        assert!(args.windows(2).any(|w| w == ["--chdir", "/workspace"]));
        assert!(args.windows(2).any(|w| w == ["--", "/bin/sh"]));
        assert!(args.ends_with(&["-c".to_string(), "true".to_string()]));
    }

    #[test]
    fn read_only_with_network_skips_net_namespace() {
        let args = args_for(&SandboxPolicy::read_only_with_network(), Path::new("/"));
        assert!(!args.contains(&"--unshare-net".to_string()));
    }

    #[test]
    fn workspace_write_binds_root_then_protects_subpaths() {
        let root = tempfile::TempDir::new().expect("tempdir");
        let git = root.path().join(".git");

        // 策略先构造、.git 后创建：build_args 在 spawn 时重新检查存在性。
        let policy = SandboxPolicy::workspace_write(root.path()).with_network_access(true);
        std::fs::create_dir(&git).expect("mkdir .git");
        let args = args_for(&policy, root.path());
        let root_text = root.path().to_string_lossy().into_owned();

        let bind_at = args
            .windows(3)
            .position(|w| w == ["--bind", root_text.as_str(), root_text.as_str()])
            .expect("root bind");
        let protect_at = args
            .windows(3)
            .position(|w| w == ["--ro-bind", git.to_str().unwrap(), git.to_str().unwrap()])
            .expect("protected subpath");
        assert!(bind_at < protect_at, "保护子路径必须后绑定");
        assert!(!args.contains(&"--unshare-net".to_string()));
    }

    #[test]
    fn filesystem_root_write_keeps_private_dev_proc_and_tmp() {
        // workspace_write("/") 会 `--bind / /`，把前面挂好的私有 /dev、/proc、/tmp
        // 全覆盖掉；必须在 bind 之后再绑一次。
        let args = args_for(
            &SandboxPolicy::workspace_write("/"),
            Path::new("/workspace"),
        );
        let bind_root = args
            .windows(3)
            .rposition(|w| w == ["--bind", "/", "/"])
            .expect("root bind");
        let dev = args
            .windows(2)
            .rposition(|w| w == ["--dev", "/dev"])
            .expect("dev mount");
        let proc_mount = args
            .windows(2)
            .rposition(|w| w == ["--proc", "/proc"])
            .expect("proc mount");
        assert!(dev > bind_root, "/dev 必须在根 bind 之后重新挂载");
        assert!(proc_mount > bind_root, "/proc 必须在根 bind 之后重新挂载");
        if Path::new("/tmp").is_dir() {
            let tmpfs = args
                .windows(2)
                .rposition(|w| w == ["--tmpfs", "/tmp"])
                .expect("tmpfs");
            assert!(tmpfs > bind_root, "/tmp 必须在根 bind 之后重新挂载");
        }
    }

    #[test]
    fn read_only_with_tmp_cwd_keeps_private_tmp_and_a_visible_cwd() {
        let args = args_for(&SandboxPolicy::read_only(), Path::new("/tmp/project"));
        assert!(
            args.windows(2).any(|w| w == ["--tmpfs", "/tmp"]),
            "read-only 仍应有私有 /tmp"
        );
        assert!(
            args.windows(3)
                .any(|w| w == ["--ro-bind", "/tmp/project", "/tmp/project"]),
            "被 tmpfs 遮住的 cwd 必须只读挂回"
        );
    }

    #[test]
    fn writable_policy_keeps_tmp_cwd_writable() {
        // workspace_write("/") 把整个文件系统声明为可写；cwd 在 /tmp 下时不能退化成
        // 只读 bind，否则命令连自己的工作目录都写不了。
        let args = args_for(
            &SandboxPolicy::workspace_write("/"),
            Path::new("/tmp/project"),
        );
        assert!(
            args.windows(3)
                .any(|w| w == ["--bind", "/tmp/project", "/tmp/project"]),
            "可写根内的 /tmp cwd 必须以读写方式挂回"
        );
    }

    #[test]
    fn non_utf8_cwd_is_rejected() {
        #[cfg(unix)]
        {
            use std::ffi::OsString;
            use std::os::unix::ffi::OsStringExt;
            let path = PathBuf::from(OsString::from_vec(vec![0xff]));
            let error = build_args(&SandboxPolicy::read_only(), &path, "/bin/sh", &[])
                .expect_err("non-utf8");
            assert!(matches!(error, SandboxError::NonUtf8Path(_)));
        }
    }
}

#[cfg(test)]
mod git_tests;
