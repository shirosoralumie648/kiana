//! Native approval shortcuts. A session grant is never inferred from a
//! truncated preview, a worker card or a generic extension question.
use super::*;
use kiana_policy::PermissionRequest;
use kiana_tui::keys::decode_printable_key;

pub(super) const APPROVE_COOLDOWN: Duration = Duration::from_millis(400);
pub(in crate::agent_tui) const IDLE_HOLD: Duration = Duration::from_millis(700);
const PASTE_HOLD: Duration = Duration::from_millis(150);

#[derive(Default)]
pub(super) struct ApprovalGuard {
    start: Option<Instant>,
    pub(super) engaged: bool,
    paste_at: Option<Instant>,
    pub(super) draft_preview: String,
    pub(super) banner: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::agent_tui) enum DraftRoute {
    Card,
    Draft,
    Engage,
    Swallow,
}

fn is_paste(key: &str) -> bool {
    key.contains("\x1b[200~")
}

fn is_approve_key(key: &str) -> bool {
    matches!(key, "1" | "2" | "y" | "Y") || matches_key(key, "enter")
}

pub(in crate::agent_tui) fn draft_typing_key(key: &str) -> bool {
    is_paste(key)
        || decode_printable_key(key).is_some()
        || !key.chars().any(char::is_control)
        || [
            "backspace",
            "delete",
            "left",
            "right",
            "ctrl+u",
            "ctrl+w",
            "home",
            "end",
        ]
        .iter()
        .any(|name| matches_key(key, name))
}

pub(in crate::agent_tui) fn type_draft_key(draft: &mut Editor, key: &str) {
    draft.key(key);
}

pub(super) fn approval_title(
    locale: Locale,
    params: &Value,
    title: &str,
    source: &Value,
) -> String {
    let title = match params["scriptStep"].as_u64() {
        Some(step) => {
            let step = step.to_string();
            locale.format(
                "native.approval.script_step",
                &[("step", &step), ("title", title)],
            )
        }
        None => title.to_owned(),
    };
    if source["dangerous"] == true {
        locale.format("native.approval.danger", &[("title", &title)])
    } else {
        title
    }
}

// Translate only complete policy messages that we recognize. A custom policy
// can add conditions, so an approximate match must never replace the reason.
pub(super) fn permission_reason(reason: &Value, tool: &Value) -> String {
    let raw = reason.as_str().unwrap_or_default();
    // Network cards append their own lines after the policy message.
    match raw.split_once('\n') {
        Some((policy, details)) => format!("{}\n{details}", policy_message(policy, tool)),
        None => policy_message(raw, tool),
    }
}

fn policy_message(raw: &str, tool: &Value) -> String {
    if let Some(tool) = tool.as_str() {
        for (mode, label) in [
            ("default", "改文件先问"),
            ("workspace", "工作区内自动"),
            ("accept-edits", "改文件不问"),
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

/// Only the in-process built-in bash card has this argument contract. The
/// final arguments can come from extensions. Never parse this note as policy.
pub(super) fn command_purpose(method: &str, source: &Value, locale: Locale) -> Option<String> {
    if method != "item/commandExecution/requestApproval"
        || source["builtin"] != true
        || source["toolName"] != "bash"
    {
        return None;
    }
    let raw = source["args"]["purpose"].as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    let label = if locale == Locale::English {
        "Purpose (model or extension)"
    } else {
        "用途（模型或扩展填写）"
    };
    let mut chars = raw.chars();
    let mut text: String = chars.by_ref().take(160).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    let line = feed::literal(&text).replace(['\n', '\u{2028}', '\u{2029}'], " ");
    Some(format!("{label}  {line}"))
}

#[derive(Default)]
pub(super) struct Scope {
    pub(super) project: bool,
    pub(super) prefix: Option<String>,
    pub(super) network: bool,
    request: Option<PermissionRequest>,
    pub(super) editing: bool,
    pub(super) invalid: bool,
    pub(super) read_directory: Option<String>,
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

    pub(super) fn present(&mut self, now: Instant) {
        self.guard.start.get_or_insert(now);
    }

    pub(in crate::agent_tui) fn engage(&mut self, now: Instant) {
        self.guard.engaged = true;
        self.guard.start = Some(now.checked_sub(APPROVE_COOLDOWN).unwrap_or(now));
    }

    pub(in crate::agent_tui) fn deferred_route(
        &self,
        key: &str,
        last_typed: Option<Instant>,
        now: Instant,
    ) -> DraftRoute {
        if self.action.is_none() || self.feedback || self.scope.editing || self.guard.engaged {
            return DraftRoute::Card;
        }
        if matches_key(key, "escape") || matches_key(key, "ctrl+c") {
            return DraftRoute::Card;
        }
        if is_paste(key) {
            return DraftRoute::Draft;
        }
        if !last_typed.is_some_and(|t| now.saturating_duration_since(t) < IDLE_HOLD) {
            return DraftRoute::Card;
        }
        if matches_key(key, "tab") {
            DraftRoute::Engage
        } else if draft_typing_key(key) {
            DraftRoute::Draft
        } else {
            DraftRoute::Swallow
        }
    }

    pub(super) fn approval_key(&mut self, key: &str, now: Instant) -> Option<Value> {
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
        let start = *self.guard.start.get_or_insert(now);
        if is_paste(key) {
            self.guard.paste_at = Some(now);
            return None;
        }
        let cooling = now.saturating_duration_since(start) < APPROVE_COOLDOWN;
        // 按网站放行的卡有四个选项，“3”是“这个项目一直允许”，也要等一会儿才收。
        let network = self.scope.network && self.count() == 4;
        if cooling && (is_approve_key(key) || (network && key == "3")) {
            return None;
        }
        if !cooling
            && is("enter")
            && self
                .guard
                .paste_at
                .is_some_and(|t| now.saturating_duration_since(t) < PASTE_HOLD)
        {
            return None;
        }
        let end = self.count().saturating_sub(1);
        if is("up") || is("down") || is("shift+tab") {
            self.selected = menu::cycle(self.selected, self.count(), is("down"));
        } else if is("tab") || matches!(key, "n" | "N") || key == (if network { "4" } else { "3" })
        {
            self.feedback = true;
            self.selected = end;
        } else if key == "e"
            && let Some(prefix) = &self.scope.prefix
        {
            self.scope.editing = true;
            self.input = Editor::new(prefix.clone());
        } else if matches!(key, "1" | "y" | "Y") {
            self.selected = 0;
        } else if key == "2" && (end == 2 || network) {
            self.selected = 1;
        } else if key == "3" && network {
            self.selected = 2;
        } else if is("enter") {
            let choice = self.selected;
            let mut result = match choice {
                0 if end > 0 => json!({"decision":"accept"}),
                1 if end == 2 && self.scope.read_directory.is_some() => {
                    json!({"decision":"acceptForSession","readDirectory":true})
                }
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

    pub(in crate::agent_tui) fn note_draft(&mut self, text: &str) {
        if self.action.is_none() {
            return;
        }
        self.guard.banner = true;
        self.guard.draft_preview = text.replace('\n', " ");
    }

    /// 有草稿横幅时给横幅留位置，其余情况按卡片内容分配行数。
    pub(super) fn card_rows(&self, rows: usize) -> usize {
        if self.guard.banner || (self.action.is_some() && self.preview.is_none()) {
            rows.min(12)
        } else {
            rows
        }
    }

    pub(super) fn render_too_small(
        &mut self,
        t: Theme,
        cols: usize,
        rows: usize,
        screen: &mut Hits<Target>,
    ) -> String {
        if self.action.is_some() {
            self.selected = self.count().saturating_sub(1);
        } else if self.plan {
            self.selected = 0;
        }
        screen.row(
            0,
            1 + usize::from(self.guard.banner),
            8,
            Target::Key("\x1b"),
        );
        let mut fallback = Vec::new();
        if self.guard.banner {
            fallback.push(t.ink(
                Hint,
                &clip(
                    &self.locale.text("native.approval.draft_note_short"),
                    cols.saturating_sub(1),
                ),
            ));
        }
        fallback.extend([
            t.ink(Peach, &self.locale.text("native.approval.reveal")),
            t.key("Esc", &self.locale.text("native.key.cancel")),
        ]);
        t.frame(&fallback, cols, rows, None)
    }

    pub(super) fn finish_frame(
        &self,
        mut context: Vec<String>,
        lines: Vec<String>,
        top: usize,
        width: usize,
        t: Theme,
    ) -> Vec<String> {
        if self.guard.banner {
            let w = width.saturating_sub(4).max(2);
            let full_note = self.locale.text("native.approval.draft_note");
            let note_text = if kiana_tui::text::visible_width(&full_note) <= w {
                full_note
            } else {
                self.locale.text("native.approval.draft_note_short")
            };
            let note = t.ink(Hint, &clip(&note_text, w));
            let mut banner = vec![];
            if !self.guard.draft_preview.is_empty() {
                banner.push(t.ink(
                    Hint,
                    &format!(
                        "  {}",
                        self.locale.format(
                            "native.approval.draft_preview",
                            &[("draft", &clip(&self.guard.draft_preview, w))],
                        )
                    ),
                ));
            }
            banner.push(note);
            let excess = banner.len().saturating_sub(top);
            banner.drain(..excess);
            let keep = top - banner.len();
            context.truncate(keep);
            while context.len() < keep {
                context.push(String::new());
            }
            context.extend(banner);
        } else {
            context.resize(top, String::new());
        }
        context.extend(lines);
        context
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

#[cfg(test)]
mod tests;
