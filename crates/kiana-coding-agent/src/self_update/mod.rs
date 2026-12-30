//! CLI 独立版更新入口。解析已安装版本和发布来源，验证清单签名及归档摘要，
//! 再通过安装模块准备并切换发布目录。
//!
//! # 并发与状态
//! 检查和预览只读。写入持有与安装脚本共用的 `install.lock`，覆盖中断恢复、
//! 验证、发布切换和清理。竞争时直接返回 `in_progress`。验证或暂存失败时保留
//! 原发布。切换中断由 `activation` 模块在下一次持锁更新时恢复。

pub mod action;
mod activation;
pub mod install;
mod manifest_signature;

use std::fs;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kiana_core::changelog::compare_package_versions;
use kiana_core::config::VERSION;
use kiana_core::file_lock::FileLock;
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::cli::setup::Output;
use crate::install_context::{active_release, process_install_root};

use self::action::normalize_version;
use self::install::STAGING_DIR;
use self::manifest_signature::{SIGNATURE_LENGTH, TrustedUpdateKeys};

const DEFAULT_MANIFEST: &str =
    "https://github.com/shirosoralumie648/kiana/releases/latest/download/manifest.json";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelfUpdateOptions {
    pub check: bool,
    pub yes: bool,
    pub dry_run: bool,
    pub json: bool,
    pub install_root: Option<PathBuf>,
    pub manifest: Option<String>,
}

impl SelfUpdateOptions {
    pub(crate) fn is_explicitly_native(&self) -> bool {
        self.install_root.is_some() || self.manifest.is_some()
    }

    pub(crate) fn has_flags(&self) -> bool {
        self.is_explicitly_native() || self.check || self.yes || self.dry_run || self.json
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    key_id: Option<String>,
    schema_version: u32,
    version: String,
    artifacts: std::collections::BTreeMap<String, String>,
}

pub(crate) enum Source {
    File(PathBuf),
    Http(Url),
}

impl Source {
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        if value.starts_with("file:") {
            let path = Url::parse(value)
                .map_err(|error| error.to_string())?
                .to_file_path()
                .map_err(|()| "invalid file:// manifest path")?;
            Ok(Self::File(path))
        } else if value.contains("://") {
            let url = Url::parse(value).map_err(|error| error.to_string())?;
            if url.scheme() != "https"
                && !(cfg!(test)
                    && url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
            {
                return Err("manifest URL must use file or HTTPS".into());
            }
            Ok(Self::Http(url))
        } else {
            Ok(Self::File(PathBuf::from(value)))
        }
    }

    pub(crate) fn sibling(&self, name: &str) -> Result<Self, String> {
        match self {
            Self::File(path) => Ok(Self::File(path.with_file_name(name))),
            Self::Http(url) => {
                let mut url = url.join(".").map_err(|error| error.to_string())?;
                url.path_segments_mut()
                    .map_err(|()| "manifest URL cannot have release assets")?
                    .pop_if_empty()
                    .push(name);
                Ok(Self::Http(url))
            }
        }
    }

    pub(crate) async fn read(&self, max_bytes: usize) -> Result<Vec<u8>, String> {
        match self {
            Self::File(path) => {
                use std::io::Read;
                let file =
                    fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
                let mut bytes = Vec::new();
                file.take(max_bytes as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                if bytes.len() > max_bytes {
                    return Err(format!(
                        "{} exceeds the download size limit",
                        path.display()
                    ));
                }
                Ok(bytes)
            }
            Self::Http(url) => {
                if crate::ops_status::offline_from_env() {
                    return Err("network self-update is unavailable offline".into());
                }
                let mut response = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::custom(|attempt| {
                        if attempt.url().scheme() != "https" || attempt.previous().len() >= 10 {
                            attempt.error("refused insecure or excessive update redirect")
                        } else {
                            attempt.follow()
                        }
                    }))
                    .build()
                    .map_err(|error| error.to_string())?
                    .get(url.clone())
                    .timeout(Duration::from_secs(90))
                    .send()
                    .await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(|error| error.without_url().to_string())?;
                let mut bytes = Vec::new();
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|error| error.without_url().to_string())?
                {
                    if chunk.len() > max_bytes - bytes.len() {
                        return Err("release download exceeds the size limit".into());
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(bytes)
            }
        }
    }
}

struct Report {
    current: String,
    latest: Option<String>,
    status: &'static str,
    error: Option<String>,
    warnings: Vec<String>,
}

pub(crate) async fn run(
    options: &SelfUpdateOptions,
    configured_manifest: Option<&str>,
    output: &Output,
) -> i32 {
    let root = options.install_root.clone().or_else(process_install_root);
    let current = root
        .as_deref()
        .map(installed_version)
        .unwrap_or_else(|| VERSION.to_owned());
    let mut report = Report {
        current,
        latest: None,
        status: "up_to_date",
        error: None,
        warnings: Vec::new(),
    };
    let result = match root {
        Some(root) => perform(&root, options, configured_manifest, &mut report, output).await,
        None => Err("could not detect a standalone install; supply --install-root".into()),
    };
    let code = match result {
        Ok(code) => code,
        Err(error) => {
            report.status = "error";
            report.error = Some(error);
            1
        }
    };
    if options.json {
        output.write_line_stdout(&kiana_json::js_object::stringify(&json!({
            "status": report.status,
            "currentVersion": report.current,
            "latestVersion": report.latest,
            "error": report.error,
            "warnings": report.warnings,
        })));
    } else if let Some(error) = report.error {
        output.write_line_stderr(&format!("Error: {error}"));
    } else {
        output.write_line_stdout(&match report.status {
            "in_progress" => "Another self-update is in progress".into(),
            "update_available" => format!(
                "Kiana {} is available (installed {})\nUpdate with: kiana update --self",
                report.latest.as_deref().unwrap_or_default(),
                report.current
            ),
            "dry_run" => format!(
                "Would update Kiana {} to {}",
                report.current,
                report.latest.as_deref().unwrap_or_default()
            ),
            "updated" => format!(
                "Updated Kiana to {}",
                report.latest.as_deref().unwrap_or_default()
            ),
            "declined" => "Update declined".into(),
            _ => match report.latest.as_deref() {
                Some(latest) => format!("Kiana {} is up to date (latest {latest})", report.current),
                None => format!("Kiana {} is up to date", report.current),
            },
        });
        for warning in report.warnings {
            output.write_line_stderr(&format!("Warning: {warning}"));
        }
    }
    code
}

fn installed_version(root: &Path) -> String {
    active_release(root)
        .and_then(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| normalize_version(name).ok())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| VERSION.to_owned())
}

async fn perform(
    root: &Path,
    options: &SelfUpdateOptions,
    configured_manifest: Option<&str>,
    report: &mut Report,
    output: &Output,
) -> Result<i32, String> {
    let read_only = options.check || options.dry_run;
    let _lock = if read_only {
        None
    } else {
        let path = root.join("install.lock");
        #[cfg(unix)]
        if root.join("install.lock.d").is_dir() {
            report.status = "in_progress";
            return Ok(0);
        }
        #[cfg(not(unix))]
        install::clean_stale_exclusive(
            &path,
            std::time::SystemTime::now(),
            Duration::from_secs(600),
        )
        .map_err(|error| format!("{}: {error}", path.display()))?;
        let lock = FileLock::try_acquire_exclusive(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if lock.is_none() {
            report.status = "in_progress";
            return Ok(0);
        }
        activation::recover(root).map_err(|error| format!("{}: {error}", root.display()))?;
        report.current = installed_version(root);
        lock
    };

    let manifest_location = options
        .manifest
        .as_deref()
        .or(configured_manifest.filter(|manifest| !manifest.is_empty()))
        .unwrap_or(DEFAULT_MANIFEST);
    let source = Source::parse(manifest_location)?;
    let keys = TrustedUpdateKeys::configured()?;
    let manifest_bytes = source.read(1 << 20).await?;
    let signature = source
        .sibling("manifest.json.sig")?
        .read(SIGNATURE_LENGTH)
        .await
        .map_err(|error| format!("manifest.json.sig: {error}"))?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("invalid release manifest: {error}"))?;
    keys.verify(manifest.key_id.as_deref(), &manifest_bytes, &signature)?;
    if manifest.schema_version != 1 {
        return Err("release manifest schemaVersion must be 1".into());
    }
    let tag = kiana_json::js_trim(&manifest.version);
    let version = normalize_version(tag)?;
    report.latest = Some(version.to_owned());
    let newer = compare_package_versions(version, &report.current)
        .ok_or("invalid release or installed version")?
        > 0;
    if !newer {
        return Ok(0);
    }
    let (archive, expected) = platform_archive(tag, version, &manifest)?;
    if options.check {
        report.status = "update_available";
        return Ok(10);
    }
    if options.dry_run {
        report.status = "dry_run";
        return Ok(0);
    }
    if !options.yes {
        if !io::stdin().is_terminal() || options.json {
            return Err("use --yes to install the update in non-interactive mode".into());
        }
        output.write_stderr(&format!(
            "Update Kiana {} to {version}? [y/N] ",
            report.current
        ));
        let mut response = String::new();
        io::stdin()
            .read_line(&mut response)
            .map_err(|error| error.to_string())?;
        if !matches!(response.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            report.status = "declined";
            return Ok(0);
        }
    }

    let sums = source
        .sibling("SHA256SUMS")?
        .read(1 << 20)
        .await
        .map_err(|error| format!("SHA256SUMS: {error}"))?;
    let bytes = verified_download(&source, &sums, &archive, expected).await?;
    // A client bundled before split packages existed is not opt-in. Follow
    // only an explicit installation made by --with-codex or -WithCodex.
    let client = if active_release(root)
        .is_some_and(|release| release.join(install::OPTIONAL_CLIENT_MARKER).is_file())
    {
        let name = archive.replacen("kiana-", "kiana-codex-", 1);
        let digest = manifest
            .artifacts
            .get(&name)
            .ok_or_else(|| format!("release manifest has no matching {name}"))?;
        let payload = verified_download(&source, &sums, &name, digest).await?;
        Some((name, payload))
    } else {
        None
    };
    install_verified(root, version, &archive, &bytes, client)
        .map_err(|error| format!("{}: {error}", root.display()))?;
    report.status = "updated";
    report.warnings = install::prune_releases_with_hook(root, 2, |dir| fs::remove_dir_all(dir));
    Ok(0)
}

async fn verified_download(
    source: &Source,
    sums: &[u8],
    name: &str,
    expected: &str,
) -> Result<Vec<u8>, String> {
    validate_checksum(expected)?;
    let checksum = checksum_for(sums, name)?;
    if !checksum.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "SHA256SUMS disagrees with manifest for {name}: expected {expected}, actual {checksum}"
        ));
    }
    let bytes = source.sibling(name)?.read(512 << 20).await?;
    let actual = crate::sha256_hex(&bytes);
    if !checksum.eq_ignore_ascii_case(&actual) {
        return Err(format!(
            "SHA256 mismatch for {name}: expected {checksum} actual {actual}"
        ));
    }
    Ok(bytes)
}

fn platform_archive<'a>(
    tag: &str,
    version: &str,
    manifest: &'a Manifest,
) -> Result<(String, &'a str), String> {
    let platforms: &[&str] = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => &["linux-x86_64.tar.gz", "linux-x64.tar.gz"],
        ("linux", "aarch64") => &["linux-aarch64.tar.gz", "linux-arm64.tar.gz"],
        ("macos", "aarch64") => &["macos-aarch64.tar.gz", "darwin-arm64.tar.gz"],
        ("macos", "x86_64") => &["macos-x86_64.tar.gz", "darwin-x64.tar.gz"],
        ("windows", "x86_64") => &["windows-x86_64.zip", "windows-x64.zip"],
        _ => return Err("standalone self-update is unavailable for this platform".into()),
    };
    for release_tag in [tag.to_owned(), version.to_owned(), format!("v{version}")] {
        for platform in platforms {
            let name = format!("kiana-{release_tag}-{platform}");
            if let Some(checksum) = manifest.artifacts.get(&name) {
                validate_checksum(checksum)?;
                return Ok((name, checksum));
            }
        }
    }
    Err(format!(
        "release manifest has no archive for {}",
        platforms[0]
    ))
}

pub(crate) fn validate_checksum(checksum: &str) -> Result<(), String> {
    if checksum.len() != 64 || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid SHA256 digest".into());
    }
    Ok(())
}

pub(crate) fn checksum_for<'a>(sums: &'a [u8], archive: &str) -> Result<&'a str, String> {
    let sums = std::str::from_utf8(sums).map_err(|error| format!("SHA256SUMS: {error}"))?;
    let mut found = None;
    for line in sums.lines() {
        let (digest, filename) = line
            .split_once(char::is_whitespace)
            .ok_or("malformed SHA256SUMS")?;
        let filename = filename.trim_start().trim_start_matches('*');
        validate_checksum(digest)?;
        if filename == archive && found.replace(digest).is_some() {
            return Err(format!("duplicate SHA256SUMS entry for {archive}"));
        }
    }
    found.ok_or_else(|| format!("SHA256SUMS has no entry for {archive}"))
}

#[expect(
    clippy::disallowed_methods,
    reason = "在 fresh staging 临时目录写 archive 与 .archive-sha256，随后解压/校验，保留路径与错误文本语义"
)]
fn install_verified(
    root: &Path,
    version: &str,
    name: &str,
    bytes: &[u8],
    client: Option<(String, Vec<u8>)>,
) -> io::Result<()> {
    let staging = root.join(STAGING_DIR);
    match staging.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&staging)?,
        Ok(_) => return Err(io::Error::other("expected a self-update staging directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir(&staging)?;
    let mut keep_staging = false;
    let result = (|| {
        let archive = staging.join(name);
        fs::write(&archive, bytes)?;
        let extracted = staging.join("extracted");
        install::extract_archive(&archive, &extracted)?;
        let staged_release = staging.join("release");
        install::stage_release(&extracted, name, &staged_release)?;
        if let Some((name, payload)) = client {
            install::stage_optional_client(&staging, &name, &payload, &staged_release)?;
        }
        let releases = root.join("releases");
        fs::create_dir_all(&releases)?;
        let release = releases.join(version);
        let digest = crate::sha256_hex(bytes);
        fs::write(
            staged_release.join(".archive-sha256"),
            format!("{digest}\n"),
        )?;
        let created = if let Ok(metadata) = release.symlink_metadata() {
            if !metadata.is_dir() {
                return Err(io::Error::other("release path must be a directory"));
            }
            install::validate_release(&release, &staged_release, &digest)?;
            false
        } else {
            fs::rename(&staged_release, &release)?;
            true
        };
        if let Err(error) = activation::activate(root, version, &staging) {
            if let Err(restore) = activation::rollback(root, &staging) {
                keep_staging = true;
                return Err(io::Error::other(format!(
                    "activation failed ({error}); recovery failed ({restore})"
                )));
            }
            if created {
                let _ = fs::remove_dir_all(&release);
            }
            return Err(error);
        }
        Ok(())
    })();
    if !keep_staging {
        let _ = fs::remove_dir_all(staging);
    }
    result
}

#[cfg(test)]
mod transport_tests {
    use super::Source;

    #[test]
    fn requires_https_for_remote_release_sources() {
        assert!(Source::parse("http://downloads.example/release").is_err());
        assert!(Source::parse("http://localhost.example/release").is_err());
        assert!(Source::parse("https://downloads.example/release").is_ok());
    }
}
