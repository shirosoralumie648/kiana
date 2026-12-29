//! Private Unix socket directory selection for resident terminal sessions.
use super::*;

#[cfg(target_os = "macos")]
const UNIX_SOCKET_PATH_LIMIT: usize = 103;
#[cfg(not(target_os = "macos"))]
const UNIX_SOCKET_PATH_LIMIT: usize = 107;

pub(super) fn validate_name(name: &str) -> io::Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(io::Error::other(
            "终端名称请用 1–32 个字母、数字、下划线或连字符。",
        ))
    }
}

fn ensure_private_terminal_dir(dir: PathBuf) -> io::Result<PathBuf> {
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other("终端目录必须为当前用户独占的真实目录。"));
    }
    Ok(dir.canonicalize()?)
}

fn socket_path_fits(dir: &Path, name: &str) -> bool {
    dir.join(format!("{name}.sock"))
        .as_os_str()
        .as_encoded_bytes()
        .len()
        < UNIX_SOCKET_PATH_LIMIT
}

fn fallback_terminal_dir() -> io::Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|value| !value.is_empty()) {
        candidates.push(PathBuf::from(runtime).join("kiana"));
    }
    candidates.push(PathBuf::from(format!("/tmp/kiana-{}", geteuid().as_raw())));
    let mut last_error = None;
    for candidate in candidates {
        if !socket_path_fits(&candidate, "abcdefghijklmnopqrstuvwxyz123456") {
            last_error = Some(io::Error::other("候选套接字目录路径仍然过长。"));
            continue;
        }
        match ensure_private_terminal_dir(candidate) {
            Ok(dir) => return Ok(dir),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::other("找不到安全的短套接字目录。")))
}

fn choose_terminal_dir(primary: PathBuf, name: &str) -> io::Result<PathBuf> {
    if !socket_path_fits(&primary, name) {
        return fallback_terminal_dir();
    }
    let dir = ensure_private_terminal_dir(primary)?;
    if socket_path_fits(&dir, name) {
        Ok(dir)
    } else {
        fallback_terminal_dir()
    }
}

fn terminal_dir_for(name: &str) -> io::Result<PathBuf> {
    validate_name(name)?;
    choose_terminal_dir(kiana_core::config::get_agent_dir().join("terminals"), name)
}

pub(super) fn terminal_dir() -> io::Result<PathBuf> {
    choose_terminal_dir(
        kiana_core::config::get_agent_dir().join("terminals"),
        "abcdefghijklmnopqrstuvwxyz123456",
    )
}

/// Include the old per-name primary location when the longest name uses fallback.
pub(super) fn terminal_dirs() -> io::Result<Vec<PathBuf>> {
    let selected = terminal_dir()?;
    let primary = kiana_core::config::get_agent_dir().join("terminals");
    let mut dirs = vec![selected];
    add_legacy_dir(&mut dirs, primary)?;
    Ok(dirs)
}

fn add_legacy_dir(dirs: &mut Vec<PathBuf>, primary: PathBuf) -> io::Result<()> {
    match fs::symlink_metadata(&primary) {
        Ok(_) => match ensure_private_terminal_dir(primary) {
            Ok(primary) if !dirs.contains(&primary) => dirs.push(primary),
            Ok(_) => {}
            Err(error) => writeln!(
                io::stderr().lock(),
                "跳过不安全或无法读取的旧终端目录：{error}"
            )?,
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => writeln!(io::stderr().lock(), "无法检查旧终端目录：{error}")?,
    }
    Ok(())
}

pub(super) fn session_path(name: &str) -> io::Result<PathBuf> {
    Ok(terminal_dir_for(name)?.join(format!("{name}.sock")))
}

pub(super) fn meta_path(name: &str) -> io::Result<PathBuf> {
    Ok(terminal_dir_for(name)?.join(format!("{name}.json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_home_paths_switch_before_unix_socket_rejects_them() {
        let socket_dir = |home_len: usize| {
            PathBuf::from(format!("/{}", "h".repeat(home_len))).join(".kiana/agent/terminals")
        };
        let max_name = "abcdefghijklmnopqrstuvwxyz123456";
        assert!(socket_path_fits(&socket_dir(30), max_name));
        assert!(!socket_path_fits(&socket_dir(63), max_name));
        assert!(!socket_path_fits(&socket_dir(120), max_name));
        assert!(!socket_path_fits(&socket_dir(200), max_name));
    }

    #[test]
    fn medium_home_can_split_max_and_automatic_names() {
        let auto = "auto-0123456789abcdef";
        let max = "abcdefghijklmnopqrstuvwxyz123456";
        assert!((40..=60).any(|len| {
            let dir =
                PathBuf::from(format!("/{}", "h".repeat(len - 1))).join(".kiana/agent/terminals");
            socket_path_fits(&dir, auto) && !socket_path_fits(&dir, max)
        }));
    }

    #[test]
    fn unsafe_legacy_directory_does_not_hide_safe_fallback() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let fallback = temp.path().join("fallback");
        let primary = temp.path().join("primary");
        fs::create_dir(&fallback).unwrap();
        fs::create_dir(&primary).unwrap();
        fs::set_permissions(&primary, fs::Permissions::from_mode(0o755)).unwrap();
        let mut dirs = vec![fallback.clone()];
        add_legacy_dir(&mut dirs, primary).unwrap();
        assert_eq!(dirs, vec![fallback]);
    }

    #[test]
    fn short_fallback_directory_keeps_the_socket_private() {
        let fallback = PathBuf::from("/tmp/kiana-1000");
        assert!(socket_path_fits(&fallback, "auto-0123456789abcdef"));
        assert!(socket_path_fits(
            &fallback,
            "abcdefghijklmnopqrstuvwxyz123456"
        ));
    }
}
