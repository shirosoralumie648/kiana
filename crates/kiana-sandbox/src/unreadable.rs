use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::SandboxPolicy;
use crate::execution_policy::{
    SandboxDenial, normalize_lexical, path_is_within, resolve_ambient_path, resolve_real_path,
};

const HOME_CREDENTIALS: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".kiana/auth.json",
    ".kiana/agent/auth.json",
    ".kiana/keys",
    ".cache/kiana/codemode",
    ".kiana/agent/keys",
    ".git-credentials",
    ".netrc",
    "_netrc",
    ".npmrc",
    ".docker/config.json",
    ".docker/run/docker.sock",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".config/gcloud",
    ".azure",
];

pub(crate) fn home_credential_paths(home: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    HOME_CREDENTIALS.iter().map(|path| home.join(path))
}

#[cfg(unix)]
const DAEMON_PATHS: &[&str] = &[
    "/run/docker.sock",
    "/var/run/docker.sock",
    "/run/containerd/containerd.sock",
    "/var/run/containerd/containerd.sock",
    "/run/podman/podman.sock",
    "/var/run/podman/podman.sock",
    "/run/sshd",
    "/var/run/sshd",
];

pub(super) fn default_unreadable_paths() -> BTreeSet<PathBuf> {
    let homes: BTreeSet<PathBuf> = [std::env::home_dir(), account_home()]
        .into_iter()
        .flatten()
        .filter(|path| path.is_absolute())
        .collect();
    let mut paths = BTreeSet::new();
    for home in &homes {
        paths.extend(home_credential_paths(home));
    }
    #[cfg(unix)]
    paths.extend(DAEMON_PATHS.iter().map(PathBuf::from));
    #[cfg(target_os = "linux")]
    add_user_daemon_paths(&mut paths);

    for key in [
        "SSH_AUTH_SOCK",
        "WSL_INTEROP",
        "AWS_SHARED_CREDENTIALS_FILE",
        "AWS_CONFIG_FILE",
        "GOOGLE_APPLICATION_CREDENTIALS",
        "GNUPGHOME",
        "KUBECONFIG",
        "KIANA_CODING_AGENT_DIR",
        "DOCKER_HOST",
        "CONTAINER_HOST",
    ] {
        let Some(value) = std::env::var_os(key).filter(|value| !value.is_empty()) else {
            continue;
        };
        match key {
            "KUBECONFIG" => {
                for path in std::env::split_paths(&value) {
                    add_env_path(&mut paths, &path);
                }
            }
            "DOCKER_HOST" | "CONTAINER_HOST" => {
                if let Some(path) = value
                    .to_str()
                    .and_then(|value| value.strip_prefix("unix://"))
                {
                    add_env_path(&mut paths, Path::new(path));
                }
            }
            "KIANA_CODING_AGENT_DIR" => {
                let directory = Path::new(&value);
                if let Ok(relative) = directory.strip_prefix("~") {
                    for home in &homes {
                        let directory = home.join(relative);
                        paths.extend([directory.join("auth.json"), directory.join("keys")]);
                    }
                } else {
                    add_env_path(&mut paths, &directory.join("auth.json"));
                    add_env_path(&mut paths, &directory.join("keys"));
                }
            }
            _ => add_env_path(&mut paths, Path::new(&value)),
        }
    }
    paths
}

fn add_env_path(paths: &mut BTreeSet<PathBuf>, path: &Path) {
    if !path.as_os_str().is_empty()
        && path != Path::new("/dev/null")
        && let Ok(absolute) = std::path::absolute(path)
    {
        paths.insert(absolute);
    }
}

#[cfg(target_os = "linux")]
fn add_user_daemon_paths(paths: &mut BTreeSet<PathBuf>) {
    // SAFETY: geteuid has no arguments or caller preconditions.
    let uid = unsafe { libc::geteuid() };
    let runtime = [
        PathBuf::from(format!("/run/user/{uid}")),
        std::env::var_os("XDG_RUNTIME_DIR").map_or_else(PathBuf::new, PathBuf::from),
    ];
    for directory in runtime.iter().filter(|path| path.is_absolute()) {
        paths.extend(
            [
                "docker.sock",
                "podman/podman.sock",
                "containerd/containerd.sock",
                "gnupg",
            ]
            .map(|path| directory.join(path)),
        );
    }
}

#[cfg(unix)]
fn account_home() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;

    let mut buffer = vec![0u8; 4096];
    loop {
        let mut passwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        // SAFETY: getpwuid_r receives writable storage and publishes valid passwd data on success.
        let error = unsafe {
            libc::getpwuid_r(
                libc::geteuid(),
                passwd.as_mut_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut result,
            )
        };
        if error == libc::ERANGE && buffer.len() < 1024 * 1024 {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        if error != 0 || result.is_null() {
            return None;
        }
        // SAFETY: successful getpwuid_r populated result, and buffer remains in scope.
        let directory = unsafe { (*result).pw_dir };
        if directory.is_null() {
            return None;
        }
        // SAFETY: pw_dir is a NUL-terminated string owned by buffer; copy it before returning.
        return Some(PathBuf::from(OsStr::from_bytes(unsafe {
            CStr::from_ptr(directory).to_bytes()
        })));
    }
}

#[cfg(not(unix))]
fn account_home() -> Option<PathBuf> {
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathSource {
    Ambient,
    Explicit,
}

pub(crate) fn path_variants(
    paths: impl IntoIterator<Item = PathBuf>,
    cwd: &Path,
    source: PathSource,
) -> io::Result<BTreeSet<PathBuf>> {
    let cwd = std::path::absolute(cwd)?;
    let mut variants = BTreeSet::new();
    let resolve = match source {
        PathSource::Ambient => resolve_ambient_path,
        PathSource::Explicit => resolve_real_path,
    };
    for path in paths {
        let path = if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        };
        variants.insert(normalize_lexical(&path));
        variants.insert(resolve(&path).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("cannot resolve {}: {error}", path.display()),
            )
        })?);
    }
    Ok(variants)
}

pub(super) fn check_read_paths(
    policy: &SandboxPolicy,
    cwd: &Path,
    paths: &[PathBuf],
    protect_credential_filenames: bool,
) -> Result<(), SandboxDenial> {
    let deny_unresolved = |error: io::Error| SandboxDenial {
        code: "PATH_UNRESOLVED",
        reason: error.to_string(),
    };
    let protected = policy
        .unreadable_path_variants(cwd)
        .map_err(deny_unresolved)?;
    let case_insensitive = cfg!(any(windows, target_os = "macos"));
    for path in
        path_variants(paths.iter().cloned(), cwd, PathSource::Explicit).map_err(deny_unresolved)?
    {
        if (protect_credential_filenames && credential_filename(&path))
            || protected
                .iter()
                .any(|root| path_is_within(root, &path, case_insensitive))
        {
            return Err(SandboxDenial {
                code: "UNREADABLE_PATH",
                reason: format!("{} is protected by the sandbox read policy", path.display()),
            });
        }
    }
    Ok(())
}

fn credential_filename(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let name = name.as_encoded_bytes();
    name.eq_ignore_ascii_case(b".env")
        || name.last_chunk::<4>().is_some_and(|suffix| {
            suffix.eq_ignore_ascii_case(b".pem") || suffix.eq_ignore_ascii_case(b".key")
        })
}

#[cfg(all(test, unix))]
#[path = "unreadable/tests.rs"]
mod tests;
