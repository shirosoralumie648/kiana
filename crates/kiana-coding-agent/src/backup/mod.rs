//! Optional, encrypted session backup. No local daemon or cloud request is
//! needed for a default installation. Only a user-level preference may allow
//! uploads, and that preference is checked again before each part.
mod archives;
mod files;
mod history;
mod keys;
mod portable;
mod remote;
mod restore;
mod snapshot;
mod source;

use crate::Output;
use kiana_config::cloud::{DeviceSession, load_device_session};
use kiana_core::{
    config::{get_agent_dir, is_offline_mode_enabled},
    file_lock::FileLock,
};
use kiana_json::js_object::stringify;
use remote::Remote;
use serde_json::json;
use source::Policy;
use std::{path::Path, time::Duration};

type Result<T> = std::result::Result<T, String>;
const USAGE: &str = "kiana backup status [--json] [--offline]
kiana backup now [--json]
kiana backup restore [会话 ID、项目别名或备份 ID] [--copy|--skip-existing] [--merge|--map=<备份ID>=<绝对目录> ...] [--json]
kiana backup restore --dry-run [会话 ID、项目别名或备份 ID] [--map=<备份ID>=<绝对目录> ...] [--json]
kiana backup key export <新文件>
kiana backup key import <私密文件>
kiana backup key rotate <旧密钥归档文件> --confirm-empty-cloud

默认关闭。使用 kiana config set backup.enabled true 后会自动备份对话文本。
backup.content 可选 text 或 full，full 另存工具记录与压缩摘要。
backup.includeThinking 单独控制思考正文，默认关闭。
试还原会在隔离临时目录中真实读取、解密并解析备份，逐项报告可恢复、冲突、缺失、
版本不兼容和无法打开，并列出未包含内容；不改动现有会话、工作目录和恢复目录，
不执行历史命令、不启动定时任务、不重发外部请求。正式恢复仍需另行运行 kiana backup restore。
恢复到另一台设备前，先安全转移密钥文件。云端不能替你找回密钥。";
const NEED_SESSION: &str = "请先执行 kiana login --device-code 登录。";
const BUSY: &str = "本机已有备份或恢复任务。";
const NOTES: &[&str] = &[
    "试还原只在隔离临时目录中读取、解密和解析，没有修改现有会话、工作目录或正式恢复目录。",
    "不会执行历史命令、不会启动定时任务、不会重发外部请求。",
    "文件能打开不代表外部动作曾经成功，也不代表任务可以直接续跑；正式恢复后仍需自行核对并重新选择。",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Status {
    Restorable,
    Conflict,
    Missing,
    Incompatible,
    Failed,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::Restorable => "restorable",
            Self::Conflict => "conflict",
            Self::Missing => "missing",
            Self::Incompatible => "incompatible",
            Self::Failed => "failed",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Restorable => "可恢复",
            Self::Conflict => "冲突",
            Self::Missing => "缺失",
            Self::Incompatible => "版本不兼容",
            Self::Failed => "无法打开",
        }
    }
}

pub(super) struct Check {
    pub(super) stream: String,
    pub(super) label: Option<String>,
    pub(super) kind: Option<&'static str>,
    pub(super) project: Option<String>,
    pub(super) status: Status,
    pub(super) detail: String,
    pub(super) hint: String,
}

pub(super) struct Report {
    pub(super) items: Vec<Check>,
    pub(super) destinations: Vec<restore::Destination>,
    pub(super) not_included: Vec<String>,
    pub(super) hints: Vec<String>,
    pub(super) temp_cleaned: bool,
    pub(super) notes: Vec<String>,
}

impl Report {
    pub(super) fn json(&self) -> String {
        let items = self
            .items
            .iter()
            .map(|check| {
                json!({
                    "stream": &check.stream,
                    "label": &check.label,
                    "kind": check.kind,
                    "project": &check.project,
                    "status": check.status.as_str(),
                    "statusLabel": check.status.label(),
                    "detail": &check.detail,
                    "hint": &check.hint,
                })
            })
            .collect::<Vec<_>>();
        let destinations = self
            .destinations
            .iter()
            .map(|row| {
                json!({
                    "stream": row.stream, "project": row.project,
                    "directory": row.directory, "sessions": 1,
                })
            })
            .collect::<Vec<_>>();
        stringify(&json!({
            "items": items,
            "destinations": destinations,
            "notIncluded": &self.not_included,
            "hints": &self.hints,
            "tempCleaned": self.temp_cleaned,
            "notes": &self.notes,
        }))
    }

    pub(super) fn text(&self) -> String {
        let mut lines = vec![format!(
            "试还原结果：共 {} 项（未写入现有会话、工作目录或恢复目录）。",
            self.items.len()
        )];
        for row in &self.destinations {
            lines.push(format!(
                "去向：来源 {}（备份 {}） → {} → 1 个会话",
                row.project.replace(char::is_control, " "),
                row.stream,
                row.directory
                    .to_string_lossy()
                    .replace(char::is_control, " ")
            ));
        }
        for check in &self.items {
            let kind = match check.kind {
                Some("session") => "会话",
                Some("artifact") => "交付文件",
                _ => "备份",
            };
            let label = check.label.as_deref().unwrap_or("无法识别");
            let project = check.project.as_deref().unwrap_or("未知");
            lines.push(format!(
                "- [{}] {} {} · 备份 {} · 项目 {}",
                check.status.label(),
                kind,
                label,
                check.stream,
                project
            ));
            if !check.detail.is_empty() {
                lines.push(format!("  说明：{}", check.detail));
            }
            if !check.hint.is_empty() {
                lines.push(format!("  下一步：{}", check.hint));
            }
        }
        if !self.not_included.is_empty() {
            lines.push(format!("未包含：{}", self.not_included.join("、")));
        }
        for hint in &self.hints {
            lines.push(format!("提示：{hint}"));
        }
        lines.push(format!(
            "临时文件：{}",
            if self.temp_cleaned {
                "已清理"
            } else {
                "未能确认清理，请手动检查临时目录"
            }
        ));
        for note in &self.notes {
            lines.push(format!("注意：{note}"));
        }
        lines.join("\n")
    }
}

fn lock(dir: &Path) -> Result<FileLock> {
    FileLock::try_acquire_exclusive(dir.join(".backup.lock"))
        .map_err(|_| BUSY)?
        .ok_or_else(|| BUSY.into())
}
fn device() -> Result<DeviceSession> {
    load_device_session()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| NEED_SESSION.into())
}

#[derive(Default)]
struct Progress {
    changed: usize,
    bytes: usize,
    unchanged: usize,
    skipped: usize,
}
async fn upload(dir: &Path) -> Result<Progress> {
    let policy = Policy::load(dir)?;
    policy.require(dir)?;
    let session = device()?;
    let _guard = lock(dir)?;
    let mut remote = Remote::connect(session).await?;
    let keys = remote.keys(dir, true)?;
    let mut report = Progress::default();
    let sources = {
        let policy = policy.clone();
        let root = dir.to_owned();
        tokio::task::spawn_blocking(move || policy.sources(&root))
            .await
            .map_err(|_| BUSY)??
    };
    for source in sources {
        policy.require(dir)?;
        let root = dir.to_owned();
        let selected = policy.clone();
        let snapshot = tokio::task::spawn_blocking(move || source.read(&root, &selected))
            .await
            .map_err(|_| BUSY)??;
        let Some((item, data)) = snapshot else {
            report.skipped += 1;
            continue;
        };
        let count = remote.upload(&keys, &policy, dir, item, &data).await?;
        if count == 0 {
            report.unchanged += 1;
        } else {
            report.changed += 1;
            report.bytes += count;
        }
    }
    Ok(report)
}

async fn status(dir: &Path, offline: bool, as_json: bool) -> Result<String> {
    let policy = Policy::load(dir)?;
    let session = load_device_session().map_err(|e| e.to_string())?;
    let local = session
        .as_ref()
        .is_some_and(|s| keys::local(dir, &keys::account(s)));
    let logged_in = session.is_some();
    let mut items = vec![];
    if !offline && let Some(session) = session {
        let server = Remote::connect(session).await?;
        items.extend(server.heads.into_values().map(|head| {
            json!({
                "id":head.stream,"parts":head.parts,"committed":head.committed,
                "updatedAt":head.updated_at,"bytes":head.length
            })
        }));
    }
    if as_json {
        return Ok(stringify(
            &json!({"enabled":policy.enabled,"scope":policy.scope,"offline":offline,
            "content":policy.content,"includeThinking":policy.include_thinking,
            "loggedIn":logged_in,"hasKey":local,"items":items}),
        ));
    }
    let mut text = format!(
        "自动备份{} · 范围 {} · 内容 {} · 思考{} · 本机密钥{}",
        if policy.enabled {
            "已开启"
        } else {
            "已关闭"
        },
        stringify(&json!(policy.scope)),
        stringify(&json!(policy.content)),
        if policy.include_thinking {
            "已包含"
        } else {
            "已排除"
        },
        if local { "已保存" } else { "未设置" }
    );
    if offline {
        text.push_str("\n离线模式，未连接云端。");
    } else if !logged_in {
        text.push('\n');
        text.push_str(NEED_SESSION);
    } else if items.is_empty() {
        text.push_str("\n云端暂无备份。");
    }
    for item in items {
        let t =
            chrono::DateTime::from_timestamp_millis(item["updatedAt"].as_i64().unwrap_or_default())
                .map(|v| v.to_rfc3339())
                .unwrap_or_default();
        text.push_str(&format!(
            "\n{}  {}  {} 字节  已完成分片 {}/{}",
            item["id"].as_str().unwrap_or_default(),
            t,
            item["bytes"],
            item["committed"],
            item["parts"]
        ));
    }
    if local {
        text.push_str("\n请在原设备上执行 kiana backup key export <新文件> 并离线保管。");
    }
    Ok(text)
}

async fn command(words: &[&str], offline: bool, as_json: bool, output: &Output) -> Result<String> {
    let dir = get_agent_dir();
    match words {
        [] | ["status"] => status(&dir, offline, as_json).await,
        ["key", "export", path] => {
            let _guard = lock(&dir)?;
            keys::export(&dir, &keys::account(&device()?), Path::new(path))?;
            Ok("已写入恢复密钥。请通过私密渠道转移，仅限同一服务和同一账号。".into())
        }
        _ if offline => Err("离线模式下不会上传或下载备份。".into()),
        ["now"] => {
            let p = upload(&dir).await?;
            if as_json {
                return Ok(stringify(
                    &json!({"changed":p.changed,"unchanged":p.unchanged,"bytes":p.bytes,"skipped":p.skipped}),
                ));
            }
            Ok(format!(
                "已备份 {} 项，新增 {} 字节。{} 项无变化，{} 项未纳入。\n请妥善保管 kiana backup key export 导出的恢复文件。",
                p.changed, p.bytes, p.unchanged, p.skipped
            ))
        }
        ["key", "import", path] => {
            let _guard = lock(&dir)?;
            let server = Remote::connect(device()?).await?;
            keys::import(
                &dir,
                &keys::account(&server.session),
                Path::new(path),
                server.vault(),
            )?;
            Ok("恢复密钥已保存。可执行 kiana backup restore。".into())
        }
        ["key", "rotate", archive, "--confirm-empty-cloud"] => {
            let _guard = lock(&dir)?;
            let server = Remote::connect(device()?).await?;
            if !server.heads.is_empty() {
                return Err("云端还有备份。请先在网页备份页核对并清空旧备份。".into());
            }
            keys::rotate(&dir, &keys::account(&server.session), Path::new(archive))?;
            Ok("已创建新备份密钥。请导出新的恢复密钥，并执行 kiana backup now。".into())
        }
        ["restore", args @ ..] if args.contains(&"--dry-run") => {
            let server = Remote::connect(device()?).await?;
            let keys = restore::load_keys(&dir, &server)?;
            let report = restore::trial(&dir, &server, &keys, args).await?;
            if as_json {
                return Ok(report.json());
            }
            Ok(report.text())
        }
        ["restore", args @ ..] => {
            let _guard = lock(&dir)?;
            let server = Remote::connect(device()?).await?;
            let keys = server.keys(&dir, false)?;
            let (files, plan) = restore::run(&dir, &server, &keys, args, output, as_json).await?;
            if as_json {
                let destinations = plan
                    .iter()
                    .map(|row| {
                        json!({"stream":row.stream,
                    "project":row.project,"directory":row.directory,"sessions":1,
                        "restored":row.saved.is_some(),"file":row.saved})
                    })
                    .collect::<Vec<_>>();
                return Ok(stringify(
                    &json!({"restored":files.len(),"files":files,"destinations":destinations}),
                ));
            }
            let mut lines = vec![format!(
                "已恢复 {} 项。运行 /resume 查看会话。",
                files.len()
            )];
            lines.extend(plan.iter().map(|row| {
                format!(
                    "来源 {}（备份 {}） → {} → 计划 1 个会话（{}）",
                    row.project.replace(char::is_control, " "),
                    row.stream,
                    row.directory
                        .to_string_lossy()
                        .replace(char::is_control, " "),
                    if row.saved.is_some() {
                        "已恢复"
                    } else {
                        "已跳过"
                    }
                )
            }));
            lines.extend(
                files
                    .iter()
                    .map(|path| path.to_string_lossy().replace(char::is_control, " ")),
            );
            Ok(lines.join("\n"))
        }
        _ => Err(USAGE.into()),
    }
}

pub(crate) async fn cli(args: &[String], blocked: bool, output: &Output) -> i32 {
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    if matches!(args.as_slice(), ["-h" | "--help" | "help"]) {
        output.write_line_stdout(USAGE);
        return 0;
    }
    if blocked || args.contains(&"--no-config") || args.contains(&"--ephemeral") {
        output.write_line_stderr("临时模式或禁用配置时无法操作备份。");
        return 2;
    }
    let offline = is_offline_mode_enabled() || args.contains(&"--offline");
    let as_json = args.contains(&"--json");
    let words = args
        .iter()
        .copied()
        .filter(|arg| !matches!(*arg, "--offline" | "--json"))
        .collect::<Vec<_>>();
    match command(&words, offline, as_json, output).await {
        Ok(text) => {
            output.write_line_stdout(&text);
            0
        }
        Err(e) => {
            output.write_line_stderr(&e);
            1
        }
    }
}

/// Poll during long sessions and make a bounded final attempt after the
/// journal has been flushed. A timeout leaves previous snapshots readable.
pub(crate) async fn during<F: std::future::Future>(permitted: bool, session: F) -> F::Output {
    let dir = get_agent_dir();
    if !permitted || is_offline_mode_enabled() || !Policy::load(&dir).is_ok_and(|p| p.enabled) {
        return session.await;
    }
    let worker = async {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let _ = upload(&dir).await;
        }
    };
    let result = tokio::select! {
        value=session=>value,
        ()=worker=>unreachable!(),
    };
    let _ = tokio::time::timeout(Duration::from_secs(15), upload(&dir)).await;
    result
}

#[cfg(test)]
mod tests;
