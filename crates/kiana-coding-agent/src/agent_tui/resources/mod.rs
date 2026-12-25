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
            items.push(Choice::new(
                i.to_string(),
                &format!("/skill:{}", s.name),
                &format!("{scope} · {status} · {}  {}", s.source, s.description),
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
                .map(|row| vec![row.path.clone()])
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
