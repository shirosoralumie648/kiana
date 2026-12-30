//! `extensions/index.ts`：`builtInExtensions` 的顺序、名字与标志位，
//! 以及五个工厂都能用假的 `ExtensionApi` 调用。

// 假 `ExtensionApi` 是单线程的（`ExtensionApi` 本身 `!Send`），`Arc` 只用于工厂签名。
#![allow(clippy::arc_with_non_send_sync)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kiana_config::models::registry::ModelRegistry;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_core::event_bus::create_event_bus;
use kiana_ext_api::events::{
    ExtensionEvent, SessionEvent, SessionShutdownEvent, SessionShutdownEventType,
    SessionShutdownReason,
};
use kiana_ext_api::types::{ExtensionApi, ExtensionFactory, InlineExtension};
use kiana_extensions::Generation;
use kiana_extensions::builtins::builtin_extensions;
use kiana_extensions::loader::{create_extension_runtime, load_extension_from_factory};
use kiana_extensions::runner::ExtensionRunner;
use kiana_session_core::session_manager::SessionManager;

use crate::mcp_extension_support;

use mcp_extension_support::FakeExtensionApi;

#[test]
#[allow(clippy::arc_with_non_send_sync)] // 假 ExtensionApi 故意是单线程的（ExtensionApi 本身 !Send）。
fn registry_orders_mcp_before_the_codemode_catalog_hook() {
    let extensions = builtin_extensions();
    assert_eq!(extensions.len(), 5);
    let expected: [(&str, Option<bool>, Option<bool>); 5] = [
        ("llama.cpp", None, Some(true)),
        ("mcp", Some(true), Some(true)),
        ("codemode", Some(true), Some(true)),
        ("tool-search", Some(true), Some(true)),
        ("xlsx-form", Some(true), Some(true)),
    ];
    for (extension, (name, replaceable, builtin)) in extensions.iter().zip(expected) {
        let InlineExtension::Named {
            name: actual_name,
            hidden,
            replaceable: actual_replaceable,
            builtin: actual_builtin,
            ..
        } = extension
        else {
            panic!("extensions/index.ts must use named inline extensions");
        };
        assert_eq!(actual_name, name);
        assert_eq!(*hidden, None);
        assert_eq!(*actual_replaceable, replaceable);
        assert_eq!(*actual_builtin, builtin);
    }
}

#[test]
fn every_factory_can_be_invoked_with_a_fake_extension_api() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let local = tokio::task::LocalSet::new();
    runtime.block_on(local.run_until(async {
        for extension in builtin_extensions() {
            let InlineExtension::Named { name, factory, .. } = extension else {
                panic!("named extension");
            };
            let api = Arc::new(FakeExtensionApi::new());
            factory(api.clone() as Arc<dyn ExtensionApi>).await;
            match name.as_str() {
                "llama.cpp" => {
                    assert!(api.command_names().iter().any(|command| command == "llama"));
                    assert_eq!(*api.providers.borrow(), 1);
                }
                "codemode" => {
                    assert!(api.tool_names().iter().any(|tool| tool == "codemode"));
                }
                "tool-search" => {
                    assert!(api.tool_names().iter().any(|tool| tool == "tool_search"));
                }
                "xlsx-form" => {
                    assert!(api.tool_names().iter().any(|tool| tool == "xlsx_form"));
                }
                "mcp" => {
                    assert!(api.command_names().iter().any(|command| command == "mcp"));
                    #[cfg(feature = "tui")]
                    assert!(!api.tool_renderers.borrow().is_empty());
                }
                other => panic!("unexpected builtin extension {other}"),
            }
        }
    }));
}

#[tokio::test(flavor = "current_thread")]
async fn builtin_bridges_release_the_api_after_each_session_teardown() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let cwd = dir.path().to_str().unwrap();
            let models = ModelRuntime::create(CreateModelRuntimeOptions {
                auth_path: Some(dir.path().join("auth.json").to_str().unwrap().to_owned()),
                models_path: ModelsPathOption::Disabled,
                refresh_on_create: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
            let models = Arc::new(ModelRegistry::new(Arc::new(models)));

            for stage in 0..3 {
                let runtime = create_extension_runtime();
                let observed = Rc::new(RefCell::new(Vec::new()));
                let mut extensions = Vec::new();
                for builtin in builtin_extensions() {
                    let InlineExtension::Named { name, factory, .. } = builtin else {
                        panic!("expected named builtin");
                    };
                    if name == "llama.cpp" {
                        continue;
                    }
                    let probe = observed.clone();
                    let factory: ExtensionFactory = Arc::new(move |api| {
                        probe.borrow_mut().push(Arc::downgrade(&api));
                        factory(api)
                    });
                    extensions.push(
                        load_extension_from_factory(
                            factory,
                            cwd,
                            create_event_bus(),
                            runtime.clone(),
                            Some(&name),
                        )
                        .await
                        .unwrap(),
                    );
                }
                let runner = ExtensionRunner::new(
                    extensions.clone(),
                    runtime,
                    dir.path().to_owned(),
                    Arc::new(SessionManager::in_memory(cwd, None, None).unwrap()),
                    models.clone(),
                );
                let apis = observed.take();
                assert_eq!(apis.len(), 4);
                assert!(apis.iter().all(|api| api.strong_count() > 0));

                match stage {
                    0 => {
                        runner
                            .emit(ExtensionEvent::Session(SessionEvent::Shutdown(
                                SessionShutdownEvent {
                                    event_type: SessionShutdownEventType::SessionShutdown,
                                    reason: SessionShutdownReason::Quit,
                                    target_session_file: None,
                                },
                            )))
                            .await
                            .unwrap();
                        wait_until_released(&apis).await;
                    }
                    1 => {
                        runner.invalidate(None);
                        wait_until_released(&apis).await;
                    }
                    _ => {
                        drop(runner);
                        wait_until_released(&apis).await;
                    }
                }
                // Tool definitions and event handlers can outlive their session.
                assert_eq!(extensions.len(), 4);
            }
        })
        .await;
}

async fn wait_until_released(apis: &[std::sync::Weak<dyn ExtensionApi>]) {
    tokio::time::timeout(Duration::from_secs(1), async {
        while apis.iter().any(|api| api.strong_count() > 0) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("all builtin APIs are dropped");
}
