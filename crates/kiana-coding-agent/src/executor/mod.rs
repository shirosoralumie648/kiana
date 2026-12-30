//! Resident receiver for the signed-in device. The foreground supervisor
//! owns one private journal, the mesh transport and ordinary Work children.
use crate::cli::setup::Output;
use kiana_config::cloud::{DeviceSession, load_device_session, now_ms};
use kiana_core::config::{get_agent_dir, is_offline_mode_enabled};
use kiana_protocol::mesh_sync::relay::{
    MeshCapability, MeshTaskDispatch, MeshTaskStatus, MeshWireFrame as Frame,
    work::{WorkApproval, WorkMessage, WorkResult, WorkState},
};
use kiana_server::mesh_client::{MeshClientError, MeshLocalCeiling};
use kiana_session::personal_home::portfolio::{self, approvals::ApprovalInbox};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::mpsc;

mod journal;
use kiana_server::mesh_client::channel as link;
mod readiness;
mod service;
mod tickets;

const HELP: &str = "kiana daemon --executor --allow-root <目录>... [--project <已登记别名>]...\n    [--project-description <别名=公开给账号规划模型的简介>]...
                      [--allow-write [--allow-execute [--allow-network]]]
kiana daemon status [--json]
kiana daemon pause | resume | stop

登录后在前台接单。先在项目里执行 kiana work link <别名>。
默认只允许读取已登记的项目。--project 可进一步缩小范围。
暂停仅拒绝新任务，停止会中断未完成的派工。";

pub(crate) async fn cli(args: &[String], blocked: bool, output: &Output) -> i32 {
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    match run(&args, blocked, output).await {
        Ok(s) => {
            if !s.is_empty() {
                output.write_line_stdout(&s);
            }
            0
        }
        Err(reason) => {
            output.write_line_stderr(&format!("Error: {reason}"));
            2
        }
    }
}

async fn run(args: &[&str], blocked: bool, output: &Output) -> Result<String, String> {
    if matches!(
        args,
        [] | ["--help" | "help" | "-h"] | ["--executor", "--help"]
    ) {
        return Ok(HELP.into());
    }
    if blocked {
        return Err("设备管理需要启用本机配置和持久目录。".into());
    }
    let files = journal::Files::new(&get_agent_dir())?;
    match args {
        ["status"] | ["status", "--json"] => files.status(args.len() == 2),
        ["pause" | "resume" | "stop"] => files.control(args[0]),
        ["--executor", flags @ ..] => {
            if is_offline_mode_enabled() || flags.contains(&"--offline") {
                return Err("离线模式不能连接派工中继。".into());
            }
            let config = Config::parse(flags)?;
            kiana_core::tracing::info!(
                target: "kiana::executor",
                "executor_config projects={} allow_write={} allow_execute={} allow_network={}",
                config.projects.len(),
                config.ceiling.allow_write,
                config.ceiling.allow_execute,
                config.ceiling.allow_network
            );
            let session = load_device_session()
                .map_err(|e| e.to_string())?
                .ok_or("请先运行 kiana login --device-code。")?;
            let _guard = files.lock()?.ok_or("本机执行者已经启动。")?;
            let report = readiness::preflight(&config).await;
            if report.ready() {
                output.write_line_stdout(&format!(
                    "已启动本机执行者。执行者使用 {} 模型。使用 kiana daemon status 查看接单状态。",
                    report.model.as_deref().unwrap_or("当前默认")
                ));
            } else {
                output.write_line_stdout("本机执行者未就绪，暂不接单：");
                for line in report.lines() {
                    output.write_line_stdout(&line);
                }
                output.write_line_stdout("使用 kiana daemon status 查看接单状态。");
            }
            let mut supervisor =
                service::Supervisor::open(files, config, Arc::new(session), report)?;
            supervisor.run().await?;
            Ok("执行者已停止。".into())
        }
        _ => Err(HELP.into()),
    }
}

struct Config {
    agent: PathBuf,
    custom: Option<PathBuf>,
    root: PathBuf,
    ceiling: MeshLocalCeiling,
    names: Vec<String>,
    projects: BTreeMap<String, PathBuf>,
    descriptions: BTreeMap<String, String>,
}

impl Config {
    fn parse(mut flags: &[&str]) -> Result<Self, String> {
        let mut ceiling = MeshLocalCeiling::default();
        let mut names = Vec::new();
        let mut descriptions = BTreeMap::new();
        while let [flag, rest @ ..] = flags {
            flags = rest;
            match *flag {
                "--allow-write" => {
                    ceiling.allow_write = true;
                    ceiling.require_step_up_for_writes = false;
                }
                "--allow-execute" => ceiling.allow_execute = true,
                "--allow-network" => ceiling.allow_network = true,
                "--project-description" => {
                    let [arg, tail @ ..] = flags else {
                        return Err(HELP.into());
                    };
                    flags = tail;
                    let (alias, about) = arg.split_once('=').ok_or(HELP)?;
                    if about.trim().is_empty()
                        || about.len() > 256
                        || about.chars().any(char::is_control)
                        || descriptions
                            .insert(alias.to_owned(), about.trim().to_owned())
                            .is_some()
                    {
                        return Err("项目简介须唯一，长度为 1 到 256 字节。".into());
                    }
                }
                "--allow-root" | "--project" => {
                    let [arg, tail @ ..] = flags else {
                        return Err(HELP.into());
                    };
                    flags = tail;
                    if *flag == "--project" {
                        names.push(arg.to_string());
                    } else {
                        let root = Path::new(arg)
                            .canonicalize()
                            .ok()
                            .filter(|p| p.is_dir())
                            .ok_or("--allow-root 需要已存在的目录。")?;
                        ceiling.allowed_workspace_roots.push(root);
                    }
                }
                _ => return Err(HELP.into()),
            }
        }
        if ceiling.allowed_workspace_roots.is_empty()
            || (ceiling.allow_execute && !ceiling.allow_write)
            || (ceiling.allow_network && !ceiling.allow_execute)
        {
            return Err(HELP.into());
        }
        let (agent, custom) = crate::work_cli::portfolio::profile(Default::default());
        let root = kiana_session::workspace_home::root(&agent, custom.as_deref());
        let projects = Self::scan(&root, &ceiling, &names)?;
        if descriptions
            .keys()
            .any(|alias| !projects.contains_key(alias))
        {
            return Err("只能描述本次开放的已登记项目。".into());
        }
        if projects.len() > 64 {
            return Err("最多开放 64 个项目，请用 --project 限定范围。".into());
        }
        if projects.is_empty() || names.iter().any(|name| !projects.contains_key(name)) {
            return Err(
                "范围内找不到已登记项目。请核对 kiana work link、--project 和 --allow-root。"
                    .into(),
            );
        }
        Ok(Self {
            agent,
            custom,
            root,
            ceiling,
            names,
            projects,
            descriptions,
        })
    }

    /// 重新扫描已登记项目，让新 `work link` 的项目无需重启执行者就能接单。
    fn refresh(&mut self) -> Result<bool, String> {
        let projects = Self::scan(&self.root, &self.ceiling, &self.names)?;
        if projects.len() > 64 {
            return Err("最多开放 64 个项目，请用 --project 限定范围。".into());
        }
        let changed = projects != self.projects;
        self.projects = projects;
        Ok(changed)
    }

    fn scan(
        root: &Path,
        ceiling: &MeshLocalCeiling,
        names: &[String],
    ) -> Result<BTreeMap<String, PathBuf>, String> {
        let all = portfolio::inspect(root)?;
        Ok(all["projects"]
            .as_array()
            .ok_or("无法读取项目登记。")?
            .iter()
            .filter_map(Value::as_str)
            .filter(|alias| names.is_empty() || names.iter().any(|s| s == alias))
            .filter_map(|alias| {
                let site = portfolio::terminal_location(root, alias).ok()?;
                ceiling
                    .allowed_workspace_roots
                    .iter()
                    .any(|p| site.starts_with(p))
                    .then(|| (alias.to_owned(), site))
            })
            .collect::<BTreeMap<_, _>>())
    }

    async fn advertise(
        &self,
        session: &DeviceSession,
        available: bool,
        not_ready: Option<&str>,
    ) -> Result<(), String> {
        let mut caps = Vec::new();
        let mut names = Vec::new();
        let ready = not_ready.is_none();
        if available && ready {
            names.extend(self.projects.keys().cloned());
            caps.push(MeshCapability::Filesystem);
            if self.ceiling.allow_execute {
                caps.extend([
                    MeshCapability::Shell,
                    MeshCapability::Git,
                    MeshCapability::Build,
                ]);
            }
        }
        let empty = BTreeMap::new();
        let descriptions: BTreeMap<_, _> = if available && ready {
            self.descriptions
                .iter()
                .filter(|(alias, _)| self.projects.contains_key(*alias))
                .map(|(alias, about)| (alias.clone(), about.clone()))
                .collect()
        } else {
            empty
        };
        tokio::time::timeout(
            Duration::from_secs(4),
            session.update_executor(
                &names,
                &descriptions,
                &caps,
                available && ready && self.ceiling.allow_write,
                available && ready && self.ceiling.allow_network,
                not_ready,
            ),
        )
        .await
        .map_err(|_| "设备能力登记超时。")?
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests;
