//! Bounded, read-only parsing of project environment declarations.

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::Path;

pub(super) const TEXT_LIMIT: u64 = 64 * 1024;

mod versions;
pub(super) use versions::{Version, find_version, numeric_version, prefix_matches, range_matches};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PythonProject {
    pub uv: bool,
    pub poetry: bool,
    pub poetry_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RustDeclaration {
    pub channel: String,
    pub source: String,
    pub invalid: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GoDeclaration {
    pub version: String,
    pub source: String,
    pub invalid: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct JavaDeclaration {
    pub requested: String,
    pub source: String,
    pub invalid: bool,
}

pub(super) fn regular_file_within(root: &Path, path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
        && path.canonicalize().is_ok_and(|path| path.starts_with(root))
}

#[cfg(windows)]
fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}

pub(super) fn read_limited(workspace: &Path, path: &Path, limit: u64) -> Option<String> {
    if !regular_file_within(workspace, path) {
        return None;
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
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || is_link(&metadata) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    Some(text.strip_prefix('\u{feff}').unwrap_or(text).to_owned())
}

pub(super) fn read_first_line(workspace: &Path, path: &Path, limit: u64) -> Option<String> {
    let text = read_limited(workspace, path, limit)?;
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(line.split('#').next()?.trim().to_owned())
}

fn exists_within(workspace: &Path, directory: &Path, name: &str) -> bool {
    regular_file_within(workspace, &directory.join(name))
}

pub(super) fn node_package_range(workspace: &Path, directory: &Path) -> Option<String> {
    let path = directory.join("package.json");
    if fs::symlink_metadata(&path).is_err() {
        return None;
    }
    let text = read_limited(workspace, &path, TEXT_LIMIT)?;
    let value = kiana_json::parse(&text).ok()?;
    let range = value.get("engines")?.get("node")?.as_str()?.trim();
    (!range.is_empty()).then(|| range.to_owned())
}

pub(super) fn tool_versions(workspace: &Path, directory: &Path) -> Vec<(String, String, String)> {
    let mut found = Vec::new();
    let tool_versions = directory.join(".tool-versions");
    if let Some(text) = read_limited(workspace, &tool_versions, TEXT_LIMIT) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            if let (Some(tool), Some(version)) = (parts.next(), parts.next()) {
                found.push((
                    tool.to_ascii_lowercase(),
                    version.to_owned(),
                    ".tool-versions".into(),
                ));
            }
        }
    }
    for name in ["mise.toml", ".mise.toml"] {
        let path = directory.join(name);
        let Some(text) = read_limited(workspace, &path, TEXT_LIMIT) else {
            continue;
        };
        let mut in_tools = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_tools = line == "[tools]";
                continue;
            }
            if !in_tools || line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase();
            let value = value.trim();
            let version = if value.starts_with('"') || value.starts_with('\'') {
                let quote = value.chars().next().unwrap_or('"');
                value[1..].split(quote).next().unwrap_or("").to_owned()
            } else if let Some(rest) = value.split("version").nth(1) {
                rest.split('"')
                    .nth(1)
                    .or_else(|| rest.split('\'').nth(1))
                    .unwrap_or("")
                    .to_owned()
            } else {
                value.split_whitespace().next().unwrap_or("").to_owned()
            };
            if !key.is_empty() && !version.is_empty() {
                found.push((key, version, name.into()));
            }
        }
    }
    found
}

pub(super) fn tool_version(
    workspace: &Path,
    directory: &Path,
    names: &[&str],
) -> Option<(String, String)> {
    tool_versions(workspace, directory)
        .into_iter()
        .find(|(tool, version, _)| names.contains(&tool.as_str()) && !version.is_empty())
        .map(|(_, version, source)| (version, source))
}

pub(super) fn conda_environment_name(workspace: &Path, directory: &Path) -> Option<String> {
    for name in ["environment.yml", "environment.yaml"] {
        let path = directory.join(name);
        let Some(text) = read_limited(workspace, &path, TEXT_LIMIT) else {
            continue;
        };
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(value) = trimmed.strip_prefix("name:") {
                let value = value.split('#').next().unwrap_or("").trim();
                let value = value.trim_matches('"').trim_matches('\'').trim();
                if !value.is_empty() {
                    return Some(value.to_owned());
                }
            }
        }
    }
    None
}

pub(super) fn python_project(workspace: &Path, directory: &Path) -> PythonProject {
    let pyproject = directory.join("pyproject.toml");
    let text = read_limited(workspace, &pyproject, TEXT_LIMIT).unwrap_or_default();
    let mut in_poetry = false;
    let mut poetry_name = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_poetry = line == "[tool.poetry]";
            continue;
        }
        if in_poetry {
            if let Some(rest) = line.strip_prefix("name") {
                if let Some((_, value)) = rest.split_once('=') {
                    let value = value.trim().trim_matches('"').trim_matches('\'');
                    if !value.is_empty() {
                        poetry_name = Some(value.to_owned());
                    }
                }
            }
        }
    }
    let poetry = text.contains("[tool.poetry]")
        || exists_within(workspace, directory, "poetry.lock")
        || exists_within(workspace, directory, "poetry.toml");
    let uv = text.contains("[tool.uv]") || exists_within(workspace, directory, "uv.lock");
    PythonProject {
        uv,
        poetry,
        poetry_name,
    }
}

pub(super) fn venv_python_version(root: &Path) -> Option<String> {
    let text = fs::read_to_string(root.join("pyvenv.cfg")).ok()?;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        if key == "version" || key == "version_info" {
            if let Some((version, fields)) = find_version(value.trim()) {
                let mut parts = vec![version[0].to_string()];
                if fields > 1 {
                    parts.push(version[1].to_string());
                }
                if fields > 2 {
                    parts.push(version[2].to_string());
                }
                return Some(parts.join("."));
            }
        }
    }
    None
}

fn quoted_value(line: &str) -> Option<String> {
    let (_, value) = line.split_once('=')?;
    let value = value.trim();
    let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    Some(value[1..].split(quote).next()?.trim().to_owned())
}

pub(super) fn valid_token(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

pub(super) fn rust_declaration(workspace: &Path, directory: &Path) -> Option<RustDeclaration> {
    let toml = directory.join("rust-toolchain.toml");
    if fs::symlink_metadata(&toml).is_ok() {
        let channel = read_limited(workspace, &toml, TEXT_LIMIT)
            .and_then(|text| {
                text.lines().find_map(|line| {
                    let line = line.trim();
                    line.strip_prefix("channel").and_then(quoted_value)
                })
            })
            .unwrap_or_default();
        return Some(RustDeclaration {
            invalid: !valid_token(&channel),
            channel,
            source: "rust-toolchain.toml".into(),
        });
    }
    let plain = directory.join("rust-toolchain");
    if fs::symlink_metadata(&plain).is_ok() {
        let channel = read_first_line(workspace, &plain, 1024).unwrap_or_default();
        return Some(RustDeclaration {
            invalid: !valid_token(&channel),
            channel,
            source: "rust-toolchain".into(),
        });
    }
    None
}

pub(super) fn go_declaration(workspace: &Path, directory: &Path) -> Option<GoDeclaration> {
    let path = directory.join("go.mod");
    if fs::symlink_metadata(&path).is_err() {
        return None;
    }
    let Some(text) = read_limited(workspace, &path, TEXT_LIMIT) else {
        return Some(GoDeclaration {
            version: String::new(),
            source: "go.mod".into(),
            invalid: true,
        });
    };
    let mut go = None;
    let mut toolchain = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("toolchain ") {
            toolchain = Some(value.trim().trim_start_matches("go").to_owned());
        } else if let Some(value) = line.strip_prefix("go ") {
            go = Some(value.trim().to_owned());
        }
    }
    let version = toolchain.or(go).unwrap_or_default();
    let invalid = !valid_token(&version) || numeric_version(&version).is_none();
    Some(GoDeclaration {
        version,
        source: "go.mod".into(),
        invalid,
    })
}

fn xml_tag_value(text: &str, tags: &[&str]) -> Option<String> {
    for tag in tags {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        if let Some(start) = text.find(&open) {
            let rest = &text[start + open.len()..];
            if let Some(end) = rest.find(&close) {
                let value = rest[..end].trim();
                if !value.is_empty() {
                    return Some(value.to_owned());
                }
            }
        }
    }
    None
}

fn gradle_java_version(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.split("JavaLanguageVersion.of(").nth(1) {
            let value = rest
                .split(')')
                .next()?
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
        for prefix in ["sourceCompatibility", "targetCompatibility"] {
            if let Some(rest) = line.strip_prefix(prefix) {
                if let Some((_, value)) = rest.split_once('=') {
                    let value = value.trim();
                    if let Some(version) = value.strip_prefix("JavaVersion.VERSION_") {
                        return Some(
                            version
                                .trim_matches('"')
                                .trim_matches('\'')
                                .replace('_', "."),
                        );
                    }
                    return Some(value.trim_matches('"').trim_matches('\'').to_owned());
                }
            }
        }
    }
    None
}

pub(super) fn java_declaration(workspace: &Path, directory: &Path) -> Option<JavaDeclaration> {
    let sdkman = directory.join(".sdkmanrc");
    if let Some(text) = read_limited(workspace, &sdkman, TEXT_LIMIT) {
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                if key.trim() == "java" {
                    let requested = value.trim().trim_matches('"').trim_matches('\'').to_owned();
                    if !requested.is_empty() {
                        return Some(JavaDeclaration {
                            invalid: !valid_token(&requested),
                            requested,
                            source: ".sdkmanrc".into(),
                        });
                    }
                }
            }
        }
    }
    let java_version = directory.join(".java-version");
    if fs::symlink_metadata(&java_version).is_ok() {
        let requested = read_first_line(workspace, &java_version, 1024).unwrap_or_default();
        return Some(JavaDeclaration {
            invalid: !valid_token(&requested),
            requested,
            source: ".java-version".into(),
        });
    }
    for name in ["build.gradle", "build.gradle.kts"] {
        let path = directory.join(name);
        if let Some(text) = read_limited(workspace, &path, TEXT_LIMIT) {
            if let Some(requested) = gradle_java_version(&text) {
                return Some(JavaDeclaration {
                    invalid: !valid_token(&requested),
                    requested,
                    source: name.into(),
                });
            }
        }
    }
    let pom = directory.join("pom.xml");
    if let Some(text) = read_limited(workspace, &pom, TEXT_LIMIT) {
        let tags = [
            "maven.compiler.release",
            "maven.compiler.source",
            "maven.compiler.target",
            "java.version",
        ];
        if let Some(requested) = xml_tag_value(&text, &tags) {
            return Some(JavaDeclaration {
                invalid: !valid_token(&requested),
                requested,
                source: "pom.xml".into(),
            });
        }
    }
    None
}

pub(super) fn envrc_present(workspace: &Path, directory: &Path) -> bool {
    let path = directory.join(".envrc");
    fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file())
        && path
            .canonicalize()
            .is_ok_and(|path| path.starts_with(workspace))
}
