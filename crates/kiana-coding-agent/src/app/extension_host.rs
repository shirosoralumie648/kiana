//! 按项目可信度和扩展来源准备脚本宿主。信任选择阶段和会话运行阶段使用不同的加载条件。

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use kiana_config::settings::SettingsManager;
use kiana_core::config::CONFIG_DIR_NAME;
use kiana_core::source_info::BUILTIN_PATH_PREFIX;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::{InlineExtension, LoadExtensionsResult};
use kiana_extensions::host_runtime::{Host, default_js_host_config, initialize_with_config};
pub(crate) use kiana_extensions::host_runtime::{host_handle, require_host};
use kiana_extensions::loader::discovery::discover_extensions_in_dir;
use kiana_extensions::loader::js_host::JsHostConfig;
use kiana_resources::loader::instructions::{InstructionEscape, InstructionsResult};
use kiana_resources::loader::{
    AgentsFilesResult, DefaultResourceLoader, DefaultResourceLoaderOptions, PromptsResult,
    ResourceExtensionPaths, ResourceLoader, ResourceLoaderError, ResourceLoaderReloadOptions,
    SkillsResult, SystemPromptSource, ThemesResult,
};

pub(crate) async fn load_trust_extensions(
    cwd: &str,
    agent_dir: &str,
    settings: &SettingsManager,
    factories: Vec<InlineExtension>,
    host: &Host,
) -> Result<LoadExtensionsResult, String> {
    let sources = ExtensionSources::new(cwd, agent_dir, settings.clone(), true, &[]);
    if host.borrow().is_none() && sources.may_load_js() {
        // Pre-trust resolution only loads personal/global extensions (never project extensions)
        // and must allow `project_trust` listeners while IMDS stays blocked.
        let _ = initialize_with_config(
            &mut host.borrow_mut(),
            JsHostConfig::trusted_compatibility(),
        );
    }
    DefaultResourceLoader::new(DefaultResourceLoaderOptions {
        cwd: cwd.to_owned(),
        agent_dir: agent_dir.to_owned(),
        settings_manager: Some(settings.clone()),
        extension_factories: factories,
        ..DefaultResourceLoaderOptions::default()
    })
    .load_project_trust_extensions()
    .await
    .map_err(|error| error.to_string())
}

#[derive(Clone)]
pub(crate) struct ExtensionSources {
    cwd: PathBuf,
    agent_dir: PathBuf,
    settings: SettingsManager,
    automatic: bool,
    explicit: bool,
}

impl ExtensionSources {
    pub(crate) fn new(
        cwd: &str,
        agent_dir: &str,
        settings: SettingsManager,
        automatic: bool,
        explicit_paths: &[String],
    ) -> Self {
        Self {
            cwd: PathBuf::from(cwd),
            agent_dir: PathBuf::from(agent_dir),
            settings,
            automatic,
            explicit: explicit_paths
                .iter()
                .any(|path| !path.starts_with(BUILTIN_PATH_PREFIX)),
        }
    }

    fn may_load_js(&self) -> bool {
        self.explicit
            || (self.automatic
                && (has_configured_extensions(self.settings.get_global_settings())
                    || !discover_extensions_in_dir(&self.agent_dir.join("extensions")).is_empty()
                    || self.settings.is_project_trusted()
                        && (has_configured_extensions(self.settings.get_project_settings())
                            || !discover_extensions_in_dir(
                                &self.cwd.join(CONFIG_DIR_NAME).join("extensions"),
                            )
                            .is_empty())))
    }

    pub(super) fn prepare_runtime_host(&self, eager: bool) -> Host {
        let host = host_handle();
        if eager {
            // Installing the first JS engine clears the loader's live extension entries.
            // Install it before native extensions register so they can publish tools at startup.
            let _ = initialize_with_config(
                &mut host.borrow_mut(),
                default_js_host_config(Some(&self.cwd), Some(&self.agent_dir)),
            );
        } else {
            self.prepare(&host, false);
        }
        host
    }

    pub(crate) fn prepare(&self, host: &Host, reload: bool) {
        // A generation remains live while any session or command still uses it.
        let exclusive = Rc::strong_count(host) == 1;
        let mut slot = host.borrow_mut();
        match slot.as_mut() {
            Some(engine) if reload && exclusive => {
                if let Err(error) = engine.reload() {
                    kiana_core::tracing::warn!(target: "kiana::extension_host", "operation=reload error={error}");
                }
            }
            None if self.may_load_js() => {
                let _ = initialize_with_config(
                    &mut slot,
                    default_js_host_config(Some(&self.cwd), Some(&self.agent_dir)),
                );
            }
            _ => {}
        }
    }

    pub(super) fn with_project_trust(
        &self,
        host: &Host,
        options: Option<ResourceLoaderReloadOptions>,
    ) -> Option<ResourceLoaderReloadOptions> {
        let mut options = options?;
        if self.automatic
            && let Some(resolve) = options.resolve_project_trust.take()
        {
            let sources = self.clone();
            let host = Rc::clone(host);
            options.resolve_project_trust = Some(Box::new(move |extensions| {
                let resolve = resolve(extensions);
                let sources = sources.clone();
                let host = Rc::clone(&host);
                Box::pin(async move {
                    let trusted = resolve.await;
                    if trusted {
                        sources.settings.set_project_trusted(true);
                        sources.prepare(&host, false);
                    }
                    trusted
                })
            }));
        }
        Some(options)
    }
}

fn has_configured_extensions(settings: kiana_config::settings::schema::Settings) -> bool {
    // Package discovery keeps user and project sources separate; profile overlays can
    // hide a list in effective settings without removing the underlying resource source.
    let nonempty = |value: serde_json::Value| match value {
        serde_json::Value::Array(items) => !items.is_empty(),
        serde_json::Value::String(text) => !text.is_empty(),
        _ => false,
    };
    let files = match settings.raw("extensions") {
        Some(serde_json::Value::Array(entries)) => entries
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|path| {
                !path
                    .trim_start_matches('+')
                    .starts_with(BUILTIN_PATH_PREFIX)
            }),
        Some(value) => nonempty(value),
        None => false,
    };
    files || settings.raw("packages").is_some_and(nonempty)
}

/// Rotate the engine after the session has shut down its outgoing extensions and
/// before the resource loader evaluates the next generation.
pub(super) struct HostedResources {
    sources: ExtensionSources,
    host: Host,
    inner: Arc<dyn ResourceLoader>,
    logged_errors: std::cell::RefCell<std::collections::HashSet<(String, String)>>,
}

impl HostedResources {
    pub(super) fn wrap(
        sources: ExtensionSources,
        host: Host,
        inner: Arc<dyn ResourceLoader>,
    ) -> Arc<dyn ResourceLoader> {
        #[allow(
            clippy::arc_with_non_send_sync,
            reason = "thread-local ResourceLoader API"
        )]
        let loader = Arc::new(Self {
            sources,
            host,
            inner,
            logged_errors: std::cell::RefCell::new(std::collections::HashSet::new()),
        });
        loader
    }

    fn log_load_errors(&self, errors: &[kiana_ext_api::types::LoadError]) {
        if errors.is_empty() {
            self.logged_errors.borrow_mut().clear();
            return;
        }
        let mut seen = self.logged_errors.borrow_mut();
        for error in errors {
            let key = (error.path.clone(), error.error.clone());
            if seen.insert(key) {
                kiana_core::tracing::warn!(
                    target: "kiana::extension_host",
                    "extension_load_failed path={} error={}",
                    error.path,
                    error.error
                );
            }
        }
    }
}

impl ResourceLoader for HostedResources {
    fn get_extensions(&self) -> LoadExtensionsResult {
        let result = self.inner.get_extensions();
        self.log_load_errors(&result.errors);
        result
    }

    fn skill_inventory(&self) -> Vec<kiana_resources::package::ResolvedResource> {
        self.inner.skill_inventory()
    }

    fn refresh_skills(&self) -> LocalBoxFuture<'_, Result<(), ResourceLoaderError>> {
        self.inner.refresh_skills()
    }

    fn get_skills(&self) -> SkillsResult {
        self.inner.get_skills()
    }

    fn get_prompts(&self) -> PromptsResult {
        self.inner.get_prompts()
    }

    fn get_themes(&self) -> ThemesResult {
        self.inner.get_themes()
    }

    fn get_agents_files(&self) -> AgentsFilesResult {
        self.inner.get_agents_files()
    }

    fn refresh_project_instructions(&self) {
        self.inner.refresh_project_instructions();
    }

    fn get_instructions(&self) -> InstructionsResult {
        self.inner.get_instructions()
    }

    fn load_nested_instructions(&self, dirs: &[PathBuf]) -> InstructionsResult {
        self.inner.load_nested_instructions(dirs)
    }

    fn load_path_rules(&self, paths: &[PathBuf]) -> InstructionsResult {
        self.inner.load_path_rules(paths)
    }

    fn instruction_escape(&self) -> InstructionEscape {
        self.inner.instruction_escape()
    }

    fn get_system_prompt(&self) -> Option<String> {
        self.inner.get_system_prompt()
    }

    fn get_system_prompt_source(&self) -> Option<SystemPromptSource> {
        self.inner.get_system_prompt_source()
    }

    fn get_append_system_prompt(&self) -> Vec<String> {
        self.inner.get_append_system_prompt()
    }

    fn get_append_system_prompt_sources(&self) -> Vec<SystemPromptSource> {
        self.inner.get_append_system_prompt_sources()
    }

    fn extend_resources(&self, paths: ResourceExtensionPaths) -> Result<(), ResourceLoaderError> {
        self.inner.extend_resources(paths)
    }

    fn reload<'a>(
        &'a self,
        options: Option<ResourceLoaderReloadOptions>,
    ) -> LocalBoxFuture<'a, Result<(), ResourceLoaderError>> {
        Box::pin(async move {
            self.sources.prepare(&self.host, true);
            self.inner.reload(options).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn reload_starts_an_engine_only_after_a_file_extension_is_available() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let temp = tempfile::tempdir().unwrap();
                let agent_dir = temp.path().join("agent");
                let cwd = temp.path().join("project");
                std::fs::create_dir_all(agent_dir.join("extensions")).unwrap();
                std::fs::create_dir(&cwd).unwrap();
                let agent_dir = agent_dir.to_str().unwrap();
                let cwd = cwd.to_str().unwrap();
                let settings = SettingsManager::create(cwd, agent_dir);
                let sources = ExtensionSources::new(cwd, agent_dir, settings.clone(), true, &[]);
                let host = host_handle();
                #[allow(
                    clippy::arc_with_non_send_sync,
                    reason = "resources stay on this LocalSet"
                )]
                let inner = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                    cwd: cwd.to_owned(),
                    agent_dir: agent_dir.to_owned(),
                    settings_manager: Some(settings),
                    ..Default::default()
                }));
                let loader = HostedResources {
                    inner,
                    sources,
                    host,
                    logged_errors: std::cell::RefCell::new(std::collections::HashSet::new()),
                };
                loader.reload(None).await.unwrap();
                assert!(loader.host.borrow().is_none());

                std::fs::write(
                    PathBuf::from(agent_dir).join("extensions/example.ts"),
                    "export default function () {}",
                )
                .unwrap();
                loader.reload(None).await.unwrap();
                assert_eq!(loader.get_extensions().extensions.len(), 1);
                let generation = || loader.host.borrow().as_ref().unwrap().config().generation;
                let initial = generation();

                loader.reload(None).await.unwrap();
                assert_eq!(generation(), initial + 1);
                assert_eq!(loader.get_extensions().extensions.len(), 1);
            })
            .await;
    }

    struct CapturingWriter(std::sync::Mutex<Vec<String>>);
    impl kiana_core::tracing_init::LogWriter for CapturingWriter {
        fn write(&self, level: kiana_core::tracing::Level, target: &str, message: &str) {
            self.0
                .lock()
                .unwrap()
                .push(format!("{level} {target} {message}"));
        }
    }

    #[test]
    fn load_errors_log_path_and_error_once_per_distinct_error() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("project");
        let agent_dir = temp.path().join("agent");
        std::fs::create_dir_all(agent_dir.join("extensions")).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd = cwd.to_str().unwrap();
        let agent_dir = agent_dir.to_str().unwrap();
        let settings = SettingsManager::create(cwd, agent_dir);
        let sources = ExtensionSources::new(cwd, agent_dir, settings.clone(), true, &[]);
        #[allow(
            clippy::arc_with_non_send_sync,
            reason = "resources stay on this LocalSet"
        )]
        let inner = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
            cwd: cwd.to_owned(),
            agent_dir: agent_dir.to_owned(),
            settings_manager: Some(settings),
            ..Default::default()
        }));
        let loader = HostedResources {
            inner,
            sources,
            host: host_handle(),
            logged_errors: std::cell::RefCell::new(std::collections::HashSet::new()),
        };
        let writer = Arc::new(CapturingWriter(std::sync::Mutex::new(Vec::new())));
        kiana_core::tracing_init::set_log_writer(
            Some(writer.clone()),
            kiana_core::tracing::level_filters::LevelFilter::INFO,
        );
        let error = kiana_ext_api::types::LoadError {
            path: "/tmp/broken-extension.ts".to_owned(),
            error: "load failed".to_owned(),
        };
        loader.log_load_errors(std::slice::from_ref(&error));
        loader.log_load_errors(std::slice::from_ref(&error));
        loader.log_load_errors(&[]);
        loader.log_load_errors(std::slice::from_ref(&error));
        kiana_core::tracing_init::set_log_writer(
            None,
            kiana_core::tracing::level_filters::LevelFilter::OFF,
        );
        let captured = writer.0.lock().unwrap();
        let matching: Vec<&String> = captured
            .iter()
            .filter(|line| line.contains("extension_load_failed"))
            .collect();
        assert_eq!(matching.len(), 2, "{captured:?}");
        for line in matching {
            assert!(line.contains("WARN kiana::extension_host"), "{line}");
            assert!(line.contains("path=/tmp/broken-extension.ts"), "{line}");
            assert!(line.contains("error=load failed"), "{line}");
        }
    }

    #[test]
    fn default_host_config_enforces_capabilities_and_protects_agent_auth() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("project");
        let agent_dir = temp.path().join("agent");
        std::fs::create_dir_all(agent_dir.join("extensions")).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();

        let config = default_js_host_config(Some(&cwd), Some(&agent_dir));
        assert!(!config.is_trusted_compatibility());
        assert!(!config.capabilities.shell_exec);
        assert!(!config.capabilities.provider_intercept);
        assert!(!config.capabilities.mcp_register);
        assert!(!config.capabilities.terminal_raw_input);
        assert!(config.allowed_env_keys.is_empty());
        assert!(config.capabilities.timeout_ms < u64::MAX);
        let canonical_agent = std::fs::canonicalize(&agent_dir).unwrap();
        assert!(!config.capabilities.fs_read_roots.contains(&canonical_agent));
        assert!(
            config
                .capabilities
                .fs_read_roots
                .contains(&canonical_agent.join("extensions"))
        );
        let canonical_cwd = std::fs::canonicalize(&cwd).unwrap();
        assert_eq!(config.capabilities.fs_write_roots, vec![canonical_cwd]);
    }
}
