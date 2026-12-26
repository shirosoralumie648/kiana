//! Settings, hooks and model-scope operations for terminal panels.
use super::*;
use kiana_session::agent_session::ScopedModel;

// Quotes are grouping syntax for ordinary values; JSON containers retain
// their internal quotes and whitespace for the shared CLI value parser.
fn words(input: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut started = false;
    for ch in input.chars() {
        if escaped {
            word.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote.is_some() {
            if depth > 0 {
                word.push(ch);
            }
            escaped = true;
            continue;
        }
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
                if depth > 0 {
                    word.push(ch);
                }
            } else {
                word.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            started = true;
            if depth > 0 {
                word.push(ch);
            }
        } else if matches!(ch, '[' | '{') {
            depth += 1;
            word.push(ch);
            started = true;
        } else if matches!(ch, ']' | '}') {
            depth = depth.checked_sub(1).ok_or("JSON 括号不匹配。")?;
            word.push(ch);
            started = true;
        } else if ch.is_whitespace() && depth == 0 {
            if started {
                words.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(ch);
            started = true;
        }
    }
    if quote.is_some() || depth != 0 || escaped {
        return Err("引号或 JSON 括号未闭合。".into());
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

impl Ui {
    pub(super) async fn config_value(&mut self, args: &str) -> Result<String, String> {
        let words = words(args)?;
        let (command, rest) = words
            .split_first()
            .ok_or("用法：/config get|set <键> [值]")?;
        crate::cli::settings_command::terminal_config(
            &self.session.settings_manager(),
            command,
            rest,
        )
    }

    pub(super) fn hook_rows(&self) -> Vec<Choice> {
        let snapshot = self.session.hook_listing_snapshot();
        let audit = self.session.hook_audit_records();
        let mut rows = vec![Choice::new(
            "hooks:toggle",
            "用户与项目 hooks 总开关",
            if snapshot.disable_all_hooks_read_only {
                "管理员锁定"
            } else if snapshot.allow_managed_hooks_only {
                "仅允许管理员 hooks"
            } else if snapshot.user_disable_all_hooks {
                "关闭"
            } else {
                "开启"
            },
        )];
        for (event, entries) in snapshot.events {
            for entry in entries {
                let reason = entry
                    .disabled_reason
                    .map(|reason| reason.as_str())
                    .unwrap_or("enabled");
                let latest = audit.iter().rev().find(|record| {
                    record.event == event
                        && record.handler.as_str() == entry.handler_type
                        && entry.payload.as_deref() == Some(record.summary.as_str())
                });
                let last = latest
                    .map(format_latest_run)
                    .unwrap_or_else(|| "最近：尚未运行".to_owned());
                let source = entry
                    .skill
                    .as_ref()
                    .map(|skill| format!("技能 {skill}"))
                    .unwrap_or_else(|| entry.source.as_str().to_string());
                // 待同意的钩子（含技能附带 hooks）在行里展示脚本内容，Enter 按哈希同意。
                let mut hint = format!(
                    "{source} · {} · {reason} · {} · {last}",
                    entry.handler_type, entry.display_text,
                );
                if let Some(payload) = entry.payload.as_deref() {
                    hint.push_str(&format!(" · 脚本：{payload}"));
                }
                let id = entry
                    .pending_approval_hash()
                    .map(|hash| format!("hooks:approve:{hash}"))
                    .unwrap_or_else(|| "hooks:info".to_string());
                rows.push(Choice::new(id, event.as_str(), &hint));
            }
        }
        rows
    }

    pub(super) async fn toggle_hook(&mut self, id: &str) -> Result<String, String> {
        if let Some(hash) = id.strip_prefix("hooks:approve:") {
            self.session
                .approve_hook_hash(hash)
                .map_err(|e| e.to_string())?;
            return Ok("已同意该钩子；技能执行期间会运行。".into());
        }
        if id != "hooks:toggle" {
            return Err("单个 hook 不支持开关；管理员 hook 不可修改。".into());
        }
        let snapshot = self.session.hook_listing_snapshot();
        if snapshot.disable_all_hooks_read_only || snapshot.allow_managed_hooks_only {
            return Err("管理员策略不允许修改此开关。".into());
        }
        self.session
            .set_disable_all_hooks(!snapshot.user_disable_all_hooks)
            .map_err(|e| e.to_string())?;
        Ok(if snapshot.user_disable_all_hooks {
            "已启用用户和项目 hooks。"
        } else {
            "已停用用户和项目 hooks。"
        }
        .into())
    }

    pub(super) fn scope_rows(&self) -> Vec<Choice> {
        let models = model_catalog::available(&self.session);
        let scoped = self.session.scoped_models();
        models
            .iter()
            .map(|model| {
                let selected = scoped.is_empty()
                    || scoped.iter().any(|entry| {
                        entry.model.provider == model.provider && entry.model.id == model.id
                    });
                let id = kiana_json::stringify_native(&json!([model.provider, model.id]));
                Choice::new(
                    id,
                    &model.id,
                    &format!(
                        "{} · {}",
                        model.provider,
                        if selected { "✓ 已选" } else { "未选" }
                    ),
                )
            })
            .collect()
    }

    pub(super) async fn toggle_scope(&mut self, id: &str) -> Result<String, String> {
        if self.session.settings_manager().load_policy().read_only {
            return Err("设置为只读，无法修改模型范围。".into());
        }
        let (provider, model_id): (String, String) =
            serde_json::from_value(kiana_json::parse_native(id).map_err(|_| "无效的模型。")?)
                .map_err(|_| "无效的模型。")?;
        let models = model_catalog::available(&self.session);
        let model = models
            .iter()
            .find(|m| m.provider == provider && m.id == model_id)
            .cloned()
            .ok_or("模型已不可用，请刷新列表。")?;
        let mut scoped = self.session.scoped_models();
        if scoped.is_empty() {
            scoped = models
                .iter()
                .cloned()
                .map(|model| ScopedModel {
                    model,
                    thinking_level: None,
                })
                .collect();
        }
        if let Some(index) = scoped
            .iter()
            .position(|entry| entry.model.provider == provider && entry.model.id == model_id)
        {
            if scoped
                .iter()
                .filter(|entry| {
                    models
                        .iter()
                        .any(|m| m.provider == entry.model.provider && m.id == entry.model.id)
                })
                .count()
                <= 1
            {
                return Err("至少保留一个模型；空范围代表全部模型。".into());
            }
            scoped.remove(index);
        } else {
            scoped.push(ScopedModel {
                model,
                thinking_level: None,
            });
        }
        self.session.set_scoped_models(scoped);
        Ok("已更新当前会话的模型范围。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_words_preserve_json_and_quoted_strings() {
        assert_eq!(
            words(r#"set enabledModels ["a", "b"]"#).unwrap(),
            ["set", "enabledModels", r#"["a", "b"]"#]
        );
        assert_eq!(
            words("set fastModel 'my model'").unwrap(),
            ["set", "fastModel", "my model"]
        );
        assert!(words("set fastModel 'broken").is_err());
    }

    #[test]
    fn latest_hook_run_summary_shows_outcome_duration_and_reason() {
        let record = |outcome, exit_code, ms: u64, warnings: Vec<String>| {
            kiana_policy::hooks::HookAuditRecord {
                event: kiana_policy::hooks::HookEvent::PreToolUse,
                source: kiana_policy::hooks::HookSource::Project,
                handler: kiana_policy::hooks::HookHandlerKind::Command,
                summary: "sh lint.sh".into(),
                outcome,
                exit_code,
                http_status: None,
                duration: std::time::Duration::from_millis(ms),
                asynchronous: false,
                status_message: None,
                warnings,
            }
        };
        use kiana_policy::hooks::HookAuditOutcome::*;
        assert_eq!(
            format_latest_run(&record(Success, Some(0), 12, vec![])),
            "最近：成功（12 ms）"
        );
        let failed = format_latest_run(&record(
            Warning,
            Some(127),
            5,
            vec!["sh exited with status 127: No such file".into()],
        ));
        assert!(
            failed.contains("失败：退出码 127") && failed.contains("5 ms"),
            "{failed}"
        );
        assert!(failed.contains("No such file"), "{failed}");
        assert!(
            format_latest_run(&record(Timeout, None, 2000, vec![]))
                .contains("失败：超时（2.00 s）")
        );
        assert!(
            format_latest_run(&record(Blocked, Some(2), 8, vec![])).contains("已拦截（退出码 2）")
        );
    }
}

#[cfg(test)]
mod skill_tests;

fn format_duration(duration: std::time::Duration) -> String {
    let ms = duration.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", duration.as_secs_f64())
    }
}

fn format_latest_run(record: &kiana_policy::hooks::HookAuditRecord) -> String {
    use kiana_policy::hooks::HookAuditOutcome::*;
    let status = match record.outcome {
        Success => "成功".to_owned(),
        Blocked => "已拦截（退出码 2）".to_owned(),
        Timeout => "失败：超时".to_owned(),
        SpawnError => "失败：无法启动程序".to_owned(),
        InvalidOutput => "失败：输出格式无效".to_owned(),
        AsyncStarted => "后台运行中".to_owned(),
        Warning => match record.exit_code {
            Some(code) if code != 2 => format!("失败：退出码 {code}"),
            Some(2) => "退出码 2 警告".to_owned(),
            _ => "失败/警告".to_owned(),
        },
    };
    let detail = record
        .warnings
        .last()
        .map(|warning| {
            format!(
                "，原因：{}",
                kiana_tui::text::strip_terminal_sequences(warning)
            )
        })
        .unwrap_or_default();
    format!(
        "最近：{status}（{}{detail}）",
        format_duration(record.duration)
    )
}
