//! WP17-AC22：系统提示段落在 JS 与原生 handler 之间按派发顺序合并。

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use kiana_ai::types::UserContent;
use kiana_config::models::registry::ModelRegistry;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_ext_api::events::{
    BeforeAgentStartEvent, BeforeAgentStartEventResult, ExtensionEvent, ExtensionEventResult,
    ExtensionHandler,
};
use kiana_ext_api::system_prompt::BuildSystemPromptOptions;
use kiana_ext_api::types::{CustomMessagePayload, Extension};
use kiana_extensions::loader;
use kiana_extensions::runner::{
    BeforeAgentStartCombinedResult, BeforeAgentStartTrigger, ExtensionRunner, context, dispatch,
};
use kiana_session_core::session_manager::SessionManager;
use tokio::task::LocalSet;

#[path = "fixtures/extensions/support.rs"]
mod support;

const JS_HANDLERS: &str = r#"
export default function(kiana) {
  kiana.on("before_agent_start", () => ({
    systemPromptSections: { mcp_servers: "A" },
    message: { customType: "js-note", content: "first", display: false },
    systemPrompt: "first prompt",
  }));
  kiana.on("before_agent_start", (event, ctx) => {
    if (event.systemPromptOptions.sections.mcp_servers !== "A" ||
        event.systemPrompt !== "first prompt" ||
        ctx.getSystemPrompt() !== "first prompt") {
      throw new Error("Second handler did not see the first handler's changes");
    }
    return { systemPromptSections: { mcp_servers: "B", extra: "E" } };
  });
  kiana.on("before_agent_start", (event) => {
    if (event.systemPromptOptions.sections.mcp_servers !== "B") {
      throw new Error("Third handler did not see the replacement section");
    }
    return { systemPromptSections: { mcp_servers: null } };
  });
}
"#;

async fn emit_sections(native: Option<Extension>) -> BeforeAgentStartCombinedResult {
    let harness = support::LoaderHarness::new();
    context::install(&harness.engine).expect("install context");
    dispatch::install(Rc::clone(&harness.engine)).expect("install dispatch");
    let root = support::temp_root();
    let cwd = root.path().to_string_lossy().into_owned();
    let path = support::write_file(root.path(), "sections.ts", JS_HANDLERS);
    let loaded =
        loader::load_extensions(&[path.to_string_lossy().into_owned()], &cwd, None, None).await;
    assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
    let session = SessionManager::in_memory(&cwd, None, None).expect("create in-memory session");
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions::default())
        .await
        .expect("create model runtime");
    let mut extensions = loaded.extensions;
    extensions.extend(native);
    let runner = ExtensionRunner::new(
        extensions,
        loaded.runtime,
        root.path().to_path_buf(),
        Arc::new(session),
        Arc::new(ModelRegistry::new(Arc::new(runtime))),
    );
    let errors = Arc::new(Mutex::new(Vec::new()));
    let collected = Arc::clone(&errors);
    let _ = runner.on_error(Arc::new(move |error| collected.lock().unwrap().push(error)));
    let result = runner
        .emit_before_agent_start(
            BeforeAgentStartTrigger::User {
                prompt: "hello".to_owned(),
                images: None,
            },
            BuildSystemPromptOptions {
                cwd,
                sections: Some(IndexMap::from([("gone".to_owned(), "initial".to_owned())])),
                ..Default::default()
            },
        )
        .await
        .expect("deserialize merged options as NormalizedBuildSystemPromptOptions");
    let errors = errors.lock().unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    result
}

#[tokio::test(flavor = "current_thread")]
async fn js_handlers_insert_replace_and_delete_sections_in_order() {
    let result = LocalSet::new().run_until(emit_sections(None)).await;
    let options = result.system_prompt_options;
    assert_eq!(options.sections.len(), 2);
    assert_eq!(options.sections["extra"], "E");
    assert_eq!(options.sections["gone"], "initial");
    assert!(!options.sections.contains_key("mcp_servers"));
    assert_eq!(options.force_system_prompt.as_deref(), Some("first prompt"));
    assert_eq!(
        result.messages,
        [CustomMessagePayload {
            custom_type: "js-note".to_owned(),
            content: UserContent::Text("first".to_owned()),
            display: false,
            details: None,
        }]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn native_handler_inserts_and_deletes_sections_after_js_handlers() {
    let mut native = loader::create_extension("<inline:sections>", "<inline:sections>");
    native.handlers.insert(
        "before_agent_start".to_owned(),
        vec![ExtensionHandler::Standard(Arc::new(|event, ctx| {
            Box::pin(async move {
                let ExtensionEvent::BeforeAgentStart(BeforeAgentStartEvent::User(event)) = event
                else {
                    return Err(
                        std::io::Error::other("expected before_agent_start user event").into(),
                    );
                };
                if event
                    .system_prompt_options
                    .sections
                    .contains_key("mcp_servers")
                    || event
                        .system_prompt_options
                        .sections
                        .get("gone")
                        .map(String::as_str)
                        != Some("initial")
                    || event.system_prompt != "first prompt"
                    || ctx.get_system_prompt() != "first prompt"
                {
                    return Err(
                        std::io::Error::other("native handler did not see the JS changes").into(),
                    );
                }
                Ok(Some(ExtensionEventResult::BeforeAgentStart(
                    BeforeAgentStartEventResult {
                        system_prompt_sections: Some(IndexMap::from([
                            ("mcp_servers".to_owned(), Some("N".to_owned())),
                            ("gone".to_owned(), None),
                        ])),
                        message: Some(CustomMessagePayload {
                            custom_type: "native-note".to_owned(),
                            content: UserContent::Text("last".to_owned()),
                            display: true,
                            details: None,
                        }),
                        system_prompt: Some("last prompt".to_owned()),
                    },
                )))
            })
        }))],
    );

    let result = LocalSet::new().run_until(emit_sections(Some(native))).await;
    let options = result.system_prompt_options;
    let snapshot = serde_json::json!({
        "sections": options.sections,
        "forceSystemPrompt": options.force_system_prompt,
        "messages": result.messages,
    });
    insta::assert_snapshot!(
        "before_agent_start_sections",
        kiana_json::stringify_pretty(&snapshot, 2)
    );
}
