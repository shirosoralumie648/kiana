use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

#[derive(Debug)]
pub(super) struct PersistedText {
    pub path: PathBuf,
    pub in_workspace: bool,
}

pub(super) struct PersistedFilesGuard {
    pub registry: Arc<Mutex<Vec<PathBuf>>>,
    pub keep: bool,
}

impl Drop for PersistedFilesGuard {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        let mut paths = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        for p in paths.drain(..) {
            let _ = fs::remove_file(p);
        }
    }
}

pub(super) struct PersistRequest {
    pub text: String,
    pub final_url: String,
    pub content_type: String,
    pub cwd: PathBuf,
    pub fallback_base: Option<PathBuf>,
    pub session_tag: Option<String>,
    pub signal: Option<CancellationToken>,
    pub registry: Arc<Mutex<Vec<PathBuf>>>,
}

#[derive(Default)]
pub(super) struct PersistHooks {
    pub before_rename: Option<Box<dyn FnOnce() + Send>>,
    pub after_rename: Option<Box<dyn FnOnce() + Send>>,
}

fn aborted() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Operation aborted")
}

fn is_cancelled(signal: &Option<CancellationToken>) -> bool {
    signal.as_ref().is_some_and(|s| s.is_cancelled())
}

fn is_abort(signal: &Option<CancellationToken>, err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::Interrupted || is_cancelled(signal)
}

fn set_dir_private(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Returns `Ok(true)` for an existing real directory, `Ok(false)` when absent,
/// and an error for symlinks or non-directory entries so callers never follow them.
fn dir_status(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(md) if md.file_type().is_symlink() || !md.is_dir() => Err(io::Error::other(format!(
            "refusing non-directory or symlink path: {}",
            path.display()
        ))),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn create_real_subdir(parent: &Path, dir: &Path, private: bool) -> io::Result<()> {
    if !dir_status(parent)? {
        return Err(io::Error::other("parent directory is missing"));
    }
    if !dir_status(dir)? {
        let mut builder = DirBuilder::new();
        builder.recursive(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(dir) {
            Ok(()) => {
                if private {
                    set_dir_private(dir)?;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    if !dir_status(dir)? {
        return Err(io::Error::other("created path is not a real directory"));
    }
    Ok(())
}

#[cfg(unix)]
fn same_opened_file(file: &File, md: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    file.metadata()
        .map(|fm| fm.dev() == md.dev() && fm.ino() == md.ino())
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn same_opened_file(file: &File, _md: &fs::Metadata) -> bool {
    file.metadata().map(|m| m.is_file()).unwrap_or(false)
}

/// Write `.gitignore` with exact `*\n` content without ever following a symlink.
fn write_gitignore(dir: &Path) -> io::Result<()> {
    let path = dir.join(".gitignore");
    for _ in 0..3 {
        match fs::symlink_metadata(&path) {
            Ok(md) => {
                if md.file_type().is_symlink() || !md.is_file() {
                    return Err(io::Error::other(
                        ".gitignore is a symlink or not a regular file",
                    ));
                }
                let mut file = OpenOptions::new().write(true).open(&path)?;
                if !same_opened_file(&file, &md) {
                    continue;
                }
                file.set_len(0)?;
                file.write_all(b"*\n")?;
                file.sync_all()?;
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut opts = OpenOptions::new();
                opts.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                match opts.open(&path) {
                    Ok(mut file) => {
                        file.write_all(b"*\n")?;
                        file.sync_all()?;
                        return Ok(());
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(".gitignore changed concurrently"))
}

pub(super) fn session_dir_name(tag: Option<&str>) -> String {
    let cleaned: String = tag
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(48)
        .collect();
    if cleaned.is_empty() {
        format!("proc-{}", std::process::id())
    } else {
        format!("s-{cleaned}")
    }
}

fn session_dir_in(base: &Path, session_tag: Option<&str>) -> io::Result<PathBuf> {
    let dir = base.join(session_dir_name(session_tag));
    create_real_subdir(base, &dir, true)?;
    let canonical = fs::canonicalize(&dir)?;
    if !canonical.starts_with(base) {
        return Err(io::Error::other("session directory escapes base directory"));
    }
    Ok(canonical)
}

fn workspace_base_dir(cwd: &Path) -> io::Result<PathBuf> {
    let real_cwd = fs::canonicalize(cwd)?;
    if !dir_status(&real_cwd)? {
        return Err(io::Error::other(
            "working directory is not a real directory",
        ));
    }
    let kiana_dir = real_cwd.join(".kiana");
    let kiana_existed = dir_status(&kiana_dir)?;
    create_real_subdir(&real_cwd, &kiana_dir, !kiana_existed)?;
    let web_dir = kiana_dir.join("web-fetch");
    create_real_subdir(&kiana_dir, &web_dir, true)?;
    write_gitignore(&web_dir)?;
    let canonical = fs::canonicalize(&web_dir)?;
    if !canonical.starts_with(&real_cwd) {
        return Err(io::Error::other("web-fetch directory escapes workspace"));
    }
    Ok(canonical)
}

fn fallback_base_dir(fallback_base: &Path) -> io::Result<PathBuf> {
    let real_fb = fs::canonicalize(fallback_base)?;
    if !dir_status(&real_fb)? {
        return Err(io::Error::other("fallback base is not a real directory"));
    }
    let fallback_dir = real_fb.join("kiana-web-fetch");
    create_real_subdir(&real_fb, &fallback_dir, true)?;
    write_gitignore(&fallback_dir)?;
    let canonical = fs::canonicalize(&fallback_dir)?;
    if !canonical.starts_with(&real_fb) {
        return Err(io::Error::other("fallback directory escapes fallback base"));
    }
    Ok(canonical)
}

fn sanitize_host(final_url: &str) -> String {
    let raw = url::Url::parse(final_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default()
        .to_lowercase();
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-'))
        .take(40)
        .collect();
    if cleaned.is_empty() {
        "page".to_string()
    } else {
        cleaned
    }
}

pub(super) fn prune_old_files(dir: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, Option<std::time::SystemTime>)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("web-fetch-") || !(name.ends_with(".md") || name.ends_with(".txt")) {
            continue;
        }
        if let Ok(md) = fs::symlink_metadata(&path)
            && md.file_type().is_file()
        {
            files.push((path, md.len(), md.modified().ok()));
        }
    }
    files.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    let keep_len = fs::metadata(keep).map(|m| m.len()).unwrap_or(0);
    let mut count = 1usize;
    let mut total_bytes = keep_len;
    for (path, len, _) in files {
        if path == keep {
            continue;
        }
        if count < 64 && total_bytes.saturating_add(len) <= 256 * 1024 * 1024 {
            count += 1;
            total_bytes += len;
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

fn write_tmp_file(tmp_path: &Path, text: &str) -> io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| -> io::Result<()> {
        let mut file = opts.open(tmp_path)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp_path);
    }
    result
}

fn write_and_rename_in(
    req: &PersistRequest,
    dir: &Path,
    before: &mut Option<Box<dyn FnOnce() + Send>>,
    after: &mut Option<Box<dyn FnOnce() + Send>>,
) -> io::Result<PersistedText> {
    if is_cancelled(&req.signal) {
        return Err(aborted());
    }
    let uuid = kiana_ai::utils::uuid::uuidv7(None).map_err(io::Error::other)?;
    let host = sanitize_host(&req.final_url);
    let ct = req.content_type.to_ascii_lowercase();
    let ext = if ct.contains("text/plain") && !ct.contains("markdown") {
        "txt"
    } else {
        "md"
    };
    let target = dir.join(format!("web-fetch-{host}-{uuid}.{ext}"));
    let tmp_path = dir.join(format!(".tmp-{uuid}.part"));
    write_tmp_file(&tmp_path, &req.text)?;

    if is_cancelled(&req.signal) {
        let _ = fs::remove_file(&tmp_path);
        return Err(aborted());
    }
    if let Some(hook) = before.take() {
        hook();
    }
    if is_cancelled(&req.signal) {
        let _ = fs::remove_file(&tmp_path);
        return Err(aborted());
    }
    if let Err(e) = fs::rename(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    let in_workspace = fs::canonicalize(&req.cwd)
        .map(|real_cwd| dir.starts_with(real_cwd))
        .unwrap_or(false);
    req.registry
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(target.clone());

    if let Some(hook) = after.take() {
        hook();
    }
    if is_cancelled(&req.signal) {
        let _ = fs::remove_file(&target);
        let mut paths = req.registry.lock().unwrap_or_else(|e| e.into_inner());
        paths.retain(|p| p != &target);
        return Err(aborted());
    }
    prune_old_files(dir, &target);
    Ok(PersistedText {
        path: target,
        in_workspace,
    })
}

pub(super) async fn persist_text_content(req: PersistRequest) -> io::Result<PersistedText> {
    persist_text_content_with_hooks(req, None).await
}

pub(super) async fn persist_text_content_with_hooks(
    req: PersistRequest,
    hooks: Option<PersistHooks>,
) -> io::Result<PersistedText> {
    tokio::task::spawn_blocking(move || {
        let PersistHooks {
            mut before_rename,
            mut after_rename,
        } = hooks.unwrap_or_default();
        if is_cancelled(&req.signal) {
            return Err(aborted());
        }
        let first_err = match workspace_base_dir(&req.cwd)
            .and_then(|base| session_dir_in(&base, req.session_tag.as_deref()))
            .and_then(|dir| write_and_rename_in(&req, &dir, &mut before_rename, &mut after_rename))
        {
            Ok(saved) => return Ok(saved),
            Err(e) if is_abort(&req.signal, &e) => return Err(aborted()),
            Err(e) => e.to_string(),
        };
        let fallback_base = req.fallback_base.clone().unwrap_or_else(std::env::temp_dir);
        match fallback_base_dir(&fallback_base)
            .and_then(|base| session_dir_in(&base, req.session_tag.as_deref()))
            .and_then(|dir| write_and_rename_in(&req, &dir, &mut before_rename, &mut after_rename))
        {
            Ok(saved) => Ok(saved),
            Err(e) if is_abort(&req.signal, &e) => Err(aborted()),
            Err(e) => Err(io::Error::other(format!(
                "workspace save failed ({first_err}); fallback save failed ({e})"
            ))),
        }
    })
    .await
    .map_err(io::Error::other)?
}
