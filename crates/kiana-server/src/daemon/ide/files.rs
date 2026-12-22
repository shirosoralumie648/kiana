//! Workspace-scoped file reads, mutations, and previews for the IDE.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use hyper::StatusCode;
#[cfg(not(target_os = "linux"))]
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_session::subagent::result::sha256_hex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::event_feed::{EventChannel, EventFeed};

use super::paths::{Directory, is_git_metadata, relative_path, resolve, resolve_entry, wire_path};
use super::{IdeError, Space};

pub(super) const MAX_PREVIEW: usize = 1024 * 1024;
const HASH_CHUNK: usize = 256 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WriteFile {
    path: String,
    content: String,
    expected_etag: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileOp {
    op: Operation,
    path: String,
    to_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Mkdir,
    Create,
    Rename,
    Delete,
}

impl Operation {
    fn name(&self) -> &'static str {
        match self {
            Self::Mkdir => "mkdir",
            Self::Create => "create",
            Self::Rename => "rename",
            Self::Delete => "delete",
        }
    }
}

pub(super) struct DiskFile {
    pub(super) content: String,
    pub(super) encoding: &'static str,
    eol: &'static str,
    pub(super) etag: String,
    size: u64,
    pub(super) truncated: bool,
}

pub(super) fn read(root: &Path, path: &str) -> Result<Value, IdeError> {
    let relative = file_path(path)?;
    let (_directory, anchored) = Directory::entry(&resolve(root, &relative, false)?)?;
    let disk = DiskFile::read(&anchored)?;
    Ok(json!({
        "path": wire_path(&relative),
        "content": disk.content,
        "encoding": disk.encoding,
        "eol": disk.eol,
        "etag": disk.etag,
        "language_id": language_id(&relative),
        "size_bytes": disk.size,
        "truncated": disk.truncated,
        "agent_hunks": [],
    }))
}

pub(super) fn preview_text(root: &Path, path: &str, budget: usize) -> Option<String> {
    let relative = relative_path(path).ok()?;
    let (_directory, anchored) = Directory::entry(&resolve(root, &relative, false).ok()?).ok()?;
    let file = open_regular(&anchored).ok()?;
    let limit = budget.min(MAX_PREVIEW) as u64;
    if file.metadata().ok()?.len() > limit {
        return None;
    }
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= limit && !data.contains(&0))
        .then(|| String::from_utf8(data).ok())
        .flatten()
}

pub(super) fn write(
    space: &Space,
    request: WriteFile,
    feed: &EventFeed,
) -> Result<Value, IdeError> {
    let relative = file_path(&request.path)?;
    let target = resolve(&space.root, &relative, false)?;
    if request.expected_etag.is_empty() {
        return Err(IdeError::invalid("An expected ETag is required"));
    }
    let (directory, anchored) = Directory::entry(&target)?;
    let disk = DiskFile::read(&anchored)?;
    if disk.etag != request.expected_etag {
        return Err(conflict(&disk));
    }
    if disk.truncated || request.content.len() > MAX_PREVIEW {
        return Err(IdeError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "E_FILE_TOO_LARGE",
            "The file exceeds the editing limit",
        ));
    }
    if disk.encoding != "utf-8" {
        return Err(IdeError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "E_FILE_ENCODING",
            "The file is not valid UTF-8",
        ));
    }
    // Check the path again before publishing to avoid following a changed symlink.
    if resolve(&space.root, &relative, false)? != target {
        return Err(IdeError::outside());
    }
    replace_file(
        &directory,
        &anchored,
        request.content.as_bytes(),
        &disk.etag,
    )?;
    let etag = etag(request.content.as_bytes());
    publish(feed, space, "write", &relative, None, Some(&etag));
    Ok(json!({ "etag": etag }))
}

pub(super) fn operate(space: &Space, request: FileOp, feed: &EventFeed) -> Result<Value, IdeError> {
    let relative = file_path(&request.path)?;
    let destination = request.to_path.as_deref().map(file_path).transpose()?;
    if matches!(request.op, Operation::Rename) != destination.is_some() {
        return Err(IdeError::invalid("Only rename requires a destination path"));
    }
    let allow_missing = matches!(request.op, Operation::Mkdir | Operation::Create);
    let original = resolve_entry(&space.root, &relative, allow_missing)?;
    let (_source_dir, source) = Directory::entry(&original)?;
    match request.op {
        Operation::Mkdir => fs::create_dir(&source)?,
        Operation::Create => {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&source)?;
        }
        Operation::Rename => {
            let to = destination.as_deref().expect("rename destination");
            let (_target_dir, target) = Directory::entry(&resolve_entry(&space.root, to, true)?)?;
            rename_entry(&source, &target)?;
        }
        Operation::Delete => delete_entry(&original, &source)?,
    }
    let new_etag = matches!(request.op, Operation::Create).then(|| etag(b""));
    publish(
        feed,
        space,
        request.op.name(),
        &relative,
        destination.as_deref(),
        new_etag.as_deref(),
    );
    Ok(json!({ "ok": true }))
}

fn delete_entry(original: &Path, source: &Path) -> Result<(), IdeError> {
    let metadata = source.symlink_metadata()?;
    if metadata.is_dir() {
        protect_nested_repositories(original)?;
        // This operation removes symlinks as entries and never descends through them.
        fs::remove_dir_all(source)?;
    } else {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileTypeExt;
            if metadata.file_type().is_symlink_dir() {
                fs::remove_dir(source)?;
                return Ok(());
            }
        }
        fs::remove_file(source)?;
    }
    Ok(())
}

fn protect_nested_repositories(root: &Path) -> Result<(), IdeError> {
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let anchored = Directory::pin(&directory)?;
        for entry in fs::read_dir(anchored.path())? {
            let entry = entry?;
            let name = entry.file_name();
            if is_git_metadata(&name) {
                return Err(IdeError::outside());
            }
            if entry.file_type()?.is_dir() {
                directories.push(directory.join(name));
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn rename_entry(source: &Path, target: &Path) -> Result<(), IdeError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let source = CString::new(source.as_os_str().as_bytes()).map_err(|_| IdeError::outside())?;
    let target = CString::new(target.as_os_str().as_bytes()).map_err(|_| IdeError::outside())?;
    // SAFETY: both arguments are live C strings, anchored by their callers.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error().into())
    }
}

#[cfg(not(target_os = "linux"))]
fn rename_entry(source: &Path, target: &Path) -> Result<(), IdeError> {
    match target.symlink_metadata() {
        Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists).into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    fs::rename(source, target)?;
    Ok(())
}

pub(super) fn conflict(disk: &DiskFile) -> IdeError {
    IdeError {
        status: StatusCode::CONFLICT,
        body: json!({"code": "E_ETAG_CONFLICT", "disk_content": disk.content, "disk_etag": disk.etag}),
    }
}

pub(super) fn replace_file(
    directory: &Directory,
    target: &Path,
    bytes: &[u8],
    expected_etag: &str,
) -> Result<(), IdeError> {
    replace_file_with_mode(directory, target, bytes, expected_etag, None)
}

#[cfg(target_os = "linux")]
pub(super) fn replace_file_with_mode(
    directory: &Directory,
    target: &Path,
    bytes: &[u8],
    expected_etag: &str,
    permissions: Option<fs::Permissions>,
) -> Result<(), IdeError> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt;

    let parent = File::open(directory.path())?;
    let permissions = match permissions {
        Some(permissions) => permissions,
        None => open_regular(target)?.metadata()?.permissions(),
    };
    let temporary = directory
        .path()
        .join(format!(".kiana-save-{}", uuid::Uuid::new_v4()));
    let mut staged = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    let result = (|| {
        staged.write_all(bytes)?;
        staged.set_permissions(permissions)?;
        staged.sync_all()?;
        let current = DiskFile::read(target)?;
        if current.etag != expected_etag {
            return Err(conflict(&current));
        }
        fs::rename(&temporary, target)?;
        parent.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(not(target_os = "linux"))]
pub(super) fn replace_file_with_mode(
    _directory: &Directory,
    target: &Path,
    bytes: &[u8],
    expected_etag: &str,
    permissions: Option<fs::Permissions>,
) -> Result<(), IdeError> {
    let current = DiskFile::read(target)?;
    if current.etag != expected_etag {
        return Err(conflict(&current));
    }
    write_atomic(target, bytes, AtomicWriteMode::ProjectShared)?;
    if let Some(permissions) = permissions {
        fs::set_permissions(target, permissions)?;
    }
    Ok(())
}

pub(super) fn file_path(path: &str) -> Result<PathBuf, IdeError> {
    let path = relative_path(path)?;
    if path.as_os_str().is_empty() {
        return Err(IdeError::invalid(
            "A workspace-relative file path is required",
        ));
    }
    Ok(path)
}

pub(super) fn publish(
    feed: &EventFeed,
    space: &Space,
    op: &str,
    path: &Path,
    destination: Option<&Path>,
    etag: Option<&str>,
) {
    let mut data = json!({ "space_id": space.id, "path": wire_path(path), "op": op });
    if let Some(destination) = destination {
        data["to_path"] = Value::String(wire_path(destination));
    }
    if let Some(etag) = etag {
        data["etag"] = Value::String(etag.to_owned());
    }
    let _ = feed.publish(EventChannel::Durable, "workspace.fs_changed", &data);
}

pub(super) fn publish_agent(
    feed: &EventFeed,
    space: &Space,
    path: &str,
    op: &str,
    etag: Option<&str>,
) {
    let mut data = json!({ "space_id": space.id, "path": path, "op": op, "source": "agent" });
    if let Some(etag) = etag {
        data["etag"] = Value::String(etag.to_owned());
    }
    let _ = feed.publish(EventChannel::Durable, "workspace.fs_changed", &data);
}

impl DiskFile {
    pub(super) fn read(path: &Path) -> Result<Self, IdeError> {
        let mut file = open_regular(path)?;
        let before = file.metadata()?;
        let mut preview = Vec::new();
        let limit = u64::try_from(MAX_PREVIEW).expect("preview limit fits u64");
        (&mut file).take(limit + 1).read_to_end(&mut preview)?;
        let truncated = preview.len() > MAX_PREVIEW;
        let (etag, size) = if truncated {
            digest_large(&mut file, &preview)?
        } else {
            (
                etag(&preview),
                u64::try_from(preview.len()).expect("preview length fits u64"),
            )
        };
        let after = file.metadata()?;
        if before.len() != size
            || after.len() != size
            || before.modified().ok() != after.modified().ok()
        {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_FILE_CHANGED",
                "File changed while it was being read",
            ));
        }
        preview.truncate(MAX_PREVIEW);
        let (content, encoding) = decode_preview(&preview, truncated);
        let eol = if content.contains("\r\n") {
            "crlf"
        } else {
            "lf"
        };
        Ok(Self {
            content,
            encoding,
            eol,
            etag,
            size,
            truncated,
        })
    }
}

pub(super) fn open_regular(path: &Path) -> Result<File, IdeError> {
    if !path.symlink_metadata()?.is_file() {
        return Err(IdeError::invalid("Path does not designate a regular file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(IdeError::invalid("Path does not designate a regular file"));
    }
    Ok(file)
}

fn decode_preview(preview: &[u8], truncated: bool) -> (String, &'static str) {
    match std::str::from_utf8(preview) {
        Ok(content) => (content.to_owned(), "utf-8"),
        Err(error) if truncated && error.error_len().is_none() => (
            String::from_utf8_lossy(&preview[..error.valid_up_to()]).into_owned(),
            "utf-8",
        ),
        Err(_) => (String::from_utf8_lossy(preview).into_owned(), "utf-8-lossy"),
    }
}

pub(super) fn etag(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

fn digest_large(reader: &mut File, prefix: &[u8]) -> io::Result<(String, u64)> {
    // Large read-only previews still carry a strong revision for the entire file.
    // Chain fixed-size SHA-256 block digests without retaining the remaining bytes.
    let mut digest = sha256_hex(prefix);
    let mut size = prefix.len() as u64;
    let mut block = Vec::with_capacity(HASH_CHUNK);
    loop {
        block.clear();
        reader.take(HASH_CHUNK as u64).read_to_end(&mut block)?;
        if block.is_empty() {
            break;
        }
        size += block.len() as u64;
        digest = sha256_hex(format!("{digest}:{}", sha256_hex(&block)).as_bytes());
    }
    Ok((format!("sha256-chained:{digest}"), size))
}

fn language_id(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "rs" => Some("rust"),
        "js" | "mjs" | "cjs" | "jsx" => Some("javascript"),
        "ts" | "tsx" => Some("typescript"),
        "py" => Some("python"),
        "go" => Some("go"),
        "c" | "h" => Some("c"),
        "cc" | "cpp" | "cxx" | "hpp" => Some("cpp"),
        "java" => Some("java"),
        "css" => Some("css"),
        "html" | "htm" => Some("html"),
        "json" => Some("json"),
        "jsonc" => Some("jsonc"),
        "yaml" | "yml" => Some("yaml"),
        "toml" => Some("toml"),
        "sh" | "bash" | "zsh" => Some("shell"),
        "md" => Some("markdown"),
        "xml" => Some("xml"),
        "sql" => Some("sql"),
        "txt" => Some("plaintext"),
        _ => None,
    }
}
