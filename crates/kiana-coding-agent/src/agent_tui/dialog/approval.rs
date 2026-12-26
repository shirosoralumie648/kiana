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
        "read is outside the workspace" => "将读取工作区以外的路径。",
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
    request: Option<PermissionRequest>,
    pub(super) editing: bool,
    pub(super) invalid: bool,
    pub(super) read_directory: Option<String>,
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
        let mut options = vec![if retry {
            json!({"label":locale.text("native.approval.retry"),"description":locale.text("native.approval.retry_detail")})
        } else {
            json!({"label":locale.text("native.approval.once"),"description":locale.text("native.approval.once_detail")})
        }];
        if let Some(dir) = source["readDirectory"].as_str().filter(|d| !d.is_empty())
            && source["worker"] != true
            && source["dangerous"] != true
            && source["builtin"] != false
        {
            self.read_directory = Some(dir.to_owned());
            return vec![
                json!({"label":"只读这个文件","description":"仅允许本次读取这个目标，不记住授权"}),
                json!({"label":"本会话可以读这个文件夹","description":format!("本次会话内读取 {dir} 下的文件不再询问；切换权限档位或退出会清除")}),
                json!({"label":locale.text("native.approval.decline"),"description":locale.text("native.approval.decline_detail")}),
            ];
        }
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
        } else if is("tab") || matches!(key, "3" | "n" | "N") {
            self.feedback = true;
            self.selected = end;
        } else if key == "e"
            && let Some(prefix) = &self.scope.prefix
        {
            self.scope.editing = true;
            self.input = Editor::new(prefix);
        } else {
            let choice = match key {
                "1" | "y" | "Y" => 0,
                "2" if end == 2 => 1,
                _ if is("enter") => self.selected,
                _ => return None,
            };
            let mut result = match choice {
                0 => json!({"decision":"accept"}),
                1 if end == 2 && self.scope.read_directory.is_some() => {
                    json!({"decision":"acceptForSession","readDirectory":true})
                }
                1 if end == 2 => json!({"decision":"acceptForSession"}),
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

pub(super) fn read_action(
    p: &Value,
    source: &Value,
    cwd: &str,
) -> Option<(String, String, String)> {
    let tool = p["tool"].as_str()?;
    let target = p["arguments"]["path"].as_str().unwrap_or(".");
    let op = match tool {
        "grep" | "find" => format!(
            "{target}\n{}",
            kiana_json::js_object::stringify(&p["arguments"])
        ),
        _ => target.to_owned(),
    };
    let header = if p["readMentioned"] == true || source["readMentioned"] == true {
        format!("你提到的文件 · {tool}")
    } else {
        format!("读取工作区外路径 · {tool}")
    };
    Some((header, p["cwd"].as_str().unwrap_or(cwd).to_owned(), op))
}
