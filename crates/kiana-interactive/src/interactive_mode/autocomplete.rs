//! 交互命令补全与扩展补全适配。

use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use kiana_ai::types::Model;
use kiana_core::source_info::{SourceInfo, SourceScope};
use kiana_session::agent_session::AgentSession;
use kiana_tui::autocomplete::{
    ArgumentCompletionsFuture, AutocompleteItem, AutocompleteProvider,
    CombinedAutocompleteProvider, CommandEntry, SlashCommand,
};

use crate::model_search::get_model_search_text;
use crate::render_core::i18n::Translator;

use super::{
    ActiveEditor, InteractiveMode, commands, create_fuzzy_autocomplete_items,
    format_login_provider_completion_description, get_login_provider_completion_options,
    get_login_provider_search_text, prefix_autocomplete_description_with, thinking_level_literal,
};

/// 把扩展命令的异步补全适配成编辑器要求的 `Send` future。
///
/// 扩展的 `LocalBoxFuture` 不是 `Send`；这里把它转投到 LocalSet 上执行，再用
/// `Send` 的 oneshot 把结果送回。编辑器只在 UI 线程（LocalSet）里轮询补全。
fn adapt_extension_argument_completions(
    function: kiana_ext_api::types::ArgumentCompletionsFn,
) -> Box<dyn for<'a> Fn(&'a str) -> ArgumentCompletionsFuture<'a> + Send + Sync> {
    Box::new(move |prefix: &str| {
        let function = Arc::clone(&function);
        let prefix = prefix.to_string();
        Box::pin(async move {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            tokio::task::spawn_local(async move {
                let items = function(prefix).await;
                let _ = sender.send(items);
            });
            receiver.await.ok().flatten()
        })
    })
}

/// 给 provider 覆写 `triggerCharacters`（TS 直接给对象属性赋值；Rust 的 trait 只有
/// getter，因此用一层包装）。
struct TriggerCharactersProvider {
    inner: Box<dyn AutocompleteProvider>,
    triggers: Vec<char>,
}

impl AutocompleteProvider for TriggerCharactersProvider {
    fn trigger_characters(&self) -> Option<Vec<char>> {
        Some(self.triggers.clone())
    }

    fn get_suggestions<'a>(
        &'a mut self,
        lines: &'a [String],
        cursor_line: usize,
        cursor_col: usize,
        options: &'a kiana_tui::autocomplete::GetSuggestionsOptions,
    ) -> Pin<
        Box<
            dyn Future<Output = Option<kiana_tui::autocomplete::AutocompleteSuggestions>>
                + Send
                + 'a,
        >,
    > {
        self.inner
            .get_suggestions(lines, cursor_line, cursor_col, options)
    }

    fn apply_completion(
        &self,
        lines: &[String],
        cursor_line: usize,
        cursor_col: usize,
        item: &AutocompleteItem,
        prefix: &str,
    ) -> kiana_tui::autocomplete::ApplyCompletionResult {
        self.inner
            .apply_completion(lines, cursor_line, cursor_col, item, prefix)
    }

    fn should_trigger_file_completion(
        &self,
        lines: &[String],
        cursor_line: usize,
        cursor_col: usize,
    ) -> bool {
        self.inner
            .should_trigger_file_completion(lines, cursor_line, cursor_col)
    }
}

impl InteractiveMode {
    /// `getAutocompleteSourceTag(sourceInfo)`。
    ///
    /// 生成补全描述前缀的标签：来源是 `builtin` 时返回 `None`（调用方不再加前缀）；
    /// `auto` / `local` / `cli` 只返回作用域字母（`u` 用户、`p` 项目、`t` 临时）；
    /// `npm:` 返回 `<scope>:<原 source>`；git URL 返回 `<scope>:git:<host>/<path>[@ref]`；
    /// 其他来源只返回作用域字母。
    pub(crate) fn get_autocomplete_source_tag(
        &self,
        source_info: Option<&SourceInfo>,
    ) -> Option<String> {
        let source_info = source_info?;
        if source_info.source == "builtin" {
            return None;
        }
        let scope_prefix = match source_info.scope {
            SourceScope::User => "u",
            SourceScope::Project => "p",
            SourceScope::Temporary => "t",
        };
        let source = source_info.source.trim();
        if source == "auto" || source == "local" || source == "cli" {
            return Some(scope_prefix.to_string());
        }
        if let Some(rest) = source.strip_prefix("npm:") {
            let _ = rest;
            return Some(format!("{scope_prefix}:{source}"));
        }
        if let Some(git_source) = kiana_core::git::parse_git_url(source) {
            let r#ref = git_source
                .r#ref
                .map(|value| format!("@{value}"))
                .unwrap_or_default();
            return Some(format!(
                "{scope_prefix}:git:{}/{}{ref}",
                git_source.host, git_source.path
            ));
        }
        Some(scope_prefix.to_string())
    }

    /// `prefixAutocompleteDescription(description, sourceInfo)`。
    ///
    /// TS 用真值判断 `description ? \`[tag] ${description}\` : \`[tag]\``：`undefined` 与
    /// **空串**都落到 `[tag]`（没有尾随空格）。
    pub(crate) fn prefix_autocomplete_description(
        &self,
        description: Option<&str>,
        source_info: Option<&SourceInfo>,
    ) -> Option<String> {
        prefix_autocomplete_description_with(
            self.get_autocomplete_source_tag(source_info).as_deref(),
            description,
        )
    }

    pub(in crate::interactive_mode) const EXTRA_INTERACTIVE_COMMANDS: &[(
        &str,
        &str,
        Option<&str>,
    )] = &[
        ("queue", "Edit or delete individual queued messages", None),
        (
            "side",
            "Open, discard, or save a tool-free side conversation",
            Some("[exit|save]"),
        ),
        (
            "sessions",
            "Preview or apply session retention",
            Some("purge [--apply|--dry-run]"),
        ),
    ];

    /// `getBuiltInCommandConflictDiagnostics(extensionRunner)`。
    ///
    /// 把与内置斜杠命令重名的扩展命令转成 `Warning` 级资源诊断：扩展命令没有别名时
    /// 提示它会从补全中跳过，有别名时提示可用别名调用。调用方（资源列表）把结果并入
    /// 其他资源诊断一起展示。
    pub(crate) fn get_built_in_command_conflict_diagnostics(
        &self,
        extension_runner: &kiana_extensions::ExtensionRunner,
    ) -> Vec<kiana_core::diagnostics::ResourceDiagnostic> {
        let builtin_names: IndexSet<String> = kiana_core::slash_commands::BUILTIN_SLASH_COMMANDS
            .iter()
            .map(|command| command.name.clone())
            .chain(
                kiana_session::panel_commands::PANEL_COMMANDS
                    .iter()
                    .map(|command| command.name.to_string()),
            )
            .chain(
                Self::EXTRA_INTERACTIVE_COMMANDS
                    .iter()
                    .map(|(name, _, _)| (*name).to_owned()),
            )
            .collect();
        extension_runner
            .get_registered_commands()
            .into_iter()
            .filter(|command| {
                builtin_names.contains(kiana_core::slash_commands::canonical_slash_command_name(&command.name))
            })
            .map(|command| {
                let message = if command.invocation_name == command.name {
                    format!(
                        "Extension command '/{}' conflicts with built-in interactive command. Skipping in autocomplete.",
                        command.name
                    )
                } else {
                    format!(
                        "Extension command '/{}' conflicts with built-in interactive command. Available as '/{}'.",
                        command.name, command.invocation_name
                    )
                };
                kiana_core::diagnostics::ResourceDiagnostic {
                    kind: kiana_core::diagnostics::DiagnosticKind::Warning,
                    message,
                    path: Some(command.source_info.path.clone()),
                    collision: None,
                }
            })
            .collect()
    }

    /// `createBaseAutocompleteProvider()`。
    ///
    /// 依次组装内置斜杠命令、prompt 模板、扩展命令与技能命令，并为 `/model`、
    /// `/thinking`、`/login` 挂参数补全。扩展命令与内置命令同名时会被过滤掉（冲突诊断由
    /// [`Self::get_built_in_command_conflict_diagnostics`] 生成）；技能命令只在
    /// `get_enable_skill_commands()` 为真时生成，同时重建 `skill_commands` 映射
    /// （名称 → 文件路径）。
    ///
    /// `fd_path` 与 cwd 在这一刻被快照进 `CombinedAutocompleteProvider`。
    fn create_base_autocomplete_provider(&mut self) -> Box<dyn AutocompleteProvider> {
        let session = self.session();
        let translator = self.inner.borrow().render_core_host.translator();
        let description = |name: &str, fallback: &str| {
            let key = format!("command.{name}.description");
            let text = translator.t(&key, &[]);
            if text == key {
                fallback.to_string()
            } else {
                text
            }
        };

        let mut slash_commands = Self::built_in_slash_commands(&description);
        Self::install_builtin_argument_completions(&mut slash_commands, &session, &translator);

        // Prompt 模板
        let template_commands: Vec<SlashCommand> = session
            .prompt_templates()
            .into_iter()
            .map(|template| {
                let mut slash = SlashCommand::new(template.name.clone()).with_description(
                    self.prefix_autocomplete_description(
                        Some(&template.description),
                        Some(&template.source_info),
                    )
                    .unwrap_or_default(),
                );
                if let Some(hint) = &template.argument_hint {
                    slash = slash.with_argument_hint(hint.clone());
                }
                slash
            })
            .collect();

        // 扩展命令
        let builtin_command_names: IndexSet<String> = slash_commands
            .iter()
            .map(|command| command.name.clone())
            .collect();
        let extension_runner = session.extension_runner();
        let extension_commands: Vec<SlashCommand> = extension_runner
            .get_registered_commands()
            .into_iter()
            .filter(|command| {
                !builtin_command_names.contains(
                    kiana_core::slash_commands::canonical_slash_command_name(&command.name),
                )
            })
            .map(|command| {
                let mut slash = SlashCommand::new(command.invocation_name.clone());
                // TS 无条件调用 `prefixAutocompleteDescription(cmd.description, cmd.sourceInfo)`：
                // 没有描述时仍会得到 `[tag]`，只有 sourceInfo 为 builtin 时才是 undefined。
                if let Some(description) = self.prefix_autocomplete_description(
                    command.description.as_deref(),
                    Some(&command.source_info),
                ) {
                    slash = slash.with_description(description);
                }
                if let Some(completions) = command.get_argument_completions.clone() {
                    slash.get_argument_completions =
                        Some(adapt_extension_argument_completions(completions));
                }
                slash
            })
            .collect();

        if extension_runner.get_command("mcp").is_none() {
            slash_commands.push(
                SlashCommand::new("mcp")
                    .with_description(description("mcp", "View MCP server configuration")),
            );
        }

        // 技能命令
        self.inner.borrow_mut().skill_commands.clear();
        let mut skill_command_list: Vec<SlashCommand> = Vec::new();
        if self.settings_manager().get_enable_skill_commands() {
            let mut skill_commands = IndexMap::new();
            for skill in session.resource_loader().get_skills().skills {
                let command_name = format!("skill:{}", skill.name);
                skill_commands.insert(command_name.clone(), skill.file_path.clone());
                let mut slash = SlashCommand::new(command_name);
                if let Some(description) = self.prefix_autocomplete_description(
                    Some(&skill.description),
                    Some(&skill.source_info),
                ) {
                    slash = slash.with_description(description);
                }
                skill_command_list.push(slash);
            }
            self.inner.borrow_mut().skill_commands = skill_commands;
        }

        let mut commands: Vec<CommandEntry> = Vec::new();
        commands.extend(slash_commands.into_iter().map(CommandEntry::from));
        commands.extend(template_commands.into_iter().map(CommandEntry::from));
        commands.extend(extension_commands.into_iter().map(CommandEntry::from));
        commands.extend(skill_command_list.into_iter().map(CommandEntry::from));
        let cwd = session.session_manager().get_cwd().to_string();
        let fd_path = self.inner.borrow().fd_path.clone();
        Box::new(CombinedAutocompleteProvider::new(commands, cwd, fd_path))
    }

    fn built_in_slash_commands(description: &impl Fn(&str, &str) -> String) -> Vec<SlashCommand> {
        let mut slash_commands: Vec<SlashCommand> =
            kiana_core::slash_commands::BUILTIN_SLASH_COMMANDS
                .iter()
                .map(|command| {
                    let mut slash = SlashCommand::new(command.name.clone())
                        .with_description(description(&command.name, &command.description));
                    if let Some(hint) = &command.argument_hint {
                        slash = slash.with_argument_hint(hint.clone());
                    }
                    slash
                })
                .collect();

        // 面板命令与内置命令共用同一份补全列表。`/mcp` 由扩展注册。
        slash_commands.extend(kiana_session::panel_commands::PANEL_COMMANDS.iter().map(
            |command| {
                let mut slash = SlashCommand::new(command.name.to_string())
                    .with_description(description(command.name, command.description));
                if let Some(hint) = command.argument_hint {
                    slash = slash.with_argument_hint(hint.to_string());
                }
                let subcommands = commands::panels::work_engine_subcommands(command.name);
                if !subcommands.is_empty() {
                    slash.get_argument_completions = Some(Box::new(move |prefix: &str| {
                        let items: Vec<_> = subcommands
                            .iter()
                            .filter(|command| command.starts_with(prefix))
                            .map(|command| AutocompleteItem {
                                value: (*command).to_owned(),
                                label: (*command).to_owned(),
                                description: None,
                            })
                            .collect();
                        Box::pin(std::future::ready((!items.is_empty()).then_some(items)))
                    }));
                }
                slash
            },
        ));

        slash_commands.extend(Self::EXTRA_INTERACTIVE_COMMANDS.iter().map(
            |&(name, fallback, hint)| {
                let mut slash =
                    SlashCommand::new(name).with_description(description(name, fallback));
                if let Some(hint) = hint {
                    slash = slash.with_argument_hint(hint);
                }
                slash
            },
        ));
        slash_commands
    }

    fn install_builtin_argument_completions(
        slash_commands: &mut [SlashCommand],
        session: &AgentSession,
        translator: &Translator,
    ) {
        // `/model <prefix>`
        if let Some(model_command) = slash_commands.iter_mut().find(|c| c.name == "model") {
            let completion_session = session.clone();
            model_command.get_argument_completions = Some(Box::new(move |prefix: &str| {
                let models: Vec<Model> = {
                    let scoped = completion_session.scoped_models();
                    if !scoped.is_empty() {
                        scoped.into_iter().map(|scoped| scoped.model).collect()
                    } else {
                        completion_session.model_runtime().get_available_snapshot()
                    }
                };
                let items: Vec<Model> = models;
                if items.is_empty() {
                    return Box::pin(std::future::ready(None)) as ArgumentCompletionsFuture<'_>;
                }
                let completions = create_fuzzy_autocomplete_items(
                    items,
                    prefix,
                    |model| get_model_search_text(&model.id, &model.provider, Some(&model.name)),
                    |model| AutocompleteItem {
                        value: format!("{}/{}", model.provider, model.id),
                        label: model.id.clone(),
                        description: Some(model.provider.clone()),
                    },
                );
                Box::pin(std::future::ready(completions))
            }));
        }

        if let Some(copy_command) = slash_commands.iter_mut().find(|c| c.name == "copy") {
            copy_command.argument_hint = Some("[code]".to_string());
            let code_description = translator.t("copyCode.title", &[]);
            copy_command.get_argument_completions = Some(Box::new(move |prefix| {
                let items = "code".starts_with(prefix).then(|| {
                    vec![AutocompleteItem {
                        value: "code".to_string(),
                        label: "code".to_string(),
                        description: Some(code_description.clone()),
                    }]
                });
                Box::pin(std::future::ready(items))
            }));
        }

        // `/thinking <level>`
        if let Some(thinking_command) = slash_commands.iter_mut().find(|c| c.name == "thinking") {
            let completion_session = session.clone();
            thinking_command.get_argument_completions = Some(Box::new(move |prefix: &str| {
                let levels: Vec<&'static str> = completion_session
                    .get_available_thinking_levels()
                    .into_iter()
                    .map(thinking_level_literal)
                    .collect();
                let completions = create_fuzzy_autocomplete_items(
                    levels,
                    prefix,
                    |level| level.to_string(),
                    |level| AutocompleteItem {
                        value: level.to_string(),
                        label: level.to_string(),
                        description: None,
                    },
                );
                Box::pin(std::future::ready(completions))
            }));
        }

        // `/login <provider>`
        if let Some(login_command) = slash_commands.iter_mut().find(|c| c.name == "login") {
            let model_runtime = session.model_runtime().clone();
            login_command.get_argument_completions = Some(Box::new(move |prefix: &str| {
                let providers = get_login_provider_completion_options(
                    &commands::auth::login_provider_options(&model_runtime, None),
                );
                let completions = create_fuzzy_autocomplete_items(
                    providers,
                    prefix,
                    get_login_provider_search_text,
                    |provider| AutocompleteItem {
                        value: provider.id.clone(),
                        label: provider.id.clone(),
                        description: Some(format_login_provider_completion_description(provider)),
                    },
                );
                Box::pin(std::future::ready(completions))
            }));
        }
    }

    /// 构建一份 provider（`createBaseAutocompleteProvider` + `autocompleteProviderWrappers`）。
    ///
    /// `triggerCharacters` 的并集（`[...new Set(...)]`，保持首次出现顺序）用
    /// [`TriggerCharactersProvider`] 包装表达。
    pub(crate) fn build_autocomplete_provider(&mut self) -> Box<dyn AutocompleteProvider> {
        let mut provider: Box<dyn AutocompleteProvider> = self.create_base_autocomplete_provider();
        let wrappers = self.inner.borrow().autocomplete_provider_wrappers.clone();
        let mut trigger_characters: Vec<char> = Vec::new();
        for wrap_provider in wrappers {
            provider = wrap_provider(provider);
            if let Some(characters) = provider.trigger_characters() {
                trigger_characters.extend(characters);
            }
        }
        if !trigger_characters.is_empty() {
            let mut unique: Vec<char> = Vec::new();
            for character in trigger_characters {
                if !unique.contains(&character) {
                    unique.push(character);
                }
            }
            provider = Box::new(TriggerCharactersProvider {
                inner: provider,
                triggers: unique,
            });
        }
        provider
    }

    /// `setupAutocompleteProvider()`。
    ///
    /// TS：`this.autocompleteProvider = provider; this.defaultEditor.setAutocompleteProvider(provider);
    /// if (this.editor !== this.defaultEditor) this.editor.setAutocompleteProvider?.(provider);`
    ///
    /// Rust 的 trait 对象不能共享：给扩展编辑器再构建一份等价实例，并把重建工厂存入
    /// `autocomplete_provider` 供后续替换编辑器使用。
    pub(crate) fn setup_autocomplete_provider(&mut self) {
        let provider = self.build_autocomplete_provider();
        self.default_editor()
            .borrow_mut()
            .set_autocomplete_provider(provider);

        // `this.editor !== this.defaultEditor` → 活动编辑器是扩展提供的。
        let custom_editor = match &self.inner.borrow().editor {
            ActiveEditor::Custom { handle, .. } => Some(Rc::clone(handle)),
            ActiveEditor::Default { .. } => None,
        };
        if let Some(handle) = custom_editor {
            let provider = self.build_autocomplete_provider();
            handle
                .borrow_mut()
                .set_autocomplete_provider(Box::new(provider));
        }

        let weak = self.downgrade();
        self.inner.borrow_mut().autocomplete_provider = Some(Rc::new(move || {
            let inner = weak.upgrade()?;
            let mut mode = InteractiveMode { inner };
            Some(mode.build_autocomplete_provider())
        }));
    }

    /// `setCustomEditorComponent` 用：为新编辑器取一份当前配置的 provider。
    ///
    /// 对应 TS 的 `newEditor.setAutocompleteProvider(this.autocompleteProvider)`；Rust 侧
    /// 用重建工厂产生等价实例（见 [`AutocompleteProviderBuilder`](super::AutocompleteProviderBuilder)）。未初始化自动补全时
    /// 返回 `None`（TS 的 `this.autocompleteProvider` 也是 `undefined`）。
    pub(crate) fn autocomplete_provider_for_editor(
        &mut self,
    ) -> Option<Box<dyn AutocompleteProvider>> {
        let builder = self.inner.borrow().autocomplete_provider.clone();
        builder.and_then(|build| build())
    }

    /// Returns the editor's configured completion provider for integration tests.
    #[doc(hidden)]
    pub fn test_autocomplete_provider_for_editor(
        &mut self,
    ) -> Option<Box<dyn AutocompleteProvider>> {
        self.autocomplete_provider_for_editor()
    }
}
