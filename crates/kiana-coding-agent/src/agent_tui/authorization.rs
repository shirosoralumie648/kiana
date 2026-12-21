//! Browser and device authorization belongs to the current picker. Only
//! the provider name and nonsecret status survive a completed login.
mod flow;
use super::*;
use crate::cli::provider_login;
use crate::ephemeral::SecretString;
use crate::terminal_ui::{
    clean,
    style::{Hint, Mint, Strong, Text, clip},
};
pub(super) use flow::Flow;
use flow::Update;
use kiana_ai::auth::types::{AuthEvent, AuthPrompt};

impl Ui {
    pub(super) fn authorize(&mut self, provider: &str) -> Result<(), String> {
        let mode = self.local_settings()?.get_credentials_store();
        let runtime = self.session.model_runtime();
        if !runtime.provider_login_method(provider).interactive() {
            return Err("此渠道未启用账号登录。".into());
        }
        if kiana_core::config::is_offline_mode_enabled() {
            return Err("离线模式下无法授权，联网后请重新登录。".into());
        }
        self.account.provider = provider.to_owned();
        self.account.key = None;
        self.account.flow = Some(Flow::start(runtime.clone(), provider.to_owned(), mode));
        self.notice.clear();
        self.open_panel(Panel::Authorize, vec![]);
        Ok(())
    }

    pub(super) async fn poll_authorization(&mut self) -> bool {
        let Some(flow) = self.account.flow.as_mut() else {
            return false;
        };
        if flow.task.is_finished() {
            let provider = self.account.provider.clone();
            let result = (&mut flow.task).await.unwrap_or(Err("登录已中断。"));
            let resume = self.account.resume.take();
            self.close_picker();
            self.query = Editor::default();
            match result {
                Ok(status) => {
                    self.notice = format!("{provider} · {status}");
                    self.feed
                        .note(false, format!("已登录 {provider}。使用 /model 选择模型。"));
                    self.pick(Picker::Models);
                    self.query = Editor::new(provider);
                }
                Err(message) => {
                    if let Some(mut wizard) = resume {
                        wizard.failed_login(message);
                        self.upstream = Some(*wizard);
                    } else {
                        self.notice = message.into();
                    }
                }
            }
            return true;
        }
        let mut changed = false;
        if flow.expired_prompt() {
            flow.answer = None;
            self.query = Editor::default();
            self.account.key = None;
            changed = true;
        }
        while let Ok(update) = flow.rx.try_recv() {
            changed = true;
            match update {
                Update::Event(event) => flow.event(event),
                Update::Prompt(prompt, sender) => {
                    if sender.is_closed() {
                        continue;
                    }
                    flow.answer = Some(sender);
                    flow.allow_empty = matches!(prompt, AuthPrompt::Text { .. });
                    self.query = Editor::default();
                    self.account.key = None;
                    if let AuthPrompt::Select { options, .. } = prompt {
                        let items = options
                            .into_iter()
                            .map(|opt| {
                                Choice::new(
                                    opt.id,
                                    &opt.label,
                                    opt.description.as_deref().unwrap_or(""),
                                )
                            })
                            .collect();
                        self.open_panel(Panel::AccountSelect, items);
                        return true;
                    }
                    flow.message = match prompt {
                        AuthPrompt::ManualCode { .. } if self.account.provider == "openai" => {
                            "等待浏览器回调。SSH 请粘贴浏览器最后跳转到的完整本机地址。".into()
                        }
                        AuthPrompt::ManualCode { .. } => {
                            "等待浏览器回调。SSH 可粘贴完整跳转地址或授权码。".into()
                        }
                        AuthPrompt::Text { .. } if self.account.provider == "github-copilot" => {
                            "输入 GitHub Enterprise 域名，或按 Enter 使用 github.com。".into()
                        }
                        _ => clean(prompt.message()),
                    };
                }
            }
        }
        changed
    }

    pub(super) fn choose_account(&mut self, id: &str) -> Result<(), String> {
        self.account
            .flow
            .as_mut()
            .ok_or("登录已结束。")?
            .submit(SecretString::from(id.to_owned()))?;
        self.open_panel(Panel::Authorize, vec![]);
        Ok(())
    }

    pub(super) async fn authorization_input(&mut self, key: &str) -> Result<(), String> {
        if matches_key(key, "escape") || matches_key(key, "ctrl+c") {
            self.cancel_authorization();
            return Ok(());
        }
        let Some(flow) = self.account.flow.as_mut() else {
            return Ok(());
        };
        if matches_key(key, "up") || matches_key(key, "pageUp") {
            flow.offset = flow.offset.saturating_sub(1);
            return Ok(());
        }
        if matches_key(key, "down") || matches_key(key, "pageDown") {
            flow.offset = flow.offset.saturating_add(1).min(flow.max_offset);
            return Ok(());
        }
        if matches_key(key, "ctrl+o") {
            provider_login::open_authorization(&flow.url);
            return Ok(());
        }
        if self.account.key.is_none()
            && !flow.allow_empty
            && !flow.url.is_empty()
            && (key == "c" || key == "u" && !flow.code.is_empty())
        {
            let value = if key == "c" && !flow.code.is_empty() {
                &flow.code
            } else {
                &flow.url
            };
            kiana_core::clipboard::copy_to_clipboard(value)
                .await
                .map_err(|_| "复制失败，请手动复制。")?;
            self.notice = "已复制，请勿分享授权信息。".into();
            return Ok(());
        }
        if flow.answer.is_none() || flow.expired_prompt() {
            return Ok(());
        }
        if matches_key(key, "enter") {
            if !flow.allow_empty && self.account.key.is_none() {
                return Err("请粘贴完整授权信息，或等待浏览器回调。".into());
            }
            let response = self
                .account
                .key
                .take()
                .unwrap_or_else(|| String::new().into());
            self.query = Editor::default();
            self.notice.clear();
            return flow.submit(response);
        }
        self.notice.clear();
        let result = self.account.update_key(key);
        self.query = Editor::new(if self.account.key.is_some() {
            "••••••••"
        } else {
            ""
        });
        result.map_err(|_| "授权输入含空白、控制字符或过长，已清空。".to_owned())
    }

    pub(super) fn cancel_authorization(&mut self) {
        let resume = self.account.resume.take();
        self.close_picker();
        self.query = Editor::default();
        self.upstream = resume.map(|wizard| *wizard);
        self.notice = "已取消登录。".into();
    }

    pub(super) fn authorization_hint(&self) -> &'static str {
        match &self.account.flow {
            Some(f) if f.answer.is_some() && f.allow_empty => "Enter 提交   Esc 取消",
            Some(f) if !f.code.is_empty() => "c 复制验证码   u 复制链接   Esc 取消",
            Some(f) if !f.url.is_empty() => "c 复制链接   ↑↓ 滚动   Enter 提交   Esc 取消",
            _ => "Enter 提交   Esc 取消",
        }
    }

    pub(super) fn authorization_lines(
        &mut self,
        w: usize,
        cap: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> Vec<String> {
        let Some(flow) = self.account.flow.as_mut() else {
            return Vec::new();
        };
        let t = self.theme;
        let provider = &self.account.provider;
        let method = kiana_ai::auth::login::LoginMethod::for_provider(provider);
        // Device codes and a scrollable line of URL take priority over
        // explanatory text when the terminal is short.
        let mut lines = vec![];
        let reserved = usize::from(!flow.code.is_empty()) + usize::from(!flow.url.is_empty());
        if cap >= reserved + 2 {
            let title = format!("  {provider}  ·  {}", method.label());
            lines.push(t.ink(Strong, &clip(&title, w)));
        }
        if !flow.code.is_empty() {
            hits.row(0, y + lines.len(), w, Target::Key("c"));
            lines.push(t.ink(Mint, &clip(&format!("  {}   c 复制验证码", flow.code), w)));
        }
        if cap > reserved {
            lines.push(t.ink(Text, &clip(&format!("  {}", flow.message), w)));
        }
        let width = w.saturating_sub(4).max(1);
        let chunks = flow.url.as_bytes().chunks(width);
        let room = cap.saturating_sub(lines.len());
        flow.max_offset = chunks.len().saturating_sub(room);
        flow.offset = flow.offset.min(flow.max_offset);
        let offset = flow.offset;
        let key = if flow.code.is_empty() { "c" } else { "u" };
        for piece in chunks.skip(offset).take(room) {
            hits.row(0, y + lines.len(), w, Target::Key(key));
            if let Ok(chunk) = std::str::from_utf8(piece) {
                lines.push(t.ink(Hint, &format!("  {chunk}")));
            }
        }
        lines.truncate(cap);
        lines
    }
}

impl Flow {
    fn event(&mut self, event: AuthEvent) {
        match event {
            AuthEvent::AuthUrl { url, .. } => self.show_url(url, true),
            AuthEvent::DeviceCode {
                user_code,
                verification_uri,
                open_browser_on_confirm,
                ..
            } => {
                if user_code.len() <= 128 && user_code.bytes().all(|c| c.is_ascii_graphic()) {
                    self.code = user_code;
                }
                self.message = "请在下方地址输入验证码，等待浏览器确认。".into();
                self.show_url(verification_uri, open_browser_on_confirm.unwrap_or(true));
            }
            AuthEvent::Progress { .. } if self.answer.is_none() && self.code.is_empty() => {
                self.message = "正在验证授权，请稍候…".into();
            }
            _ => {}
        }
    }

    fn show_url(&mut self, url: String, open: bool) {
        if url.len() <= 16 * 1024
            && url.starts_with("https://")
            && url.bytes().all(|c| c.is_ascii_graphic())
        {
            if open {
                provider_login::open_authorization(&url);
            }
            self.url = url;
            self.offset = 0;
        }
    }
}
