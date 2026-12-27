//! Local, bounded reads shared by preview and send. Resolve the path again
//! for a send, even when a matching preview is still visible.
use super::*;
use kiana_policy::{PermissionDecision, PermissionRequest};
use kiana_sandbox::ToolInput;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    path::PathBuf,
    time::{Duration, Instant},
};

pub(super) const BYTES: u64 = 256 * 1024;
pub(super) const LINES: usize = 2000;
pub(super) const MAX_SELECTION: usize = 32 * 1024;

pub(super) struct Source {
    pub lines: Vec<String>,
    pub clipped: bool,
}

impl Source {
    pub fn range(&self, start: usize, end: usize) -> Result<String, String> {
        let lines = self
            .lines
            .get(start..=end)
            .filter(|s| !s.is_empty())
            .ok_or("请选择有效行号。")?;
        let text = lines.join("\n");
        if crate::terminal_ui::clean(&text) != text.replace('\t', "  ") {
            return Err("选区包含无法安全显示的控制字符。".into());
        }
        if text.len() > MAX_SELECTION {
            return Err("每次最多引用 32 KiB，请缩小选区。".into());
        }
        Ok(text)
    }
}

#[derive(Clone)]
pub(in crate::agent_tui) struct Reference {
    pub token: String,
    pub relative: String,
    pub start: usize,
    pub end: usize,
    pub fingerprint: [u8; 32],
}
impl Reference {
    pub fn new(relative: &str, start: usize, end: usize, text: &str) -> Self {
        let token = format!("@{relative}:{}-{}", start + 1, end + 1);
        let token = if token.contains(char::is_whitespace) {
            format!("\"{token}\"")
        } else {
            token
        };
        Self {
            token,
            relative: relative.into(),
            start,
            end,
            fingerprint: Sha256::digest(text).into(),
        }
    }

    pub fn included(&self, text: &str) -> bool {
        text.match_indices(&self.token).any(|(i, _)| {
            (i == 0 || text[..i].ends_with(char::is_whitespace))
                && text[i + self.token.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || "。，,！？?!".contains(c))
        })
    }
}

/// Filter only ancestors of the requested file. This retains the same
/// ignore semantics as filename completion without walking other subtrees.
fn visible(root: &Path, full: &Path) -> bool {
    let target = full.to_path_buf();
    let since = Instant::now();
    ignore::WalkBuilder::new(root)
        .require_git(false)
        .follow_links(false)
        .hidden(false)
        .filter_entry(move |entry| target.starts_with(entry.path()))
        .build()
        .take(512)
        .take_while(|_| since.elapsed() < Duration::from_secs(2))
        .flatten()
        .any(|e| e.path() == full && e.file_type().is_some_and(|t| t.is_file()))
}

pub(super) fn validate(relative: &str) -> Result<(), String> {
    if relative.is_empty()
        || relative.starts_with(['~', '/'])
        || relative.contains(['\\', '"', ':'])
        || relative.chars().any(char::is_control)
        || crate::terminal_ui::clean(relative) != relative
        || relative.split('/').any(|s| {
            matches!(
                s,
                "" | "."
                    | ".."
                    | ".git"
                    | ".kiana"
                    | "node_modules"
                    | "target"
                    | ".venv"
                    | "__pycache__"
            )
        })
        || !Path::new(relative)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err("仅可预览项目内的普通文件。".into());
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn open(root: &Path, relative: &Path) -> std::io::Result<File> {
    use rustix::fs::{Mode, OFlags, openat};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut dir = rustix::fs::open(root, flags | OFlags::DIRECTORY, Mode::empty())?;
    let mut parts = relative.components();
    let last = parts.next_back().ok_or(std::io::ErrorKind::InvalidInput)?;
    for part in parts {
        dir = openat(
            &dir,
            part.as_os_str(),
            flags | OFlags::DIRECTORY,
            Mode::empty(),
        )?;
    }
    Ok(File::from(openat(
        &dir,
        last.as_os_str(),
        flags,
        Mode::empty(),
    )?))
}
#[cfg(not(unix))]
pub(super) fn open(root: &Path, relative: &Path) -> std::io::Result<File> {
    let path = root.join(relative);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        // Reject junctions as well as symlinks and open the final reparse
        // point itself if it was substituted after validation.
        for part in path.ancestors().take_while(|p| *p != root) {
            if part.symlink_metadata()?.file_attributes() & 0x400 != 0 {
                return Err(std::io::ErrorKind::PermissionDenied.into());
            }
        }
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(&path)?;
    if path.canonicalize()? != path {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

pub(super) fn checked_path(
    session: &AgentSession,
    root: &Path,
    relative: &str,
) -> Result<PathBuf, String> {
    validate(relative)?;
    if !session.settings_manager().is_project_trusted() {
        return Err("项目未信任，请先用 /trust 确认。".into());
    }
    let full = root.join(relative);
    if !visible(root, &full) || !full.canonicalize().is_ok_and(|p| p == full) {
        return Err("文件已被忽略、位于项目外或不可用。".into());
    }
    let request = PermissionRequest::from_tool_call("read", &json!({"path":full}), root);
    if !matches!(
        session.permission_evaluator()(&request),
        Some(PermissionDecision::Allow { .. }) | None
    ) || !session
        .execution_policy()
        .resolve(
            "read",
            &ToolInput::FileRead {
                paths: std::slice::from_ref(&full),
            },
        )
        .is_allowed()
    {
        return Err("当前读取权限不允许预览。".into());
    }
    Ok(full)
}

pub(super) fn read(session: &AgentSession, cwd: &str, relative: &str) -> Result<Source, String> {
    let root = Path::new(cwd)
        .canonicalize()
        .map_err(|_| "无法打开项目目录。")?;
    checked_path(session, &root, relative)?;
    let file = open(&root, Path::new(relative)).map_err(|_| "无法打开此文件。")?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err("只支持普通文件。".into());
    }
    let mut bytes = Vec::new();
    file.take(BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "读取预览失败。")?;
    let mut clipped = bytes.len() > BYTES as usize;
    if bytes.contains(&0) {
        return Err("二进制文件不预览。".into());
    }
    if clipped {
        let stop = bytes[..BYTES as usize]
            .iter()
            .rposition(|b| *b == b'\n')
            .ok_or("第一行超过 256 KiB，无法预览。")?;
        bytes.truncate(stop + 1);
    }
    let text = String::from_utf8(bytes).map_err(|_| "仅预览 UTF-8 文本。")?;
    let mut iter = text.lines();
    let lines = iter.by_ref().take(LINES).map(str::to_owned).collect();
    clipped |= iter.next().is_some();
    Ok(Source { lines, clipped })
}

pub(super) fn expand(
    session: &AgentSession,
    cwd: &str,
    refs: Vec<Reference>,
    mut text: String,
) -> Result<String, String> {
    let mut total = 0;
    for reference in refs {
        let source = read(session, cwd, &reference.relative)?;
        let slice = source.range(reference.start, reference.end)?;
        if <[u8; 32]>::from(Sha256::digest(slice.as_bytes())) != reference.fingerprint {
            return Err(format!(
                "{} 所选内容已变化，请重新核对后引用。",
                reference.relative
            ));
        }
        total += slice.len();
        if total > MAX_SELECTION {
            return Err("本条消息最多附带 32 KiB 代码。".into());
        }
        text.push_str(&format!(
            "\n\n--- {} ---\n{slice}\n--- 引用结束 ---",
            reference.token
        ));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_must_stay_inside_the_project_and_ignore_files_apply() {
        for path in [
            "..",
            "../a",
            "foo/../a",
            "C:\\other",
            "~/foo",
            "/root",
            "a/.git/config",
            "a/.kiana/settings.json",
            "src/\x1b[31m",
        ] {
            assert!(validate(path).is_err(), "{path}");
        }
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        std::fs::create_dir(base.join("src")).unwrap();
        std::fs::write(base.join(".gitignore"), "*.local\n").unwrap();
        std::fs::write(base.join("src/.ignore"), "/hidden.txt\n").unwrap();
        for filename in ["src/x.rs", "src/x.local", "src/hidden.txt"] {
            let full = base.join(filename);
            std::fs::write(&full, "ok").unwrap();
            assert_eq!(visible(base, &full), filename == "src/x.rs");
        }
    }

    #[cfg(unix)]
    #[test]
    fn no_follow_also_covers_parent_components() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let other = tempfile::tempdir().unwrap();
        let file = other.path().join("x");
        std::fs::write(&file, "outside").unwrap();
        std::os::unix::fs::symlink(other.path(), base.join("dir")).unwrap();
        std::os::unix::fs::symlink(&file, base.join("file")).unwrap();
        assert!(open(base, Path::new("dir/x")).is_err());
        assert!(open(base, Path::new("file")).is_err());
    }

    #[test]
    fn quoted_reference_is_not_a_substring_match() {
        let reference = Reference::new("src/my file.rs", 9, 19, "checked");
        assert!(reference.included("see \"@src/my file.rs:10-20\" now"));
        assert!(!reference.included("see \"@src/my file.rs:10-20\"extra"));
        let simple = Reference::new("x", 0, 0, "checked");
        assert!(!simple.included("@x:1-10"));
        assert!(!simple.included("a@x:1-1"));
    }

    #[test]
    fn range_returns_only_the_selected_lines_within_the_limit() {
        let source = Source {
            lines: vec!["a".into(), "b".into(), "c".into()],
            clipped: false,
        };
        assert_eq!(source.range(1, 2).unwrap(), "b\nc");
        assert_eq!(source.range(0, 3).unwrap_err(), "请选择有效行号。");
        assert_eq!(source.range(1, 0).unwrap_err(), "请选择有效行号。");
        let wide = Source {
            lines: vec!["x".repeat(MAX_SELECTION + 1)],
            clipped: false,
        };
        assert_eq!(
            wide.range(0, 0).unwrap_err(),
            "每次最多引用 32 KiB，请缩小选区。"
        );
        let control = Source {
            lines: vec!["a\u{1b}[31m".into()],
            clipped: false,
        };
        assert_eq!(
            control.range(0, 0).unwrap_err(),
            "选区包含无法安全显示的控制字符。"
        );
    }
}
