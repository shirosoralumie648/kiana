//! Native approval shortcuts. A session grant is never inferred from a
//! truncated preview, a worker card or a generic extension question.
use super::*;
use kiana_policy::PermissionRequest;

// Translate only complete policy messages that we recognize. A custom policy
// can add conditions, so an approximate match must never replace the reason.
pub(super) fn permission_reason(reason: &Value, tool: &Value) -> String {
    let raw = reason.as_str().unwrap_or_default();
    if let Some(tool) = tool.as_str() {
        for (mode, label) in [
            ("default", "默认权限"),
            ("workspace", "工作区权限"),
            ("accept-edits", "自动编辑模式"),
        ] {
            for (action, name) in [
                ("write", "修改文件"),
                ("execute", "运行命令"),
                ("network", "联网"),
            ] {
                if raw == format!("{mode} mode asks before {action} actions (tool '{tool}').") {
                    return format!("{label}要求在{name}前确认。工具 {tool}");
                }
            }
        }
    }
    match raw {
        "write is outside the workspace" => "将写入工作区以外的文件。",
        "write targets a protected subdirectory (.git/.kiana)" => "将写入受保护的目录（.git 或 .kiana）。",
        "write analysis is incomplete, so the target cannot be proven to be inside the workspace" => "无法确认所有写入路径都在工作区内。",
        "shell command is dangerous or its analysis is incomplete; it cannot be proven to stay inside the workspace" => "命令可能有危险或无法完整分析，无法确认操作范围仅限工作区。",
        "approve this exact shell control flow before execution" => "请确认本次循环或组合命令。会话授权仅限这条完整命令。",
        "command may access the network" => "命令可能访问网络。",
        "command reads or writes paths outside the workspace" => "命令会读写工作区以外的路径。",
        other => other,
    }.to_owned()
}

#[derive(Default)]
pub(super) struct Scope {
    pub(super) project: bool,
    pub(super) prefix: Option<String>,
    pub(super) network: bool,
    request: Option<PermissionRequest>,
    pub(super) editing: bool,
    pub(super) invalid: bool,
}

fn domain_summary(reason: &str) -> Option<&str> {
    let rest = reason.split_once("将访问的网站：")?.1;
    let summary = rest.split(['。', '\n']).next().unwrap_or_default().trim();
    (!summary.is_empty()).then_some(summary)
}

impl Scope {
    pub(super) fn project() -> Self {
        Self {
            project: true,
            ..Self::default()
        }
    }

    pub(super) fn options(&mut self, reason: &str, source: &Value, locale: Locale) -> Vec<Value> {
        let retry = reason.starts_with("沙箱拦下了这条命令");
        if source["allowProject"] == true
            && source["allowSession"] == true
            && source["worker"] != true
            && source["dangerous"] != true
            && !retry
            && let Some(summary) = domain_summary(reason)
        {
            self.network = true;
            return vec![
                json!({"label":locale.text("native.approval.domain_once"),"description":locale.text("native.approval.domain_once_detail")}),
                json!({"label":locale.format("native.approval.domain_session", &[("summary", summary)]),"description":locale.text("native.approval.domain_session_detail")}),
                json!({"label":locale.format("native.approval.domain_project", &[("summary", summary)]),"description":locale.text("native.approval.domain_project_detail")}),
                json!({"label":locale.text("native.approval.domain_decline"),"description":locale.text("native.approval.decline_detail")}),
            ];
        }
        let mut options = vec![if retry {
            json!({"label":locale.text("native.approval.retry"),"description":locale.text("native.approval.retry_detail")})
        } else {
            json!({"label":locale.text("native.approval.once"),"description":locale.text("native.approval.once_detail")})
        }];
        if source["allowSession"] == true && source["worker"] != true && source["dangerous"] != true
        {
            let request = PermissionRequest::from_tool_call(
                source["toolName"].as_str().unwrap_or_default(),
                &source["args"],
                source["cwd"].as_str().unwrap_or_default(),
            );
            if !retry {
                self.prefix = request.suggested_session_prefix();
            }
            let entry = if retry {
                json!({"label":locale.text("native.approval.network"),"description":locale.text("native.approval.network_detail")})
            } else if self.prefix.is_some() {
                self.request = Some(request);
                json!({"label":locale.text("native.approval.prefix"),"description":locale.text("native.approval.prefix_detail")})
            } else if request.command.is_some() {
                json!({"label":locale.text("native.approval.exact"),"description":locale.text("native.approval.exact_detail")})
            } else {
                json!({"label":locale.text("native.approval.session"),"description":locale.text("native.approval.session_detail")})
            };
            options.push(entry);
        }
        options.push(json!({"label":locale.text("native.approval.decline"),"description":locale.text("native.approval.decline_detail")}));
        options
    }
}

impl Dialog {
    fn edit_prefix(&mut self, key: &str) {
        if matches_key(key, "enter") && !self.input.rejected {
            let value = self.input.text.trim();
            self.scope.invalid = !self
                .scope
                .request
                .as_ref()
                .is_some_and(|r| r.accepts_session_prefix(value));
            if !self.scope.invalid {
                self.scope.prefix = Some(value.to_owned());
                self.scope.editing = false;
                self.selected = 1;
                self.input = Editor::default();
            }
        } else if matches_key(key, "tab") {
            self.scope.editing = false;
            self.scope.invalid = false;
            self.input = Editor::default();
        } else {
            self.input.key(key);
        }
    }

    pub(super) fn approval_key(&mut self, key: &str) -> Option<Value> {
        let is = |s| matches_key(key, s);
        if self.scope.editing {
            self.edit_prefix(key);
            return None;
        }
        if self.feedback {
            if is("tab") {
                self.feedback = false;
                self.input = Editor::default();
            } else if is("enter") && !self.input.rejected {
                return Some(
                    json!({"id":self.id,"result":{"decision":"decline","reason":self.input.text}}),
                );
            } else {
                self.input.key(key);
            }
            return None;
        }
        let end = self.count().saturating_sub(1);
        if is("up") || is("down") || is("shift+tab") {
            self.selected = menu::cycle(self.selected, self.count(), is("down"));
        } else if is("tab")
            || matches!(key, "n" | "N")
            || key == (if self.scope.network { "4" } else { "3" })
        {
            self.feedback = true;
            self.selected = end;
        } else if key == "e"
            && let Some(prefix) = &self.scope.prefix
        {
            self.scope.editing = true;
            self.input = Editor::new(prefix);
        } else {
            let network = self.scope.network && end == 3;
            let choice = match key {
                "1" | "y" | "Y" => 0,
                "2" if end == 2 || network => 1,
                "3" if network => 2,
                _ if is("enter") => self.selected,
                _ => return None,
            };
            let mut result = match choice {
                0 => json!({"decision":"accept"}),
                1 if end == 2 => json!({"decision":"acceptForSession"}),
                1 if network => json!({"decision":"acceptForSession"}),
                2 if network => json!({"decision":"acceptForProject"}),
                _ => json!({"decision":"decline"}),
            };
            if choice == 1
                && end == 2
                && let Some(prefix) = &self.scope.prefix
            {
                result["prefix"] = json!(prefix);
            }
            return Some(json!({"id":self.id,"result":result}));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(allow_project: bool) -> Value {
        json!({
            "allowSession":true,"allowProject":allow_project,"toolName":"bash",
            "args":{"command":"npm install left-pad"},"cwd":"/project",
            "dangerous":false,"decisionReason":"command may access the network"
        })
    }

    #[test]
    fn domain_card_offers_once_session_project_and_decline() {
        let reason =
            "command may access the network\n将访问的网站：registry.npmjs.org。\n规则：HTTPS 443";
        let mut scope = Scope::default();
        let options = scope.options(reason, &source(true), Locale::default());
        let labels: Vec<_> = options
            .iter()
            .map(|option| option["label"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            labels,
            vec![
                "1 仅这一次",
                "2 本会话允许 registry.npmjs.org",
                "3 这个项目一直允许 registry.npmjs.org",
                "4 拒绝并说明原因",
            ]
        );
        assert!(scope.network);
        assert!(scope.prefix.is_none());
    }

    #[test]
    fn non_domain_cards_keep_the_old_options() {
        let mut scope = Scope::default();
        let options = scope.options(
            "command may access the network\n将访问的网站：registry.npmjs.org。",
            &source(false),
            Locale::default(),
        );
        assert_eq!(options.len(), 3);
        assert!(!scope.network);
        assert!(!options[0]["label"].as_str().unwrap().contains("仅这一次"));
    }
}
