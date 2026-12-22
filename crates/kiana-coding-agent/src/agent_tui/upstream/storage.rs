//! Edit only single-provider user overlays. Preserve unrelated model settings,
//! reject unsafe rewrites and detect changes since opening the form.
use super::*;
use crate::{
    credential_store_factory::InvocationCredentialStore,
    ephemeral::{SecretString, clear_credential},
};
use kiana_ai::{auth::types::Credential, models::ModelsRefreshOptions};
use kiana_config::{
    atomic_file::{AtomicWriteMode, write_atomic},
    models::config_file::validate_models_config,
    settings::SettingsManager,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
}

fn read(path: &Path) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(info) if info.is_file() && info.len() <= 8 * 1024 * 1024 => fs::read_to_string(path)
            .map(Some)
            .map_err(|_| "无法读取渠道文件。".into()),
        _ => Err("仅支持不超过 8 MiB 的普通渠道文件。".into()),
    }
}

pub(super) fn directory(session: &AgentSession) -> Result<PathBuf, String> {
    let path = session
        .model_runtime()
        .models_json_path()
        .and_then(|s| Path::new(s).parent())
        .ok_or("当前会话未加载用户模型目录。")?
        .join("models.d");
    match fs::symlink_metadata(&path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(path),
        Ok(info) if info.is_dir() => Ok(path),
        _ => Err("models.d 必须是用户目录下的普通文件夹。".into()),
    }
}

pub(super) fn names(path: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let name = file.strip_suffix(".json")?;
            valid(name).then(|| name.to_owned())
        })
        .collect();
    names.sort();
    names
}

impl Wizard {
    pub(super) fn open_existing(&mut self, index: usize) -> Result<(), String> {
        let name = self.saved.get(index).ok_or("请选择已有渠道。")?.clone();
        let raw = read(&self.directory.join(format!("{name}.json")))?.ok_or("文件已经移除。")?;
        let data =
            kiana_json::parse(&raw).map_err(|_| "此文件含注释或无效 JSON，请用编辑器修改。")?;
        let p = &data["providers"][&name];
        let protocol = p["api"].as_str().unwrap_or(APIS[0].0);
        let unsupported = p.get("headers").is_some()
            || p.get("apiKey").is_some()
            || p.get("oauth").is_some()
            || p.get("modelOverrides").is_some()
            || !matches!(p["auth"]["kind"].as_str(), Some("none" | "keychain") | None)
            || !APIS.iter().any(|v| v.0 == protocol)
            || !data["providers"].as_object().is_some_and(|v| v.len() == 1)
            || !validate_models_config(&data).is_empty();
        let models = p["models"]
            .as_array()
            .ok_or("此文件没有保存模型清单，请在编辑器中修改。")?;
        if unsupported
            || models
                .iter()
                .any(|m| m.get("headers").is_some() || m.get("baseUrl").is_some())
        {
            return Err("此文件含高级配置或多个渠道，请在编辑器中修改，原文件已保留。".into());
        }
        self.name = Editor::new(name);
        self.url = Editor::new(p["baseUrl"].as_str().unwrap_or_default());
        self.protocol = protocol.to_owned();
        self.no_key = p["auth"]["kind"] == "none";
        self.secret = Default::default();
        self.models = models.iter().map(|v| Row::existing(v, protocol)).collect();
        self.checked = Some(self.identity());
        self.previous = Some(raw);
        self.original = data;
        self.focus = 1;
        self.page = Page::Connect;
        Ok(())
    }

    pub(super) fn check_target(&self, session: &AgentSession) -> Result<PathBuf, String> {
        let name = self.name.text.trim();
        if !valid(name) {
            return Err("渠道名请用字母、数字、中文、短横线或下划线。".into());
        }
        if directory(session)? != self.directory {
            return Err("模型目录已变化，请重新打开。".into());
        }
        let path = self.directory.join(format!("{name}.json"));
        if self.previous.is_none()
            && (session.model_runtime().get_provider(name).is_some()
                || session
                    .model_runtime()
                    .model_provider_config(name)
                    .is_some()
                || name == "kiana")
        {
            return Err("渠道已存在或名称保留，请选择已有渠道或改名。".into());
        }
        if self.previous != read(&path)? {
            return Err("渠道配置已变化，未覆盖，请重新打开。".into());
        }
        Ok(path)
    }

    pub(super) async fn key_for_probe(
        &self,
        settings: &SettingsManager,
    ) -> Result<Option<SecretString>, String> {
        if self.no_key {
            return Ok(None);
        }
        if let Some(key) = &self.secret.key {
            return Ok(Some(key.clone()));
        }
        let name = &self.name.text;
        let saved = &self.original["providers"][name];
        if saved["baseUrl"] != self.url.text || saved["auth"]["kind"] == "none" {
            return Err("请填写密钥或选择无需密钥。更换地址时需重新输入。".into());
        }
        let store = InvocationCredentialStore::open(settings, false)
            .await
            .map_err(|_| "无法打开凭据存储。")?
            .store();
        let old = store
            .read(name, Default::default())
            .await
            .map_err(|_| "无法读取凭据。")?;
        let key = match old {
            Some(Credential::ApiKey(mut data)) => {
                let key = data.key.take().map(SecretString::from);
                clear_credential(Credential::ApiKey(data));
                key
            }
            other => {
                other.into_iter().for_each(clear_credential);
                None
            }
        };
        key.map(Some).ok_or_else(|| "请重新输入密钥。".into())
    }

    fn document(&self) -> Result<String, String> {
        let name = self.name.text.trim();
        let mut data = self.original.clone();
        let p = &mut data["providers"][name];
        p["api"] = json!(self.protocol);
        p["baseUrl"] = json!(self.url.text.trim());
        p["auth"] = json!({"kind":if self.no_key {"none"} else {"keychain"}});
        // The selected set is authoritative. Automatic discovery would restore
        // the rows the user deliberately unchecked on the next startup.
        p["discoverModels"] = json!(false);
        p["models"] = Value::Array(
            self.models
                .iter()
                .filter(|m| m.selected)
                .map(|m| m.value.clone())
                .collect(),
        );
        if !validate_models_config(&data).is_empty() {
            return Err("模型参数未通过配置校验，请检查档位、价格与长度。".into());
        }
        let text = format!("{}\n", kiana_json::js_object::stringify_pretty(&data, 2));
        if text.len() > 8 * 1024 * 1024 {
            return Err("所选模型清单太大，请减少勾选。".into());
        }
        if self
            .secret
            .key
            .as_deref()
            .is_some_and(|k| k.len() >= 4 && text.contains(k))
        {
            return Err("配置中发现密钥，请检查地址和渠道名，未写入。".into());
        }
        Ok(text)
    }

    pub(super) async fn persist(&mut self, ui: &mut Ui, delete: bool) -> Result<(), String> {
        let settings = ui.local_settings()?;
        let path = self.check_target(&ui.session)?;
        let name = self.name.text.trim().to_owned();
        let runtime = ui.session.model_runtime().clone();
        if delete {
            if self.previous.is_none() {
                return Err("没有可移除的渠道。".into());
            }
            fs::remove_file(&path).map_err(|_| "无法删除渠道文件。")?;
        } else {
            if self.checked.as_ref() != Some(&self.identity()) {
                return Err("请先重新测试连接。".into());
            }
            let content = self.document()?;
            fs::create_dir_all(&self.directory).map_err(|_| "无法创建用户模型目录。")?;
            self.check_target(&ui.session)?;
            write_atomic(&path, content.as_bytes(), AtomicWriteMode::Private)
                .map_err(|_| "无法保存渠道文件。")?;
            if let Some(key) = self.secret.key.as_ref().filter(|_| !self.no_key)
                && let Err(error) = account::store_key(&settings, &name, key.clone()).await
            {
                if read(&path)?.as_deref() == Some(&content) {
                    let rollback = match &self.previous {
                        Some(old) => write_atomic(&path, old.as_bytes(), AtomicWriteMode::Private),
                        None => fs::remove_file(&path),
                    };
                    rollback.map_err(|_| "凭据和配置回滚均失败，请检查 models.d。")?;
                }
                return Err(error);
            }
            self.previous = Some(content);
        }
        if delete || self.no_key {
            if self.original["providers"][&name]["auth"]["kind"] == "keychain" {
                runtime
                    .logout(&name, Default::default())
                    .await
                    .map_err(|_| "渠道已更改，但移除凭据失败。")?;
            }
            runtime
                .remove_runtime_api_key(&name, Default::default())
                .await
                .map_err(|_| "渠道已更改，刷新凭据失败。")?;
        }
        runtime
            .refresh(ModelsRefreshOptions {
                allow_network: Some(false),
                ..Default::default()
            })
            .await
            .map_err(|_| "渠道已更改，模型目录刷新失败。请用 /model refresh 重试。")?;
        if !delete
            && !self.no_key
            && let Some(key) = self.secret.key.as_ref()
        {
            runtime
                .set_runtime_api_key(&name, key, Default::default())
                .await
                .map_err(|_| "密钥已保存，请用 /model refresh 重试。")?;
        }
        if delete {
            ui.feed
                .note(false, format!("已移除渠道 {name}。请重新选择模型。"));
            ui.pick(Picker::Models);
        } else {
            let first = self
                .models
                .iter()
                .find(|v| v.selected)
                .ok_or("请选择对话模型。")?;
            let id = format!("{name}/{}", first.id());
            ui.model(&id).await?;
            let action = if ui.model_quote_pending() {
                "待确认切换至"
            } else {
                "已选择"
            };
            ui.feed
                .note(false, format!("已保存渠道 {name}，{action} {id}。"));
        }
        Ok(())
    }
}
