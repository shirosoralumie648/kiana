//! `kiana cloud deploy`：下载账号服务发行包并在本机 Cloudflare 账号上部署。
//!
//! 发行包与 `kiana` 同版本，从 GitHub Release 下载 `kiana-cloud-<版本>.tar.gz`，
//! 用同目录的 `SHA256SUMS` 校验后才解压。部署成功后把服务地址保存到本地
//! `cloud-origin` 文件，再交给现有的 `kiana login --device-code` 流程。

use std::path::{Path, PathBuf};

use kiana_config::cloud::validate_origin;
use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_core::child_process::{SpawnOptions, StdioMode, spawn_process, wait_for_child_process};
use kiana_core::config::VERSION;

use crate::cli::setup::Output;
use crate::self_update::{Source, checksum_for};

const RELEASE_BASE: &str = "https://github.com/shirosoralumie648/kiana/releases/download";
const MAX_CHECKSUM_BYTES: usize = 1 << 20;
const MAX_ARCHIVE_BYTES: usize = 64 << 20;
const REQUIRED_FILES: &[&str] = &[
    "VERSION",
    "package.json",
    "wrangler.toml",
    "README.md",
    "LICENSE",
    "NOTICE",
    "build/index.js",
    "build/index_bg.wasm",
    "scripts/deploy.mjs",
    "scripts/doctor.mjs",
    "scripts/wrangler.mjs",
    "scripts/vapid.mjs",
    "scripts/node.mjs",
    "scripts/model-catalog.mjs",
];

const USAGE: &str = "\
Usage: kiana cloud deploy [--name <Worker>] [--yes] [--push] [--force]

下载并部署 Kiana 账号服务（Cloudflare Worker）。需要 Node.js 24.2 或更高版本，并先运行 npx wrangler login。
部署成功会把服务地址保存到本机，不能与 --ephemeral 或 --no-config 一起使用。

  --name <Worker>  Worker 名称，默认 kiana-account
  --yes            不询问确认
  --push           同时启用浏览器推送
  --force          强制重新发布
  --help           显示这段帮助";

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DeployOptions {
    pub(crate) name: Option<String>,
    pub(crate) yes: bool,
    pub(crate) push: bool,
    pub(crate) force: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CloudCommand {
    Help,
    Deploy(DeployOptions),
}

pub(crate) fn parse_args(args: &[String]) -> Result<CloudCommand, String> {
    let Some(first) = args.first().map(String::as_str) else {
        return Err("缺少子命令，可用 kiana cloud deploy".into());
    };
    match first {
        "--help" | "-h" => return Ok(CloudCommand::Help),
        "deploy" => {}
        other => return Err(format!("未知的 cloud 子命令：{other}")),
    }
    let mut options = DeployOptions::default();
    let mut index = 1;
    while let Some(arg) = args.get(index) {
        match arg.as_str() {
            "--help" | "-h" => return Ok(CloudCommand::Help),
            "--yes" => options.yes = true,
            "--push" => options.push = true,
            "--force" => options.force = true,
            "--name" => {
                index += 1;
                let value = args.get(index).ok_or("--name 缺少 Worker 名称")?;
                set_name(&mut options, value)?;
            }
            other if other.starts_with("--name=") => set_name(&mut options, &other[7..])?,
            other => return Err(format!("未知参数：{other}")),
        }
        index += 1;
    }
    Ok(CloudCommand::Deploy(options))
}

fn set_name(options: &mut DeployOptions, value: &str) -> Result<(), String> {
    if !valid_worker_name(value) {
        return Err(format!(
            "Worker 名称不合法：{value}（小写字母、数字和短横线，3 到 48 个字符，首尾不能是短横线）"
        ));
    }
    options.name = Some(value.to_owned());
    Ok(())
}

fn valid_worker_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (3..=48).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && (bytes[bytes.len() - 1].is_ascii_lowercase() || bytes[bytes.len() - 1].is_ascii_digit())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

fn persistence_conflict(ephemeral: bool, no_config: bool) -> Option<&'static str> {
    if ephemeral {
        Some(
            "kiana cloud deploy 会把服务地址保存到本机并进入 kiana login，不能与 --ephemeral 一起使用",
        )
    } else if no_config {
        Some(
            "kiana cloud deploy 会把服务地址保存到本机并进入 kiana login，不能与 --no-config 一起使用",
        )
    } else {
        None
    }
}

pub(crate) async fn run(args: &[String], ephemeral: bool, no_config: bool, output: &Output) -> i32 {
    match parse_args(args) {
        Ok(CloudCommand::Help) => {
            output.write_line_stdout(USAGE);
            0
        }
        Ok(CloudCommand::Deploy(options)) => {
            if let Some(conflict) = persistence_conflict(ephemeral, no_config) {
                output.write_line_stderr(&format!("Error: {conflict}"));
                return 1;
            }
            let mut host = SystemHost;
            match deploy_with(&mut host, options, output).await {
                Ok(code) => code,
                Err(error) => {
                    output.write_line_stderr(&format!("Error: {error}"));
                    1
                }
            }
        }
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            output.write_line_stderr(USAGE);
            1
        }
    }
}

#[async_trait::async_trait(?Send)]
pub(crate) trait CloudDeployHost {
    async fn fetch(&mut self, url: &str, max_bytes: usize) -> Result<Vec<u8>, String>;
    fn extract(&mut self, archive: &Path, destination: &Path) -> Result<(), String>;
    async fn deploy(
        &mut self,
        package: &Path,
        options: &DeployOptions,
        origin_file: &Path,
    ) -> Result<(), String>;
    async fn confirm(&mut self, question: &str) -> Result<bool, String>;
    async fn save_origin(&mut self, origin: &str) -> Result<(), String>;
    async fn login(&mut self) -> Result<i32, String>;
}

async fn deploy_with<H: CloudDeployHost>(
    host: &mut H,
    options: DeployOptions,
    output: &Output,
) -> Result<i32, String> {
    let version = VERSION;
    let archive_name = format!("kiana-cloud-{version}.tar.gz");
    let release_url = format!("{RELEASE_BASE}/v{version}");
    let sums_url = format!("{release_url}/SHA256SUMS");

    let sums = host.fetch(&sums_url, MAX_CHECKSUM_BYTES).await.map_err(|error| {
        format!(
            "无法下载 {sums_url}：{error}。当前版本 {version} 的账号服务发行包可能尚未发布，不会改用其他版本。"
        )
    })?;
    let checksum = checksum_for(&sums, &archive_name)
        .map_err(|error| format!("SHA256SUMS 中没有可用的 {archive_name}：{error}"))?;
    let bytes = host
        .fetch(&format!("{release_url}/{archive_name}"), MAX_ARCHIVE_BYTES)
        .await
        .map_err(|error| {
            format!(
                "无法下载 {archive_name}：{error}。当前版本 {version} 的账号服务发行包可能尚未发布，不会改用其他版本。"
            )
        })?;
    let actual = crate::sha256_hex(&bytes);
    if !checksum.eq_ignore_ascii_case(&actual) {
        return Err(format!(
            "{archive_name} 的 SHA256 不匹配：SHA256SUMS 为 {checksum}，实际为 {actual}"
        ));
    }

    let temp = tempfile::tempdir().map_err(|error| format!("无法创建临时目录：{error}"))?;
    let archive = temp.path().join(&archive_name);
    write_atomic(&archive, &bytes, AtomicWriteMode::Private)
        .map_err(|error| format!("无法写入临时文件：{error}"))?;
    let extracted = temp.path().join("extracted");
    host.extract(&archive, &extracted)?;
    let package = validate_package_tree(&extracted)?;
    let packaged = std::fs::read_to_string(package.join("VERSION"))
        .map_err(|error| format!("无法读取发行包 VERSION：{error}"))?;
    let packaged = packaged.trim().to_owned();
    if packaged != version {
        output.write_line_stderr(&format!(
            "警告：账号服务发行包版本 {packaged} 与当前 kiana 版本 {version} 不一致，部署后可能无法配合使用。"
        ));
        if !options.yes && !host.confirm("版本不一致，仍要继续部署吗？[y/N] ").await?
        {
            return Err("已取消部署。".into());
        }
    }

    let origin_file = temp.path().join("origin");
    host.deploy(&package, &options, &origin_file).await?;
    let origin_text = std::fs::read_to_string(&origin_file)
        .map_err(|error| format!("部署脚本没有写出服务地址：{error}"))?;
    let origin = validate_origin(origin_text.trim_end_matches(['\r', '\n']))
        .map_err(|error| format!("部署脚本写出的服务地址无效：{error}"))?;
    host.save_origin(&origin).await?;
    drop(temp);

    host.login().await
}

fn valid_package_version(version: &str) -> bool {
    if version.is_empty() || version.len() > 64 {
        return false;
    }
    let (rest, build) = match version.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (version, None),
    };
    let (core, pre) = match rest.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    let numeric = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|byte| byte.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    };
    let core_parts: Vec<&str> = core.split('.').collect();
    if core_parts.len() != 3 || !core_parts.iter().all(|part| numeric(part)) {
        return false;
    }
    let identifiers = |value: &str| {
        value.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    };
    let prerelease = |value: &str| {
        value.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                && !(part.len() > 1
                    && part.bytes().all(|byte| byte.is_ascii_digit())
                    && part.starts_with('0'))
        })
    };
    pre.is_none_or(prerelease) && build.is_none_or(identifiers)
}

fn validate_package_tree(extracted: &Path) -> Result<PathBuf, String> {
    let entries = std::fs::read_dir(extracted)
        .map_err(|error| format!("无法读取解压目录：{error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("无法读取解压目录：{error}"))?;
    if entries.len() != 1 {
        return Err("账号服务发行包的顶层目录必须是唯一的 kiana-cloud-<版本>/".into());
    }
    let package = entries[0].path();
    let name = entries[0].file_name().to_string_lossy().into_owned();
    let Some(package_version) = name.strip_prefix("kiana-cloud-") else {
        return Err(format!(
            "账号服务发行包的顶层目录必须是 kiana-cloud-<版本>/，实际是 {name}/"
        ));
    };
    if !valid_package_version(package_version) {
        return Err(format!("账号服务发行包的顶层目录版本不合法：{name}/"));
    }
    let metadata = std::fs::symlink_metadata(&package)
        .map_err(|error| format!("无法读取发行包目录：{error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!(
            "账号服务发行包的顶层目录必须是 kiana-cloud-<版本>/，实际是 {name}/"
        ));
    }
    for name in REQUIRED_FILES {
        let metadata = std::fs::symlink_metadata(package.join(name))
            .map_err(|_| format!("账号服务发行包缺少 {name}"))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(format!("账号服务发行包缺少 {name}"));
        }
    }
    for directory in ["web", "migrations"] {
        let metadata = std::fs::symlink_metadata(package.join(directory))
            .map_err(|_| format!("账号服务发行包缺少 {directory}/"))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(format!("账号服务发行包缺少 {directory}/"));
        }
    }
    reject_links(&package)?;
    let packaged = std::fs::read_to_string(package.join("VERSION"))
        .map_err(|error| format!("无法读取发行包 VERSION：{error}"))?;
    if packaged.trim() != package_version {
        return Err(format!(
            "账号服务发行包顶层目录 {name}/ 与包内 VERSION {} 不一致",
            packaged.trim()
        ));
    }
    Ok(package)
}

fn reject_links(root: &Path) -> Result<(), String> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| format!("无法读取发行包目录：{error}"))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("无法读取发行包目录：{error}"))?;
            let metadata = std::fs::symlink_metadata(entry.path())
                .map_err(|error| format!("无法读取发行包文件：{error}"))?;
            if metadata.file_type().is_symlink() {
                return Err(format!(
                    "账号服务发行包不能包含符号链接：{}",
                    entry.path().display()
                ));
            }
            if metadata.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(())
}

fn deploy_command_args(options: &DeployOptions, origin_file: &Path) -> Vec<String> {
    let mut args = vec!["scripts/deploy.mjs".to_owned()];
    if let Some(name) = &options.name {
        args.push("--name".into());
        args.push(name.clone());
    }
    if options.yes {
        args.push("--yes".into());
    }
    if options.push {
        args.push("--push".into());
    }
    if options.force {
        args.push("--force".into());
    }
    args.push("--origin-file".into());
    args.push(origin_file.to_string_lossy().into_owned());
    args
}

fn affirmative(line: &str) -> bool {
    matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "y" | "yes" | "是"
    )
}

struct SystemHost;

#[async_trait::async_trait(?Send)]
impl CloudDeployHost for SystemHost {
    async fn fetch(&mut self, url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
        Source::parse(url)?.read(max_bytes).await
    }

    fn extract(&mut self, archive: &Path, destination: &Path) -> Result<(), String> {
        crate::self_update::install::extract_archive(archive, destination)
            .map_err(|error| format!("无法解压账号服务发行包：{error}"))
    }

    async fn deploy(
        &mut self,
        package: &Path,
        options: &DeployOptions,
        origin_file: &Path,
    ) -> Result<(), String> {
        let args = deploy_command_args(options, origin_file);
        let spawn_options = SpawnOptions {
            cwd: Some(package.to_path_buf()),
            ..SpawnOptions::with_stdio(StdioMode::Inherit)
        };
        let mut child = match spawn_process("node", &args, &spawn_options) {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(
                    "找不到 node。请先安装 Node.js（24.2 或更高版本），再运行 kiana cloud deploy。"
                        .into(),
                );
            }
            Err(error) => return Err(format!("无法启动 node：{error}")),
        };
        let code = wait_for_child_process(&mut child)
            .await
            .map_err(|error| format!("等待账号服务部署进程失败：{error}"))?;
        match code {
            Some(0) => Ok(()),
            Some(code) => Err(format!("账号服务部署失败，退出码 {code}")),
            None => Err("账号服务部署失败，进程被信号终止".into()),
        }
    }

    async fn confirm(&mut self, question: &str) -> Result<bool, String> {
        use std::io::{BufRead, Write};

        let stderr = std::io::stderr();
        let mut handle = stderr.lock();
        handle
            .write_all(question.as_bytes())
            .map_err(|error| error.to_string())?;
        handle.flush().map_err(|error| error.to_string())?;
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        Ok(affirmative(&line))
    }

    async fn save_origin(&mut self, origin: &str) -> Result<(), String> {
        kiana_config::cloud::save_origin(origin).map_err(|error| error.to_string())
    }

    async fn login(&mut self) -> Result<i32, String> {
        let executable = std::env::current_exe()
            .map_err(|error| format!("无法定位 kiana 可执行文件：{error}"))?;
        let program = executable.to_string_lossy().into_owned();
        let args = vec!["login".to_owned(), "--device-code".to_owned()];
        let options = SpawnOptions::with_stdio(StdioMode::Inherit);
        let mut child = spawn_process(&program, &args, &options)
            .map_err(|error| format!("无法启动 kiana login：{error}"))?;
        let code = wait_for_child_process(&mut child)
            .await
            .map_err(|error| format!("等待 kiana login 失败：{error}"))?;
        Ok(code.unwrap_or(1))
    }
}

#[cfg(test)]
mod tests;
