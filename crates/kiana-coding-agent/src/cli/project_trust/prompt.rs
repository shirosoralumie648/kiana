//! Localized presentation for the built-in trust prompt. The trust resolver
//! still receives the exact opaque option it supplied, including both updates
//! for a parent decision. Extension-defined selectors pass through unchanged.
use super::{ProjectTrustOptions, StartupSelectorOption, show_startup_selector};
use crate::cli::startup_ui::show_startup_selector_with_footer;
use kiana_config::trust::manager::{ProjectTrustOption, get_project_trust_options};
use kiana_config::trust::project_trust::format_project_trust_prompt;
use std::io::Read;
use std::path::Path;

pub(crate) enum Choice {
    Decision(ProjectTrustOption),
    Toggle,
    Detail,
}

fn display_path(path: &str) -> String {
    path.chars()
        .map(|ch| if ch.is_control() { '�' } else { ch })
        .collect()
}

// Open each component relative to a pinned directory descriptor; never follow symlinks.
#[cfg(unix)]
fn open_preview(root: &Path, relative: &str) -> Option<std::fs::File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    let mut directory = std::fs::File::open(root.canonicalize().ok()?).ok()?;
    let components: Vec<_> = Path::new(relative).components().collect();
    for (index, part) in components.iter().enumerate() {
        let std::path::Component::Normal(name) = part else {
            return None;
        };
        let name = CString::new(name.as_bytes()).ok()?;
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if index + 1 < components.len() {
                libc::O_DIRECTORY
            } else {
                0
            };
        // SAFETY: directory owns a live descriptor, name is NUL terminated, and a
        // successful openat returns a new descriptor owned by the resulting File.
        let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return None;
        }
        // SAFETY: openat returned a new descriptor and this File takes sole ownership.
        directory = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    Some(directory)
}

#[cfg(windows)]
fn open_preview(root: &Path, relative: &str) -> Option<std::fs::File> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::Component;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }
    let root = root.canonicalize().ok()?;
    let mut path = root.clone();
    for component in Path::new(relative).components() {
        let Component::Normal(name) = component else {
            return None;
        };
        path.push(name);
        if std::fs::symlink_metadata(&path).ok()?.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    // Open the reparse point itself; validate the opened handle before reading.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x0020_0000)
        .open(path)
        .ok()?;
    if file.metadata().ok()?.file_attributes() & 0x400 != 0 {
        return None;
    }
    let mut buffer = vec![0u16; 32768];
    // SAFETY: the file handle is live and the buffer has the advertised length.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    } as usize;
    if len == 0 || len >= buffer.len() {
        return None;
    }
    let actual = std::path::PathBuf::from(OsString::from_wide(&buffer[..len]));
    if !actual.starts_with(&root) {
        return None;
    }
    Some(file)
}

// Other platforms fail closed when safe handle validation is unavailable.
#[cfg(not(any(unix, windows)))]
fn open_preview(_root: &Path, _relative: &str) -> Option<std::fs::File> {
    None
}

fn read_preview(root: &Path, relative: &str) -> Option<String> {
    let file = open_preview(root, relative)?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 65536 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 65536 {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn safe_text(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    if [
        "secret",
        "token",
        "password",
        "api_key",
        "api-key",
        "apikey",
        "authorization",
        "bearer ",
        "private key",
        "sk-",
        "credential",
        "passwd",
        "access_key",
        "access-key",
    ]
    .iter()
    .any(|word| lower.contains(word))
        || (lower.contains("://") && lower.contains('@'))
    {
        return "[可能包含凭据，已隐藏]".into();
    }
    input
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                '�'
            } else {
                ch
            }
        })
        .collect()
}

fn preview(cwd: &str) -> String {
    let root = Path::new(cwd);
    let mut lines = Vec::new();
    for name in kiana_config::trust::manager::PROJECT_INSTRUCTION_FILE_CANDIDATES {
        if let Some(content) = read_preview(root, name) {
            lines.push(format!("项目指令 {name}："));
            lines.extend(
                content
                    .lines()
                    .take(3)
                    .map(|line| format!("  {}", safe_text(line))),
            );
            break;
        }
        if std::fs::symlink_metadata(root.join(name)).is_ok() {
            lines.push(format!("项目指令 {name} 无法安全预览，请自行核对。"));
            break;
        }
    }
    preview_settings(root, &mut lines);
    preview_mcp(root, &mut lines);
    if lines.is_empty() {
        lines.push("未发现可预览的项目文件。".into());
    }
    lines.push("预览仅覆盖项目目录内的常见文件；合并配置及其他资源请自行核对。".into());
    lines.join("\n")
}

fn preview_settings(root: &Path, lines: &mut Vec<String>) {
    if let Some(content) = read_preview(root, ".kiana/settings.json") {
        match serde_json::from_str::<serde_json::Value>(content.trim_start_matches('\u{feff}')) {
            Ok(serde_json::Value::Object(settings)) => {
                let keys = settings
                    .iter()
                    .map(|(k, v)| match v {
                        serde_json::Value::Bool(_)
                        | serde_json::Value::Number(_)
                        | serde_json::Value::Null => format!("{}={}", safe_text(k), v),
                        _ => safe_text(k),
                    })
                    .collect::<Vec<_>>()
                    .join("、");
                lines.push(format!("项目设置声明字段：{keys}"));
                if let Some(packages) = settings.get("packages").and_then(|v| v.as_array()) {
                    let valid = packages.iter().all(|item| {
                        item.as_str().is_some()
                            || item.as_object().is_some_and(|object| {
                                object
                                    .get("source")
                                    .is_some_and(|source| source.is_string())
                            })
                    });
                    if !valid {
                        lines.push("项目包配置包含无效条目，请检查文件。".into());
                    }
                    for package in packages.iter().filter(|_| valid) {
                        let source = package
                            .as_str()
                            .or_else(|| package.get("source").and_then(|v| v.as_str()));
                        if let Some(source) = source {
                            lines.push(format!(
                                "项目包来源：{}（按来源和安装状态处理）",
                                safe_text(source)
                            ));
                        }
                    }
                }
            }
            _ => lines.push("项目设置无法预览，请检查文件。".into()),
        }
    } else if std::fs::symlink_metadata(root.join(".kiana/settings.json")).is_ok()
        || std::fs::symlink_metadata(root.join(".kiana")).is_ok_and(|m| m.file_type().is_symlink())
    {
        lines.push("项目设置可能无法安全预览，请自行核对。".into());
    }
}

fn preview_mcp(root: &Path, lines: &mut Vec<String>) {
    if let Some(content) = read_preview(root, ".kiana/mcp.json") {
        match serde_json::from_str::<serde_json::Value>(content.trim_start_matches('\u{feff}')) {
            Ok(value) => {
                if let Some(servers) = value.get("mcpServers").and_then(|v| v.as_object()) {
                    for (name, server) in servers.iter() {
                        if server.as_object().is_some_and(|v| {
                            !v.contains_key("command")
                                && !v.contains_key("url")
                                && !v.contains_key("type")
                        }) {
                            lines.push(format!(
                                "MCP {}：项目覆盖项，需核对全局配置",
                                safe_text(name)
                            ));
                            continue;
                        }
                        let Ok(config) =
                            kiana_core::mcp_servers::validate_mcp_server_config(name, server)
                        else {
                            lines
                                .push(format!("MCP {}：配置无效，不会按此条启动", safe_text(name)));
                            continue;
                        };
                        if config.base().enabled == Some(false) {
                            continue;
                        }
                        if let kiana_core::mcp_servers::McpServerConfig::Stdio(config) = config {
                            let mut parts = vec![safe_text(&config.command)];
                            if let Some(args) = &config.args {
                                let mut hide_next = false;
                                for arg in args.iter() {
                                    let rendered = safe_text(arg);
                                    let hide = hide_next;
                                    hide_next = rendered == "[可能包含凭据，已隐藏]"
                                        && arg.starts_with('-')
                                        && !arg.contains('=');
                                    parts.push(if hide {
                                        "[可能包含凭据，已隐藏]".into()
                                    } else {
                                        format!("{:?}", rendered)
                                    });
                                }
                            }
                            lines.push(format!(
                                "项目 MCP {}：{}（可能被本机配置覆盖）",
                                safe_text(name),
                                parts.join(" ")
                            ));
                        } else {
                            lines.push(format!(
                                "项目 MCP {}：远程服务（可能被本机配置覆盖）",
                                safe_text(name)
                            ));
                        }
                    }
                }
            }
            Err(_) => lines.push("项目 MCP 配置无法预览，请检查文件。".into()),
        }
    } else if std::fs::symlink_metadata(root.join(".kiana/mcp.json")).is_ok()
        || std::fs::symlink_metadata(root.join(".kiana")).is_ok_and(|m| m.file_type().is_symlink())
    {
        lines.push("项目 MCP 配置可能无法安全预览，请自行核对。".into());
    }
}

fn summary(text: &str) -> String {
    let mut lines: Vec<String> = text
        .lines()
        .take(5)
        .map(|line| {
            if line.chars().count() > 60 {
                format!("{}…", line.chars().take(60).collect::<String>())
            } else {
                line.into()
            }
        })
        .collect();
    lines.push("完整预览请选择“查看详情”。".into());
    lines.join("\n")
}

fn detail_pages(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            lines.push(String::new());
        }
        for chunk in chars.chunks(18) {
            lines.push(chunk.iter().collect::<String>());
        }
    }
    if lines.is_empty() {
        lines.push("没有预览内容。".into());
    }
    lines.chunks(4).map(|page| page.join("\n")).collect()
}

async fn show_details(settings: &kiana_config::settings::SettingsManager, cwd: &str) {
    let pages = detail_pages(&preview(cwd));
    let mut index = 0;
    loop {
        let title = format!(
            "项目内容详情 · {}/{}\n{}",
            index + 1,
            pages.len(),
            pages[index]
        );
        let mut options = vec![StartupSelectorOption {
            label: "返回".into(),
            value: 0i8,
        }];
        if index + 1 < pages.len() {
            options.push(StartupSelectorOption {
                label: "下一页".into(),
                value: 1,
            });
        }
        if index > 0 {
            options.push(StartupSelectorOption {
                label: "上一页".into(),
                value: -1,
            });
        }
        match show_startup_selector_with_footer(
            settings,
            &title,
            options,
            Some("↑↓ 选择  Enter 确认  Esc 返回"),
        )
        .await
        {
            Some(1) => index += 1,
            Some(-1) => index -= 1,
            _ => break,
        }
    }
}

pub(crate) fn title(cwd: &str) -> String {
    format!(
        "信任这个项目吗？\n{}\n\n{}\n\n信任后可加载项目指令、设置和 MCP，安装缺失的项目包并执行项目扩展。",
        display_path(cwd),
        summary(&preview(cwd))
    )
}

pub(crate) fn choices(cwd: &str, advanced: bool) -> Vec<StartupSelectorOption<Choice>> {
    let mut rows = Vec::new();
    for option in get_project_trust_options(cwd, true) {
        let label = match (advanced, option.trusted, option.updates.len()) {
            (false, true, 1) => "信任这个文件夹".into(),
            (false, true, 0) => "仅本次信任".into(),
            (false, false, 1) => "不信任".into(),
            (true, false, 0) => "仅本次不信任".into(),
            (true, true, 2) => {
                let Some(parent) = &option.saved_path else {
                    continue;
                };
                format!("信任父文件夹及其所有子文件夹（{}）", display_path(parent))
            }
            _ => continue,
        };
        rows.push(StartupSelectorOption {
            label,
            value: Choice::Decision(option),
        });
    }
    let toggle = StartupSelectorOption {
        label: if advanced { "返回" } else { "更多…" }.into(),
        value: Choice::Toggle,
    };
    if advanced {
        // Never make a parent-directory grant the first decision after Back.
        rows.sort_by_key(|o| matches!(&o.value, Choice::Decision(option) if option.trusted));
        rows.insert(0, toggle);
    } else {
        rows.push(toggle);
        rows.push(StartupSelectorOption {
            label: "查看详情".into(),
            value: Choice::Detail,
        });
    }
    rows
}

pub(super) async fn select(
    options: &ProjectTrustOptions,
    prompt: String,
    labels: Vec<String>,
) -> Option<String> {
    let settings = &options.settings_manager;
    let cwd = &options.cwd;
    if prompt != format_project_trust_prompt(cwd)
        || !get_project_trust_options(cwd, true)
            .iter()
            .map(|option| &option.label)
            .eq(labels.iter())
    {
        let entries = labels
            .into_iter()
            .map(|label| StartupSelectorOption {
                label: label.clone(),
                value: label,
            })
            .collect();
        return show_startup_selector(settings, &prompt, entries).await;
    }

    let mut advanced = false;
    loop {
        match show_startup_selector_with_footer(
            settings,
            &title(cwd),
            choices(cwd, advanced),
            Some("↑↓ 选择  Enter 确认  Esc / Ctrl+C 取消"),
        )
        .await?
        {
            Choice::Decision(option) => return Some(option.label),
            Choice::Toggle => advanced = !advanced,
            Choice::Detail => show_details(settings, cwd).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_shows_safe_project_content_and_ignores_disabled_servers() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".kiana")).unwrap();
        std::fs::write(
            dir.path().join("AGENTS.md"),
            "第一行\n第二行\n第三行\n第四行",
        )
        .unwrap();
        std::fs::write(
            dir.path().join(".kiana/settings.json"),
            r#"{"packages":["npm:example"],"quietStartup":true}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join(".kiana/mcp.json"), r#"{"mcpServers":{"demo":{"command":"node","args":["server.js","--token","secretvalue"]},"off":{"command":"disabled","enabled":false},"bad":{"command":"invalid","args":42}}}"#).unwrap();
        let text = preview(dir.path().to_str().unwrap());
        assert!(text.contains("第一行") && text.contains("第三行") && !text.contains("第四行"));
        assert!(
            text.contains("node") && text.contains("server.js") && text.contains("npm:example")
        );
        assert!(!text.contains("secretvalue") && !text.contains("disabled"));
        assert!(text.contains("配置无效") && !text.contains("：invalid"));
        assert!(!safe_text("\u{1b}[31m").contains('\u{1b}'));
        let advanced = choices(dir.path().to_str().unwrap(), true);
        assert_eq!(advanced[0].label, "返回");
        assert!(advanced.last().unwrap().label.contains("所有子文件夹"));
    }

    #[test]
    fn pages_keep_long_commands_and_late_arguments() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".kiana")).unwrap();
        let mut args: Vec<String> = (0..40).map(|n| format!("arg-{n:02}")).collect();
        args.extend(["--token".into(), "do-not-show".into()]);
        let config = serde_json::json!({"mcpServers":{"demo":{"command":"node","args":args}}});
        std::fs::write(dir.path().join(".kiana/mcp.json"), config.to_string()).unwrap();
        let text = preview(dir.path().to_str().unwrap());
        let pages = detail_pages(&text);
        let flattened = pages.join("").replace('\n', "");
        assert!(pages.len() > 1);
        assert!(flattened.contains("arg-39"));
        assert!(!flattened.contains("do-not-show"));
    }

    #[cfg(unix)]
    #[test]
    fn preview_rejects_symlinks_and_oversized_files() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("settings.json"), "secret").unwrap();
        symlink(outside.path(), dir.path().join(".kiana")).unwrap();
        assert!(read_preview(dir.path(), ".kiana/settings.json").is_none());
        std::fs::write(dir.path().join("AGENTS.md"), vec![b'x'; 65537]).unwrap();
        assert!(read_preview(dir.path(), "AGENTS.md").is_none());
    }

    #[test]
    fn compact_and_more_menus_roundtrip_all_resolution_updates() {
        let path = std::env::temp_dir().join("test-project");
        let cwd = path.to_string_lossy();
        let first = choices(&cwd, false);
        assert_eq!(
            first
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            [
                "信任这个文件夹",
                "仅本次信任",
                "不信任",
                "更多…",
                "查看详情"
            ]
        );
        let mapped = first
            .into_iter()
            .chain(choices(&cwd, true))
            .filter_map(|row| match row.value {
                Choice::Decision(choice) => Some(choice),
                Choice::Toggle | Choice::Detail => None,
            })
            .collect::<Vec<_>>();
        let expected = get_project_trust_options(&cwd, true);
        assert_eq!(mapped.len(), expected.len());
        for option in expected {
            assert!(mapped.contains(&option), "missing {option:?}");
        }
        assert!(!title("/tmp/\u{1b}[35mrepo").contains('\u{1b}'));
    }
}
