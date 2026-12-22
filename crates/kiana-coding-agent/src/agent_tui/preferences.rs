//! A small common editor. Keep high-risk choices (bypass, shell commands) in
//! the existing dedicated confirmation and user configuration flows.
use super::*;
use kiana_ai::models::thinking::get_supported_thinking_levels;
use kiana_config::settings::schema::{NotifyMode, ThinkingDisplay, ToolDisplay};
use kiana_policy::PermissionMode;
use kiana_session::agent_session::ModelMutationOptions;

const DISPLAY: &[(&str, &str)] = &[
    ("hidden", "隐藏"),
    ("collapsed", "折叠"),
    ("expanded", "展开"),
];
const TOOLS: &[(&str, &str)] = &[
    ("compact", "紧凑"),
    ("grouped", "按轮分组"),
    ("detailed", "详细"),
];
const NOTIFY: &[(&str, &str)] = &[("bell", "终端响铃"), ("osc9", "桌面提醒"), ("off", "关闭")];

fn scope(default: bool) -> &'static str {
    if default {
        "已设为默认"
    } else {
        "本会话"
    }
}

impl Ui {
    pub(super) async fn settings_command(&mut self, args: &str) -> Result<(), String> {
        self.idle()?;
        let manager = self.session.settings_manager();
        if args.is_empty() {
            self.open_panel(Panel::Settings, self.preference_rows());
            return Ok(());
        }
        let (key, value) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let value = value.trim();
        match key {
            "telemetry.product" => self
                .feed
                .note(false, crate::product::settings(&manager, args)?),
            "permissions.mode" => {
                let mode = PermissionMode::parse(value).ok_or("请指定权限档位。")?;
                self.default_permission(mode).await?;
            }
            _ => {
                let action = if value.is_empty() { "get" } else { "set" };
                let text = self.config_value(&format!("{action} {args}")).await?;
                manager.flush().await;
                self.refresh_preferences();
                self.feed.note(false, text);
            }
        }
        Ok(())
    }

    pub(super) fn refresh_preferences(&mut self) {
        self.feed.set_tools(
            self.session
                .settings_manager()
                .get_settings()
                .ui
                .and_then(|ui| ui.tools)
                .unwrap_or_default(),
        );
        if !self.work {
            self.feed
                .set_thinking(self.session.settings_manager().get_ui_thinking());
        }
    }

    fn preference_rows(&self) -> Vec<Choice> {
        let settings = self.session.settings_manager();
        let ui = settings.get_settings().ui.unwrap_or_default();
        let model = self.session.model();
        let default_model = model.as_ref().is_some_and(|m| {
            settings.get_default_model().as_ref() == Some(&m.id)
                && settings.get_default_provider().as_ref() == Some(&m.provider)
        });
        let model = model.map_or_else(|| "未选择".into(), |m| format!("{}/{}", m.provider, m.id));
        let level = self.session.thinking_level();
        let permission = self
            .session
            .permission_mode()
            .unwrap_or(PermissionMode::Default);
        let saved = settings.get_global_settings().raw("permissions");
        let default_permission = saved
            .as_ref()
            .is_some_and(|v| v["mode"] == permission.as_str());
        let thought = match ui.thinking.unwrap_or_default() {
            ThinkingDisplay::Hidden => 0,
            ThinkingDisplay::Collapsed => 1,
            ThinkingDisplay::Expanded => 2,
        };
        let tools = match ui.tools.unwrap_or_default() {
            ToolDisplay::Compact => 0,
            ToolDisplay::Grouped => 1,
            ToolDisplay::Detailed => 2,
        };
        let notify = match ui.notify.unwrap_or_default() {
            NotifyMode::Bell => NOTIFY[0].1,
            NotifyMode::Osc9 => NOTIFY[1].1,
            NotifyMode::Off => NOTIFY[2].1,
            NotifyMode::Command => "自定义命令",
        };
        let on = crate::product::preference(&settings);
        let row = |id: &str, title: &str, value: &str, saved: bool| {
            Choice::new(id, title, &format!("{} · {value}", scope(saved)))
        };
        vec![
            row("model", "模型 · 默认模型", &model, default_model),
            row(
                "effort",
                "模型 · 思考强度",
                model_catalog::effort_label(&format!("{level:?}").to_lowercase()),
                settings.get_default_thinking_level() == Some(level),
            ),
            row(
                "mode",
                "权限 · 默认档位",
                permission.ui_label(),
                default_permission,
            ),
            row("ui.thinking", "界面 · 思考显示", DISPLAY[thought].1, true),
            row("ui.tools", "界面 · 工具显示", TOOLS[tools].1, true),
            row("ui.notify", "提醒 · 完成与审批", notify, true),
            row(
                "ui.resumeInterrupted",
                "恢复 · 自动继续未回答的问题",
                if settings.resume_interrupted() {
                    "开启"
                } else {
                    "关闭"
                },
                true,
            ),
            row(
                "compaction.enabled",
                "上下文 · 自动压缩",
                if settings.get_compaction_enabled() {
                    "开启"
                } else {
                    "关闭"
                },
                true,
            ),
            row(
                "telemetry.product",
                "隐私 · 匿名使用数据",
                if on { "开启" } else { "关闭" },
                true,
            ),
        ]
    }

    pub(super) async fn preferences_key(&mut self, key: &str) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        if is("escape") || is("ctrl+c") || is("backspace") {
            self.close_picker();
        } else if is("up") || is("down") {
            self.selected = menu::cycle(self.selected, self.picker_rows.len(), is("down"));
        } else if is("left") || is("right") || is("enter") {
            let id = self
                .picker_rows
                .get(self.selected)
                .ok_or("请重新打开设置。")?
                .id
                .clone();
            let index = self.selected;
            self.change_preference(&id, !is("left"), is("enter"))
                .await?;
            if self.picker == Some(Picker::Panel(Panel::Settings)) {
                self.picker_rows = self.preference_rows();
                self.selected = index;
            }
        }
        Ok(())
    }

    async fn default_permission(&mut self, mode: PermissionMode) -> Result<(), String> {
        self.local_settings()?;
        if mode.is_bypass() {
            return Err("请在 /permissions 中单独确认完全访问权限。".into());
        }
        self.selection.set_scope(true);
        self.apply_permission(mode).await
    }

    async fn change_preference(
        &mut self,
        id: &str,
        forward: bool,
        enter: bool,
    ) -> Result<(), String> {
        let settings = self.local_settings()?;
        let options = ModelMutationOptions {
            persist: Some(true),
        };
        match id {
            "model" if enter => {
                self.model("").await?;
                self.selection.set_scope(true);
                return Ok(());
            }
            "model" => {
                let models = model_catalog::available(&self.session);
                let current = self.session.model();
                let index = models.iter().position(|m| {
                    current
                        .as_ref()
                        .is_some_and(|c| c.id == m.id && c.provider == m.provider)
                });
                let index = index.map_or(0, |i| menu::cycle(i, models.len(), forward));
                let next = models.get(index).ok_or("请先通过 /model 添加上游。")?;
                self.preview_model_switch(next.clone(), None, true).await?;
            }
            "effort" => {
                let model = self.session.model().ok_or("请先选择模型。")?;
                let levels = get_supported_thinking_levels(&model);
                if !self.session.supports_thinking() || levels.len() < 2 {
                    return Err("当前模型没有可调的思考强度。".into());
                }
                let index = levels
                    .iter()
                    .position(|l| *l == self.session.thinking_level())
                    .unwrap_or(0);
                self.session
                    .set_thinking_level(levels[menu::cycle(index, levels.len(), forward)], options);
            }
            "mode" => {
                let modes: Vec<_> = PermissionMode::DISPLAY_ORDER
                    .into_iter()
                    .filter(|m| !m.is_bypass())
                    .collect();
                let index = modes
                    .iter()
                    .position(|m| Some(*m) == self.session.permission_mode())
                    .unwrap_or(0);
                self.default_permission(modes[menu::cycle(index, modes.len(), forward)])
                    .await?;
            }
            "compaction.enabled" => {
                self.autocompact(if settings.get_compaction_enabled() {
                    "off"
                } else {
                    "on"
                })
                .await?;
                self.context_percent.take();
            }
            "ui.resumeInterrupted" => {
                let enabled = !settings.resume_interrupted();
                settings.set_resume_interrupted(enabled);
                self.notice = if enabled {
                    "已开启。工具已运行或状态未知时仍会询问。"
                } else {
                    "恢复后等待你确认。"
                }
                .into();
            }
            "telemetry.product" => {
                let value = !crate::product::preference(&settings);
                self.notice = crate::product::settings(&settings, &format!("{id} {value}"))?
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
            }
            _ => {
                let values = match id {
                    "ui.thinking" => DISPLAY,
                    "ui.tools" => TOOLS,
                    "ui.notify" => NOTIFY,
                    _ => return Err("未知设置。".into()),
                };
                let value = settings.get_settings().raw("ui").unwrap_or_default();
                let key = id.trim_start_matches("ui.");
                let index = values
                    .iter()
                    .position(|(name, _)| value[key] == *name)
                    .unwrap_or(usize::from(id == "ui.thinking"));
                let next = values[menu::cycle(index, values.len(), forward)].0;
                self.config_value(&format!("set {id} {next}")).await?;
                self.refresh_preferences();
                self.notice = format!("{id} · 已设为默认");
            }
        }
        settings.flush().await;
        Ok(())
    }
}
