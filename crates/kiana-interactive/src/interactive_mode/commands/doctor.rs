//! `/doctor` 展示只读诊断。检查结果是宿主启动时注入的快照，配置层级按当前会话目录实时读取。
//!
//! 先把报告块追加到聊天区，再通过状态行显示检查总数和失败数。宿主未提供快照时，状态行说明
//! 仅显示配置层级。单元测试直接调用文本渲染函数，无需启动 TUI。

use std::path::Path;
use std::rc::Rc;

use kiana_config::settings::ConfigLayerView;
use kiana_core::doctor::{Check, summarize};
use kiana_tui::components::spacer::Spacer;
use kiana_tui::ui_kit::dynamic_border::DynamicBorder;
use kiana_tui::ui_kit::themed_text::ThemedText;

use super::super::InteractiveMode;

impl InteractiveMode {
    pub(crate) fn handle_doctor_command(&mut self) {
        let checks = self.inner.borrow().options.doctor_checks.clone();
        let cwd = self.session_manager().get_cwd().to_string();
        let layers = ConfigLayerView::collect(Path::new(&cwd));
        let report = render_doctor_report(checks.as_deref().unwrap_or(&[]), &layers);

        let chat = Rc::clone(&self.inner.borrow().chat_container);
        {
            let mut chat = chat.borrow_mut();
            chat.add_child(Box::new(Spacer::new()));
            chat.add_child(Box::new(DynamicBorder::default()));
            chat.add_child(Box::new(ThemedText::with_padding(
                Box::new(move || report.clone()),
                1,
                0,
            )));
            chat.add_child(Box::new(DynamicBorder::default()));
        }

        match &checks {
            Some(checks) => self.show_status(&doctor_status_line(checks)),
            None => self.show_status("doctor：宿主未提供检查快照，仅显示配置层级"),
        }
        self.request_render();
    }
}

pub(crate) fn render_doctor_report(checks: &[Check], layers: &ConfigLayerView) -> String {
    let mut report = String::from("诊断报告（只读）");
    for check in checks {
        report.push('\n');
        report.push_str(check.status.prefix());
        report.push_str(check.name);
        report.push_str(": ");
        report.push_str(&check.detail);
        if let Some(hint) = &check.hint {
            report.push_str("\n       hint: ");
            report.push_str(hint);
        }
    }
    if checks.is_empty() {
        report.push_str("\n（宿主未提供检查快照，仅显示配置层级）");
    }

    if !layers.layers().is_empty() {
        report.push_str("\n\n配置层级（低 → 高优先级）：");
        for layer in layers.layers() {
            let path = layer.path.as_deref().map(Path::to_string_lossy);
            report.push_str(&format!(
                "\n  {} path={} exists={} keys={} fingerprint={} strict={} applied={}",
                layer.source.as_str(),
                path.as_deref().unwrap_or("-"),
                layer.exists,
                layer.keys,
                layer.fingerprint.as_deref().unwrap_or("-"),
                layer.strict,
                layer.applied,
            ));
            for diagnostic in &layer.diagnostics {
                let key_path = if diagnostic.key_path.is_empty() {
                    "(root)"
                } else {
                    &diagnostic.key_path
                };
                report.push_str(&format!(
                    "\n    diagnostic: {} at {} (line {}, column {}): {}",
                    diagnostic.code,
                    key_path,
                    diagnostic.line,
                    diagnostic.column,
                    diagnostic.message,
                ));
            }
        }
        report.push_str("\n配置指纹：");
        report.push_str(layers.fingerprint());
    }

    let summary = summarize(checks);
    report.push_str(&format!(
        "\n\n汇总：{} 项检查，{} 项警告，{} 项失败",
        checks.len(),
        summary.warn,
        summary.fail,
    ));
    report
}

pub(crate) fn doctor_status_line(checks: &[Check]) -> String {
    let summary = summarize(checks);
    format!("doctor：{} 项检查，{} 项失败", checks.len(), summary.fail)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use kiana_config::settings::ConfigPaths;
    use serde_json::json;

    use super::*;

    #[test]
    fn report_renders_every_check_and_summary() {
        let checks = vec![
            Check::ok("version", concat!("kiana ", env!("CARGO_PKG_VERSION"))),
            Check::ok("terminal", "TERM=xterm-256color"),
            Check::ok("settings.global", "valid"),
            Check::ok("settings.project", "valid"),
            Check::ok("models", "1 provider entry configured"),
            Check::ok("session_dir", "writable"),
            Check::ok("sandbox", "none"),
            Check::ok("logging", "debug logging disabled"),
            Check::warn("auth", "no provider credentials", "run /login"),
            Check::warn("crashes", "no recent crashes", "no action needed"),
            Check::fail(
                "config.audit",
                "audit directory blocked",
                "remove the blocker",
            ),
        ];

        let report = render_doctor_report(&checks, &ConfigLayerView::empty());
        assert!(report.starts_with("诊断报告（只读）"), "{report}");
        for line in [
            concat!("\n[OK]   version: kiana ", env!("CARGO_PKG_VERSION")),
            "\n[OK]   terminal: TERM=xterm-256color",
            "\n[OK]   settings.global: valid",
            "\n[OK]   settings.project: valid",
            "\n[OK]   models: 1 provider entry configured",
            "\n[OK]   session_dir: writable",
            "\n[OK]   sandbox: none",
            "\n[OK]   logging: debug logging disabled",
            "\n[WARN] auth: no provider credentials\n       hint: run /login",
            "\n[WARN] crashes: no recent crashes\n       hint: no action needed",
            "\n[FAIL] config.audit: audit directory blocked\n       hint: remove the blocker",
        ] {
            assert!(report.contains(line), "missing {line:?} in {report}");
        }
        assert!(
            report.contains("\n\n汇总：11 项检查，2 项警告，1 项失败"),
            "{report}"
        );
        assert!(!report.contains("配置层级"), "{report}");
        assert_eq!(doctor_status_line(&checks), "doctor：11 项检查，1 项失败");
    }

    #[test]
    fn report_includes_live_config_layers() {
        let root = tempfile::tempdir().expect("create isolated workspace");
        let cwd = root.path().join("project");
        let paths = ConfigPaths {
            system_dir: root.path().join("system"),
            managed_settings: root.path().join("managed-settings.json"),
            enterprise_settings: root.path().join("enterprise-settings.json"),
            user_settings: root.path().join("user-settings.json"),
        };
        let project_config = cwd.join(".kiana");
        fs::create_dir_all(&project_config).expect("create project settings directory");
        fs::write(
            &paths.user_settings,
            kiana_json::stringify(&json!({"theme": "dark"})),
        )
        .expect("write user settings");
        fs::write(
            project_config.join("settings.json"),
            kiana_json::stringify(&json!({"theme": "light", "doctorUnknownKey": true})),
        )
        .expect("write project settings");

        let layers = ConfigLayerView::collect_with_paths(&cwd, &paths);
        let report = render_doctor_report(&[], &layers);
        assert!(
            report.contains("\n（宿主未提供检查快照，仅显示配置层级）"),
            "{report}"
        );
        assert!(
            report.contains("\n\n配置层级（低 → 高优先级）："),
            "{report}"
        );
        assert!(
            report.contains(&format!(
                " user path={} exists=true keys=1 fingerprint=sha256:",
                paths.user_settings.display(),
            )),
            "{report}"
        );
        let project_layer = report
            .lines()
            .find(|line| line.starts_with("  project path="))
            .expect("find project layer");
        assert!(project_layer.contains(" exists=true keys=2 "), "{report}");
        assert!(
            report.contains("diagnostic: unknown-field at doctorUnknownKey (line 1, column"),
            "{report}"
        );
        assert!(report.contains("\n配置指纹：sha256:"), "{report}");
        assert!(
            report.contains("\n\n汇总：0 项检查，0 项警告，0 项失败"),
            "{report}"
        );
        assert!(!report.contains("[OK]"), "{report}");
    }
}
