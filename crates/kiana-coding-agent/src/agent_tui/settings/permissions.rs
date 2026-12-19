//! Session changes go through the active permission engine. Saving is a
//! compare-and-write of the user permissions object, never the merged policy.
use super::*;
use kiana_config::settings::SettingsScope;

const PLAN: &str = "计划模式中为只读，用 /plan approve 或 /plan off 退出";
const DISABLED: &str = "已禁用 · disableBypassPermissionsMode";
const MODES: [Mode; 5] = [
    Mode::Workspace,
    Mode::AcceptEdits,
    Mode::ReadOnly,
    Mode::Default,
    Mode::BypassPermissions,
];

fn next(mode: Option<Mode>) -> Mode {
    match mode {
        Some(Mode::Workspace) => Mode::AcceptEdits,
        Some(Mode::AcceptEdits) => Mode::ReadOnly,
        Some(Mode::ReadOnly) => Mode::Default,
        Some(Mode::Default | Mode::BypassPermissions) | None => Mode::Workspace,
    }
}

pub(in crate::agent_tui) fn label(mode: Mode) -> &'static str {
    match mode {
        Mode::Workspace => "工作区权限",
        Mode::AcceptEdits => "自动编辑",
        Mode::ReadOnly => "只读",
        Mode::Default => "默认权限",
        Mode::BypassPermissions => "跳过权限检查",
    }
}

fn summary(mode: Mode) -> &'static str {
    match mode {
        Mode::Workspace => "允许区内读写和可分析的命令，越界时询问",
        Mode::AcceptEdits => "工作区内改文件不再询问，命令和联网仍会问",
        Mode::ReadOnly => "只允许读取、受限只读命令、内置查询和计划，禁止写入",
        Mode::Default => "允许读取，写入、命令和联网每次询问",
        Mode::BypassPermissions => "放行所有工具调用，显式拒绝规则仍生效",
    }
}

impl Ui {
    pub(in crate::agent_tui) fn permission_panel(&mut self, args: &str) -> Result<(), String> {
        match args {
            "" => self.pick(Picker::Permissions),
            "report" => {
                let policy = panel_commands::format_permissions(&self.session);
                let sandbox = panel_commands::format_sandbox_status(&self.session.sandbox_status());
                self.feed.note(false, format!("{policy}\n\n{sandbox}"));
            }
            _ => return Err("用 /permissions 切换权限，/permissions report 查看报告。".into()),
        }
        Ok(())
    }

    pub(super) fn bypass_disabled(&self) -> bool {
        if self.session.bypass_permissions_disabled() {
            return true;
        }
        // User settings also accept the top-level alias. The permission
        // engine already handles the nested flag and managed policy.
        let settings = self.session.settings_manager().resolved();
        [
            "disableBypassPermissionsMode",
            "disable_bypass_permissions_mode",
        ]
        .iter()
        .any(|key| {
            settings.value().get(*key).is_some_and(|flag| {
                flag == true
                    || flag.as_str().is_some_and(|v| {
                        v.eq_ignore_ascii_case("disable") || v.eq_ignore_ascii_case("true")
                    })
            })
        })
    }

    pub(in crate::agent_tui) fn permission_choices(&self) -> Vec<Choice> {
        let current = self.session.permission_mode();
        MODES
            .into_iter()
            .map(|mode| {
                let active = if current == Some(mode) {
                    "✓ 当前  "
                } else {
                    ""
                };
                let description = if mode.is_bypass() && self.bypass_disabled() {
                    DISABLED
                } else {
                    summary(mode)
                };
                Choice::new(
                    mode.as_str(),
                    label(mode),
                    &format!("{active}{description}"),
                )
            })
            .collect()
    }

    pub(in crate::agent_tui) fn cycle_permission(&mut self) -> Result<(), String> {
        self.switch_permission(next(self.session.permission_mode()), false)
    }

    fn check_permission(&self, mode: Mode) -> Result<(), String> {
        if self.session.plan_state().plan_mode {
            return Err(PLAN.into());
        }
        if mode.is_bypass() && self.bypass_disabled() {
            return Err(DISABLED.into());
        }
        Ok(())
    }

    fn switch_permission(&mut self, mode: Mode, saved: bool) -> Result<(), String> {
        self.check_permission(mode)?;
        self.session.set_permission_mode(mode);
        if self.session.permission_mode() != Some(mode) {
            return Err("当前策略不允许这个权限档位。".into());
        }
        self.context_percent.take();
        let scope = if saved { "，已设为默认" } else { "" };
        self.notice = format!("已切到{}{scope} · {}", label(mode), summary(mode));
        Ok(())
    }

    pub(super) async fn choose_permission(&mut self, id: &str) -> Result<(), String> {
        let mode = Mode::parse(id).ok_or("请选择权限档位。")?;
        self.check_permission(mode)?;
        if mode.is_bypass() {
            self.selection.bypass = Confirmation::Requested;
            return Ok(());
        }
        self.apply_permission(mode).await
    }

    pub(super) async fn confirm_bypass(&mut self, key: &str) -> Result<(), String> {
        if self.selection.bypass == Confirmation::Displayed && (matches_key(key, "y") || key == "Y")
        {
            self.selection.bypass = Confirmation::None;
            return self.apply_permission(Mode::BypassPermissions).await;
        }
        if matches_key(key, "escape")
            || matches_key(key, "ctrl+c")
            || matches_key(key, "n")
            || key == "N"
        {
            self.selection.bypass = Confirmation::None;
            self.notice = "已取消，权限保持不变。".into();
        }
        Ok(())
    }

    async fn apply_permission(&mut self, mode: Mode) -> Result<(), String> {
        self.check_permission(mode)?;
        let save = self.selection.save;
        if save {
            let manager = self.session.settings_manager();
            let expected = manager.get_global_settings().raw("permissions");
            let mut updated = expected.clone().unwrap_or_else(|| json!({}));
            if !updated.is_object() {
                return Err("用户设置中的 permissions 格式无效，未覆盖原值。".into());
            }
            updated["mode"] = json!(mode.as_str());
            manager
                .commit_permissions(SettingsScope::Global, expected, updated)
                .await
                .map_err(|e| format!("未能保存默认权限，当前档位保持不变。{e}"))?;
        }
        self.switch_permission(mode, save)?;
        self.close_picker();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_never_grants_bypass_even_when_leaving_it() {
        for start in [None, Some(Mode::BypassPermissions), Some(Mode::Default)] {
            let mut current = start;
            for expected in MODES[..4].iter().cycle().take(12) {
                current = Some(next(current));
                assert_eq!(current, Some(*expected));
            }
        }
    }
}
