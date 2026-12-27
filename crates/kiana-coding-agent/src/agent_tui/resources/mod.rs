//! A view of the current Host. No second MCP clients or credential stores.
use super::*;
use crate::terminal_ui::{clean, style::*};
use kiana_core::source_info::SourceScope;
use kiana_session::resource_panels::{self as host, Action, ServerRow, SkillRow};

mod actions;
mod login;

#[derive(Default, Clone, Copy, PartialEq)]
enum Page {
    #[default]
    Servers,
    Server,
    Name,
    Transport,
    Scope,
    Confirm,
    Install,
    ConfirmInstall,
}

#[derive(Default)]
pub(super) struct Manager {
    page: Page,
    data: host::ResourceSnapshot,
    server: String,
    address: String,
    source: String,
    project: bool,
    login: Option<login::Login>,
    job: Option<tokio::task::JoinHandle<Result<String, String>>>,
    last: Option<Instant>,
    pub(super) failures: usize,
}

impl Drop for Manager {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort()
        }
    }
}

fn state(s: &ServerRow) -> String {
    let status = match s.state.as_str() {
        "connected" => "已连接",
        "connecting" => "连接中",
        "needs_auth" => "需要登录",
        "disabled" => "已停用",
        _ => "失败",
    };
    let scope = match s.source.as_str() {
        "project" => "项目",
        "user" => "用户",
        "local" => "本地",
        _ => "扩展",
    };
    format!("{scope}  ·  {status}  ·  {} 个工具", s.tools.len())
}

impl Manager {
    pub(super) fn next_deadline(&self, now: Instant, active: bool) -> Option<Instant> {
        if self.login.is_some() || self.job.is_some() {
            return Some(now + Duration::from_millis(25));
        }
        let interval = if active {
            Duration::from_millis(300)
        } else {
            Duration::from_secs(3)
        };
        Some(self.last.map_or(now, |at| at + interval))
    }

    fn current(&self) -> Option<&ServerRow> {
        self.data.mcp.servers.iter().find(|s| s.name == self.server)
    }
    pub(super) fn title(&self) -> &'static str {
        if self.login.is_some() {
            return "OAuth · 等待浏览器授权，可粘贴回调地址";
        }
        match self.page {
            Page::Servers => "MCP 服务器",
            Page::Server => "MCP 详情",
            Page::Name => "添加服务器 · 输入名称",
            Page::Transport => "本地命令或 HTTP(S) URL",
            Page::Scope => "选择保存范围",
            Page::Confirm => "连接测试前确认",
            Page::Install => "输入技能包来源",
            Page::ConfirmInstall => "确认安装到用户目录",
        }
    }
    pub(super) fn form(&self) -> bool {
        self.login.is_some() || matches!(self.page, Page::Name | Page::Transport | Page::Install)
    }
    fn server_actions(s: &ServerRow) -> Vec<Choice> {
        let mut items = Vec::new();
        if s.paused {
            items.push(Choice::new("resume", "恢复连接", "仅本会话"));
        } else if s.state != "disabled" {
            if s.state == "needs_auth" {
                items.push(Choice::new("login", "登录", "OAuth · 浏览器授权"));
            }
            items.push(Choice::new("reconnect", "重连", "重新获取工具"));
            if s.oauth && s.state != "needs_auth" {
                items.push(Choice::new("login", "登录", "OAuth · 重新授权"));
                items.push(Choice::new("logout", "退出登录", "清除此服务器的凭据"));
            }
            items.push(Choice::new("pause", "本会话停用", "保留配置"));
        }
        items
    }
    pub(super) fn rows(&self) -> Vec<Choice> {
        let mut items = Vec::new();
        match self.page {
            Page::Servers => {
                for s in &self.data.mcp.servers {
                    items.push(Choice::new(
                        format!("server:{}", s.name),
                        &s.name,
                        &state(s),
                    ));
                }
                if self.data.mcp.available {
                    items.push(Choice::new("add", "＋ 添加服务器", "本地命令或 URL"));
                } else {
                    items.push(Choice::new(
                        "info",
                        "MCP 已关闭",
                        "检查 --no-mcp 或扩展策略",
                    ));
                }
                if self.data.untrusted_project_mcp {
                    items.push(Choice::new("info", "项目未信任，已跳过", "/trust"));
                }
                for err in &self.data.mcp.errors {
                    items.push(Choice::new("error", err, "配置错误"))
                }
            }
            Page::Server => {
                if let Some(s) = self.current() {
                    items.extend(Self::server_actions(s));
                    if s.error.is_some() {
                        items.push(Choice::new("error", "查看完整错误", "保留在本地记录"))
                    }
                    for tool in &s.tools {
                        items.push(Choice::new("info", tool, "工具"))
                    }
                }
                items.push(Choice::new("back", "返回服务器列表", "Esc"));
            }
            Page::Scope => {
                items.push(Choice::new("user", "用户", "所有工作目录"));
                items.push(Choice::new(
                    "project",
                    "项目",
                    "需要信任 · 写入 .kiana/mcp.json",
                ));
            }
            Page::Confirm | Page::ConfirmInstall => {
                items.push(Choice::new("back", "取消", "Esc"));
                items.push(Choice::new(
                    "confirm",
                    if self.page == Page::ConfirmInstall {
                        "安装技能包"
                    } else if self.project {
                        "测试、批准并保存"
                    } else {
                        "测试并保存"
                    },
                    "仅继续你信任的来源",
                ));
            }
            _ => {}
        }
        items
    }

    fn details(&self) -> Vec<String> {
        if let Some(login) = &self.login {
            return login.details();
        }
        if self.job.is_some() {
            return vec!["正在处理，请等待连接或授权…".into()];
        }
        match self.page {
            Page::Server => self
                .current()
                .map(|s| {
                    let mut v = vec![format!("{}    {}", s.name, state(s))];
                    if let Some(error) = &s.error {
                        v.push(error.clone())
                    }
                    v
                })
                .unwrap_or_default(),
            Page::Name => vec!["字母、数字、点、下划线或短横线，最多 64 字符。".into()],
            Page::Transport => vec![
                r#"按空格分隔参数，含空格的路径请填 JSON 数组，如 ["node","my server.js"]"#.into(),
                "直接启动程序，不经过 shell。不要在地址或参数中粘贴密钥。".into(),
            ],
            Page::Confirm => vec![
                format!(
                    "{} · {} · {}",
                    self.server,
                    if self.project { "项目" } else { "用户" },
                    self.address
                ),
                "将启动程序或访问 URL。握手成功或确认需要 OAuth 后才保存，工具对当前会话直接可见。"
                    .into(),
            ],
            Page::Install => {
                vec!["与 kiana install 共用包管理器。可填本地路径、npm: 包名或 Git 来源。".into()]
            }
            Page::ConfirmInstall => vec![
                self.source.clone(),
                "包可能包含脚本和扩展。请核对来源，安装后刷新当前会话的技能。".into(),
            ],
            _ => vec![],
        }
    }
}

impl Ui {
    pub(super) fn skill_rows(&mut self) -> Vec<Choice> {
        self.manager.data = host::inventory(&self.session);
        let data = &self.manager.data;
        let mut items = vec![];
        for (i, s) in data.skills.iter().enumerate() {
            let scope = match s.scope {
                SourceScope::Project => "项目",
                SourceScope::User => "用户",
                SourceScope::Temporary => "临时",
            };
            let status = if s.loaded {
                "已启用"
            } else if !s.enabled {
                "已停用"
            } else {
                "未加载"
            };
            let mut hint = format!("{scope} · {status} · {}  {}", s.source, s.description);
            if let Some(first) = s.unsupported.first() {
                hint.push_str(&format!(" · 未生效 {} 项：{first}", s.unsupported.len()));
            }
            items.push(Choice::new(
                i.to_string(),
                &format!("/skill:{}", s.name),
                &hint,
            ));
        }
        for error in &data.skill_errors {
            items.push(Choice::new("error", error, "加载诊断"))
        }
        items.push(Choice::new("install", "＋ 从来源安装", "kiana install"));
        items
    }
    pub(super) fn resource_lines(
        &self,
        title: &str,
        w: usize,
        cap: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> Vec<String> {
        let t = self.theme;
        let items = self.choices();
        let mut lines = vec![t.ink(Hint, &clip(title, w))];
        let detail = if self.manager.job.is_some() || self.picker == Some(Picker::Resources) {
            self.manager.details()
        } else {
            items
                .get(self.selected)
                .and_then(|choice| self.selected_skill(choice).ok())
                .map(|row| {
                    let mut lines = vec![row.path.clone()];
                    lines.extend(row.unsupported.iter().cloned());
                    lines
                })
                .unwrap_or_default()
        };
        for (i, line) in detail
            .iter()
            .flat_map(|s| wrap(&clean(s), w))
            .take(cap.saturating_sub(3).min(6))
            .enumerate()
        {
            lines.push(t.ink(if i == 0 { Text } else { Peach }, &line));
        }
        if self.manager.login.is_none() && (!items.is_empty() || !self.manager.form()) {
            hits.choices(
                y + lines.len(),
                self.selected,
                items.len(),
                cap - lines.len(),
                Target::Choice,
            );
            lines.extend(menu::choices(
                t,
                &items,
                self.selected,
                w,
                cap - lines.len(),
            ))
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::providers::faux::faux_provider;
    use kiana_config::auth::storage::AuthStorage;
    use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
    use kiana_config::settings::SettingsManager;
    use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
    use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_session_core::session_manager::SessionManager;
    use std::sync::Arc;
    use tokio::task::LocalSet;

    #[tokio::test(flavor = "current_thread")]
    async fn skill_rows_show_unsupported_items() {
        let dir = tempfile::tempdir().unwrap();
        LocalSet::new()
            .run_until(async {
                let cwd = dir.path().join("ws");
                let agent_dir = dir.path().join("agent");
                let skill_dir = agent_dir.join("skills").join("panel-bad");
                std::fs::create_dir_all(&cwd).unwrap();
                std::fs::create_dir_all(&skill_dir).unwrap();
                std::fs::write(
                    skill_dir.join("SKILL.md"),
                    "---\nname: panel-bad\ndescription: x\nmodel: ghost-model\nargument-hint: \"<file>\"\nauthor: someone\n---\n\nBody\n",
                )
                .unwrap();
                let cwd_str = cwd.to_string_lossy().into_owned();
                let agent_dir_str = agent_dir.to_string_lossy().into_owned();
                let settings = SettingsManager::in_memory(Default::default());
                #[allow(
                    clippy::arc_with_non_send_sync,
                    reason = "thread-local resource loader"
                )]
                let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                    cwd: cwd_str.clone(),
                    agent_dir: agent_dir_str.clone(),
                    settings_manager: Some(settings.clone()),
                    ..Default::default()
                }));
                loader.reload(None).await.unwrap();
                let faux = faux_provider();
                let mut runtime_options = CreateModelRuntimeOptions::with_credentials(Arc::new(
                    AuthStorage::in_memory(Default::default()),
                ));
                runtime_options.refresh_on_create = Some(false);
                let model_runtime = ModelRuntime::create(runtime_options).await.unwrap();
                model_runtime
                    .register_native_provider(faux.provider.clone())
                    .unwrap();
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd_str.clone()),
                    agent_dir: Some(agent_dir_str),
                    model: faux.get_model(None).cloned(),
                    model_runtime: Some(model_runtime),
                    resource_loader: Some(loader),
                    session_manager: Some(SessionManager::in_memory(&cwd_str, None, None).unwrap()),
                    settings_manager: Some(settings),
                    no_tools: Some(NoTools::All),
                    memory_enabled_override: Some(false),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                session.bind_extensions(Default::default()).await;
                let mut ui = Ui::new(
                    session.clone(),
                    Launch {
                        cwd: session.session_cwd(),
                        work: false,
                        local_project: true,
                        messages: Vec::new(),
                        images: Vec::new(),
                        benchmark: false,
                        inline: false,
                    },
                    false,
                );
                let rows = ui.skill_rows();
                let row = rows
                    .iter()
                    .find(|choice| choice.label == "/skill:panel-bad")
                    .expect("skill row");
                assert!(row.hint.contains("未生效 3 项"), "{}", row.hint);
                assert!(
                    row.hint.contains("model：找不到模型 `ghost-model`"),
                    "{}",
                    row.hint
                );
                session.dispose();
            })
            .await;
    }
}
