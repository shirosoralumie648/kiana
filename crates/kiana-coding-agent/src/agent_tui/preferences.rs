//! A small common editor. Keep high-risk choices (bypass, shell commands) in
//! the existing dedicated confirmation and user configuration flows.
use super::*;
use crate::terminal_ui::style::permission_badge;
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

fn notify_label(mode: NotifyMode) -> &'static str {
    match mode {
        NotifyMode::Bell => "native.settings.bell",
        NotifyMode::Osc9 => "native.settings.desktop",
        NotifyMode::Off => "native.settings.off",
        NotifyMode::Command => "native.settings.custom",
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
            "background.followUp" => self.background_setting(value)?,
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
        let mut rows = self.common_preferences();
        if self.direct_agent() && self.session.background_task_manager().is_some() {
            rows.push(self.background_choice());
        }
        rows
    }

    fn common_preferences(&self) -> Vec<Choice> {
        let settings = self.session.settings_manager();
        let ui = settings.get_settings().ui.unwrap_or_default();
        let model = self.session.model();
        let default_model = model.as_ref().is_some_and(|m| {
            settings.get_default_model().as_ref() == Some(&m.id)
                && settings.get_default_provider().as_ref() == Some(&m.provider)
        });
        let model = model.map_or_else(
            || self.locale.text("shell.no_model"),
            |m| format!("{}/{}", m.provider, m.id),
        );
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
        let locale = self.locale;
        let badge = permission_badge(Some(permission)).0;
        let notify = notify_label(ui.notify.unwrap_or_default());
        let toggle = |on| {
            locale.text(if on {
                "native.settings.on"
            } else {
                "native.settings.off"
            })
        };
        let row = |id: &str, title: &str, value: String, saved: bool| {
            let scope = if saved {
                "native.settings.saved"
            } else {
                "native.agent.model_temporary"
            };
            Choice::new(
                id,
                &locale.text(title),
                &format!("{} · {value}", locale.text(scope)),
            )
        };
        vec![
            row("model", "native.settings.model", model, default_model),
            row(
                "effort",
                "native.settings.effort",
                locale.effort_for(self.session.model().as_ref(), level),
                settings.get_default_thinking_level() == Some(level),
            ),
            row(
                "mode",
                "native.settings.permission",
                format!("{badge} {}", locale.permission(Some(permission))),
                default_permission,
            ),
            row(
                "ui.thinking",
                "native.settings.thinking",
                locale.text(
                    [
                        "native.settings.hidden",
                        "native.settings.collapsed",
                        "native.settings.expanded",
                    ][thought],
                ),
                true,
            ),
            row(
                "ui.tools",
                "native.settings.tools",
                locale.text(
                    [
                        "native.settings.compact",
                        "native.settings.grouped",
                        "native.settings.detailed",
                    ][tools],
                ),
                true,
            ),
            row(
                "ui.notify",
                "native.settings.notifications",
                locale.text(notify),
                true,
            ),
            row(
                "ui.resumeInterrupted",
                "native.settings.resume",
                toggle(settings.resume_interrupted()),
                true,
            ),
            row(
                "compaction.enabled",
                "native.settings.compaction",
                toggle(settings.get_compaction_enabled()),
                true,
            ),
            row(
                "telemetry.product",
                "native.settings.telemetry",
                toggle(crate::product::preference(&settings)),
                true,
            ),
            self.bash_follow_up_choice(),
        ]
    }

    fn bash_follow_up_choice(&self) -> Choice {
        let locale = self.locale;
        let label = if locale == Locale::English {
            "Continue with model after command"
        } else {
            "命令结束后让模型继续"
        };
        let on = if self.bash.follow_up {
            "native.settings.on"
        } else {
            "native.settings.off"
        };
        let scope = if locale == Locale::English {
            "This run only"
        } else {
            "仅本次运行"
        };
        Choice::new(
            "bash.followUp",
            label,
            &format!("{scope} · {}", locale.text(on)),
        )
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
        if id == "background.followUp" {
            let on = if enter {
                !self.background.enabled()
            } else {
                forward
            };
            return self.background_setting(if on { "on" } else { "off" });
        }
        if id == "bash.followUp" {
            self.bash.follow_up = !self.bash.follow_up;
            self.notice = if self.bash.follow_up {
                "已开启：命令结束后让模型继续处理（仅本次运行有效）。".into()
            } else {
                "已关闭：命令和结果只记进对话，等你的下一句（仅本次运行有效）。".into()
            };
            return Ok(());
        }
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
