//! Project trust and provider credentials are local interactions. Never put a
//! key into the composer, undo buffers, command history, session or RPC.
use super::*;
use crate::cli::provider_login;
use crate::credential_store_factory::InvocationCredentialStore;
use crate::ephemeral::{SecretString, clear_credential};
use kiana_ai::auth::login::LoginMethod;
use kiana_ai::auth::types::{ApiKeyCredential, AuthOperationOptions, Credential};
use kiana_config::trust::manager::{ProjectTrustStore, get_project_trust_options, normalize_cwd};
use kiana_config::trust::project_trust::save_project_trust_prompt_result;

#[derive(Default)]
pub(super) struct Account {
    pub(super) provider: String,
    pub(super) flow: Option<authorization::Flow>,
    pub(super) resume: Option<Box<upstream::Wizard>>,
    pub(super) key: Option<SecretString>,
    directory: String,
    validation: Option<tokio::task::JoinHandle<Result<SecretString, String>>>,
}

impl Drop for Account {
    fn drop(&mut self) {
        if let Some(task) = self.validation.take() {
            task.abort()
        }
    }
}

impl Account {
    pub(super) fn pending(&self) -> bool {
        self.flow.is_some() || self.validation.is_some()
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.pending().then(|| now + Duration::from_millis(25))
    }

    pub(super) fn update_key(&mut self, key: &str) -> Result<(), String> {
        if matches_key(key, "ctrl+u") {
            self.key = None;
            return Ok(());
        }
        let input = key
            .strip_prefix("\x1b[200~")
            .and_then(|s| s.strip_suffix("\x1b[201~"));
        let mut previous = self
            .key
            .take()
            .map(SecretString::into_inner)
            .unwrap_or_default();
        if matches_key(key, "backspace") {
            previous.pop();
        } else {
            let decoded = kiana_tui::keys::decode_printable_key(key);
            let text = input.map(str::trim).or(decoded.as_deref()).unwrap_or(key);
            if text.chars().any(|c| c.is_whitespace() || c.is_control())
                || previous.len().saturating_add(text.len()) > 16 * 1024
            {
                drop(SecretString::from(previous));
                return Err("密钥含空白或控制字符，或超过 16 KiB，已清空。".into());
            }
            previous.push_str(text);
        }
        self.key = (!previous.is_empty()).then(|| previous.into());
        Ok(())
    }
}

impl Ui {
    pub(super) fn local_settings(&self) -> Result<kiana_config::settings::SettingsManager, String> {
        self.idle()?;
        let manager = self.session.settings_manager();
        if manager.load_policy().read_only || manager.load_policy().skip_user_project_local {
            return Err("临时会话不保存凭据和信任选择。".into());
        }
        Ok(manager)
    }

    pub(super) fn trust_panel(&mut self) -> Result<(), String> {
        self.local_settings()?;
        if !self.local_project || self.work {
            return Err("请在项目目录中选择信任范围。".into());
        }
        self.account.directory = normalize_cwd(&self.cwd);
        let mut rows = vec![Choice::new("cancel", "取消", "保留现有决定")];
        for (index, opt) in get_project_trust_options(&self.cwd, false)
            .iter()
            .enumerate()
        {
            let label = if !opt.trusted {
                "不信任此项目"
            } else if index == 0 {
                "信任此项目"
            } else {
                "信任父目录和其中的项目"
            };
            rows.push(Choice::new(
                index.to_string(),
                label,
                opt.saved_path.as_deref().unwrap_or_default(),
            ));
        }
        self.open_panel(Panel::Trust, rows);
        Ok(())
    }

    pub(super) async fn trust_choice(&mut self, rpc: &mut Rpc, id: &str) -> Result<(), String> {
        let settings = self.local_settings()?;
        if self.account.directory != normalize_cwd(&self.cwd) {
            return Err("目录已变化，请重新选择信任范围。".into());
        }
        let options = get_project_trust_options(&self.cwd, false);
        let choice = id
            .parse::<usize>()
            .ok()
            .and_then(|i| options.get(i))
            .ok_or("请重新选择。")?;
        let store = ProjectTrustStore::new(&settings.agent_dir().to_string_lossy());
        save_project_trust_prompt_result(&store, choice).map_err(|_| "无法保存项目信任选择。")?;
        self.close_picker();
        settings.set_project_trusted(choice.trusted);
        self.reload_project(rpc).await?;
        let decision = if choice.trusted {
            "已信任此项目"
        } else {
            "已取消项目信任"
        };
        self.feed
            .note(false, format!("{decision}，已重载项目资源。"));
        Ok(())
    }

    pub(super) async fn reload_project(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        self.session
            .reload(None)
            .await
            .map_err(|e| format!("项目资源重载失败  ·  {e}"))?;
        self.session.refresh_context();
        self.refresh_preferences();
        self.ultra_keys = Self::ultra_keys(&self.session);
        self.theme = Theme::from_setting(self.session.settings_manager().get_theme().as_deref());
        self.context_percent.take();
        let catalog = rpc
            .call(json!({"type":"get_commands"}))
            .await
            .map_err(|e| e.to_string())?;
        self.resources = commands::resources(&catalog);
        Ok(())
    }

    pub(super) async fn provider_panel(&mut self, logout: bool, args: &str) -> Result<(), String> {
        let settings = self.local_settings()?;
        if args.contains(char::is_whitespace) {
            return Err("命令只接受渠道名。请在专用输入框粘贴密钥。".into());
        }
        let model = self.session.model();
        let runtime = self.session.model_runtime();
        let mut ids = runtime
            .get_providers()
            .iter()
            .map(|p| p.id().to_owned())
            .collect::<Vec<_>>();
        ids.extend(runtime.get_registered_provider_ids());
        ids.extend(runtime.get_models(None).into_iter().map(|m| m.provider));
        let legacy = logout
            && runtime
                .list_credentials(Default::default())
                .await
                .is_ok_and(|entries| {
                    entries
                        .iter()
                        .any(|entry| entry.provider_id == "openai-codex")
                });
        if legacy {
            ids.push("openai-codex".into());
        }
        ids.retain(|id| !id.is_empty() && id != kiana_config::cloud::CLOUD_PROVIDER);
        if !logout {
            ids.extend(["ollama".to_owned(), "lmstudio".to_owned()]);
        }
        ids.sort_unstable();
        ids.dedup();
        ids.sort_by_key(|p| model.as_ref().is_none_or(|m| m.provider != *p));
        if !args.is_empty() {
            if ids.iter().any(|id| id == args) {
                return self.provider_choice(logout, args);
            }
            return Err("未找到这个渠道。使用 /login 查看可用渠道。".into());
        }
        let mut rows = Vec::new();
        let mut saved = None;
        for id in ids {
            let method = runtime.provider_login_method(&id);
            let detected = runtime.has_configured_auth(&id);
            if method == LoginMethod::Legacy && !legacy {
                continue;
            }
            let mut hint = method.describe(detected);
            if runtime.is_using_oauth(&id) && method.interactive() {
                if saved.is_none() {
                    saved = InvocationCredentialStore::open(&settings, true)
                        .await
                        .ok()
                        .map(|s| s.store());
                }
                if let Some(store) = &saved
                    && let Ok(Some(credential)) = store.read(&id, Default::default()).await
                {
                    hint = format!(
                        "{} · {}",
                        method.label(),
                        provider_login::signed_in(&credential)
                    );
                    clear_credential(credential);
                }
            } else if method == LoginMethod::ApiKey
                && !logout
                && let Some(link) = provider_login::key_page(runtime, &id)
            {
                hint.push_str(" · ");
                hint.push_str(link);
            }
            rows.push(Choice::new(&id, &id, &hint));
        }
        self.open_panel(if logout { Panel::Logout } else { Panel::Login }, rows);
        Ok(())
    }

    pub(super) fn provider_choice(&mut self, logout: bool, provider: &str) -> Result<(), String> {
        self.local_settings()?;
        self.account.provider = provider.to_owned();
        self.account.key = None;
        if logout {
            self.open_panel(
                Panel::Remove,
                vec![
                    Choice::new("cancel", "取消", "保留当前凭据"),
                    Choice::new(
                        "remove",
                        &format!("退出 {provider}"),
                        "删除已保存的渠道凭据，不改环境变量",
                    ),
                ],
            );
        } else {
            let runtime = self.session.model_runtime();
            let method = runtime.provider_login_method(provider);
            if method == LoginMethod::ApiKey {
                return self.login_choice("key");
            }
            let mut rows = vec![];
            if method.interactive() {
                rows.push(Choice::new(
                    "web",
                    method.label(),
                    if provider_login::headless() {
                        "SSH · 复制链接，在其他设备上授权"
                    } else {
                        "打开浏览器，或粘贴回调地址"
                    },
                ));
            } else {
                let description = method.describe(runtime.has_configured_auth(provider));
                rows.push(Choice::new("dismiss", &description, method.guidance()));
            }
            if method.interactive()
                || method.cloud()
                    && runtime
                        .get_provider(provider)
                        .is_some_and(|p| p.auth().api_key.is_some())
            {
                rows.push(Choice::new(
                    "key",
                    "使用 API 密钥",
                    provider_login::setup_link(runtime, provider),
                ));
            }
            if method == LoginMethod::Local {
                rows.push(Choice::new(
                    "local",
                    "添加本机服务",
                    "配置服务地址并读取模型",
                ));
            }
            if method == LoginMethod::Legacy {
                rows.push(Choice::new(
                    "openai",
                    "转到 OpenAI",
                    "使用 ChatGPT 或 API 密钥",
                ));
            }
            self.open_panel(Panel::LoginMethod, rows);
        }
        Ok(())
    }

    pub(super) fn login_choice(&mut self, id: &str) -> Result<(), String> {
        let provider = self.account.provider.clone();
        match id {
            "web" => return self.authorize(&provider),
            "local" => return self.add_upstream(),
            "openai" => return self.provider_choice(false, "openai"),
            "key" => self.open_panel(
                Panel::Key,
                vec![
                    Choice::new(
                        "save",
                        &format!("{provider}  ·  粘贴 API 密钥"),
                        "Enter 登录   Ctrl+U 清空   Esc 取消",
                    ),
                    Choice::new(
                        "help",
                        "申请密钥 · Ctrl+O 复制",
                        provider_login::setup_link(self.session.model_runtime(), &provider),
                    ),
                ],
            ),
            _ => self.close_picker(),
        }
        Ok(())
    }

    pub(super) async fn copy_key_page(&mut self) -> Result<(), String> {
        let provider = &self.account.provider;
        let runtime = self.session.model_runtime();
        let url =
            provider_login::key_page(runtime, provider).ok_or("请向该渠道的管理员申请凭据。")?;
        kiana_core::clipboard::copy_to_clipboard(url)
            .await
            .map_err(|_| format!("请手动复制 {url}"))?;
        self.notice = format!("已复制 {url}");
        Ok(())
    }

    pub(super) fn key_input(&mut self, key: &str) -> Result<(), String> {
        if matches_key(key, "escape") || matches_key(key, "ctrl+c") {
            self.close_picker();
            return Ok(());
        }
        if self.account.validation.is_some() {
            self.notice = "正在校验密钥…   Esc 取消".into();
            return Ok(());
        }
        if matches_key(key, "enter") {
            self.local_settings()?;
            let secret = self.account.key.take().ok_or("请粘贴 API 密钥。")?;
            let name = self.account.provider.clone();
            let runtime = self.session.model_runtime().clone();
            self.query = Editor::default();
            self.notice = "正在校验密钥…   Esc 取消".into();
            self.account.validation = Some(tokio::spawn(async move {
                runtime
                    .verify_provider_key(&name, &secret)
                    .await
                    .map_err(model_catalog::probe_error)?;
                Ok(secret)
            }));
            return Ok(());
        }
        let result = self.account.update_key(key);
        self.query = Editor::new(if self.account.key.is_some() {
            "••••••••"
        } else {
            ""
        });
        result
    }

    pub(super) async fn poll_login(&mut self) -> bool {
        if self.account.flow.is_some() {
            return self.poll_authorization().await;
        }
        if !self
            .account
            .validation
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
        {
            return false;
        }
        let validation = self.account.validation.take().unwrap().await;
        self.notice = match validation {
            Ok(Ok(secret)) => self.save_provider(secret).await.err().unwrap_or_default(),
            Ok(Err(error)) => format!("{error} 未保存密钥。"),
            Err(_) => "校验密钥已中断。".into(),
        };
        true
    }

    async fn save_provider(&mut self, secret: SecretString) -> Result<(), String> {
        let settings = self.local_settings()?;
        let name = self.account.provider.clone();
        store_key(&settings, &name, secret.clone()).await?;
        self.close_picker();
        self.session
            .model_runtime()
            .set_runtime_api_key(&name, &secret, Default::default())
            .await
            .map_err(|_| "密钥已保存，当前会话刷新失败。请用 /model refresh 重试。")?;
        self.feed
            .note(false, format!("已登录 {name}。使用 /model 选择模型。"));
        if self.session.model().is_none_or(|m| m.provider != name) {
            self.pick(Picker::Models);
            self.query = Editor::new(name);
        }
        Ok(())
    }

    pub(super) async fn logout_provider(&mut self) -> Result<(), String> {
        let settings = self.local_settings()?;
        let name = self.account.provider.clone();
        self.close_picker();
        let warning = provider_login::revocation_warning(&settings, &name, false).await;
        let runtime = self.session.model_runtime();
        runtime
            .logout(&name, Default::default())
            .await
            .map_err(|_| "无法删除已保存的凭据。")?;
        runtime
            .remove_runtime_api_key(&name, Default::default())
            .await
            .map_err(|_| "本次会话凭据刷新失败。")?;
        if let Some(warning) = warning {
            self.notice = warning.into();
        }
        self.feed.note(
            false,
            format!("已退出 {name}。环境变量和手写的渠道配置仍然有效。"),
        );
        Ok(())
    }
}

pub(super) async fn store_key(
    settings: &kiana_config::settings::SettingsManager,
    name: &str,
    copy: SecretString,
) -> Result<(), String> {
    let credentials = InvocationCredentialStore::open(settings, false)
        .await
        .map_err(|_| "无法打开凭据存储。")?
        .store();
    let saved = credentials
        .modify(
            name,
            Box::new(move |old| {
                old.into_iter().for_each(clear_credential);
                Box::pin(async move {
                    Ok(Some(Credential::ApiKey(ApiKeyCredential {
                        key: Some(copy.into_inner()),
                        ..Default::default()
                    })))
                })
            }),
            AuthOperationOptions::default(),
        )
        .await
        .map_err(|_| "无法保存密钥。")?;
    saved.into_iter().for_each(clear_credential);
    Ok(())
}
