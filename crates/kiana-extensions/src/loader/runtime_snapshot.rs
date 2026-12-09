use std::sync::Arc;

use kiana_agent_core::ThinkingLevel;
use kiana_ai::types::{JsonValue, Model, UserContent};
use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::types::{
    ExtensionActions, ExtensionRuntime, ExtensionRuntimeState, PendingNativeProviderRegistration,
    PendingProviderRegistration, PendingVirtualModelRegistration, ProviderConfig,
    SendMessageOptions,
};
use kiana_session_core::virtual_models::VirtualModelDefinition;

use super::loader_messages::{
    LOADING_DEFAULT_CWD, NOT_INITIALIZED_MESSAGE, SET_MODEL_NOT_INITIALIZED_MESSAGE, lock,
};
use super::runtime_state::{
    RuntimeShared, register_shared, runtime_actions, runtime_create_context, runtime_refresh_tools,
};

/// 用共享状态构造一个 `ExtensionRuntime` 快照（闭包全部指向 `shared`）。
pub(super) fn build_runtime(shared: &Arc<RuntimeShared>) -> Arc<ExtensionRuntime> {
    // 每个动作闭包都捕获 `shared`、调用时才查当前动作，因此 `bind_runtime_actions` 之后
    // 同一个句柄立即看到新行为。provider / 虚拟模型的动作额外优先查 `provider_actions`
    // （绑定后立即生效；未绑定时把参数推进 pending 队列，等 bindCore 冲刷）。
    let ExtensionRuntimeState {
        flag_values,
        pending_provider_registrations,
        pending_native_provider_registrations,
        pending_virtual_model_registrations,
        create_context,
        assert_active,
        invalidate,
        track_event_bus_subscription,
        register_provider,
        register_native_provider,
        unregister_provider,
        mcp_servers,
        register_virtual_model,
        unregister_virtual_model,
    } = runtime_state(shared);
    let ExtensionActions {
        send_message,
        send_user_message,
        append_entry,
        set_session_name,
        get_session_name,
        set_label,
        get_active_tools,
        get_all_tools,
        get_settings,
        set_active_tools,
        refresh_tools,
        get_commands,
        set_model,
        get_thinking_level,
        set_thinking_level,
    } = runtime_action_callbacks(shared);
    let runtime = Arc::new(ExtensionRuntime {
        flag_values,
        pending_provider_registrations,
        pending_native_provider_registrations,
        pending_virtual_model_registrations,
        create_context,
        assert_active,
        invalidate,
        track_event_bus_subscription,
        register_provider,
        register_native_provider,
        unregister_provider,
        mcp_servers,
        register_virtual_model,
        unregister_virtual_model,
        send_message,
        send_user_message,
        append_entry,
        set_session_name,
        get_session_name,
        set_label,
        get_active_tools,
        get_all_tools,
        get_settings,
        set_active_tools,
        refresh_tools,
        get_commands,
        set_model,
        get_thinking_level,
        set_thinking_level,
    });
    register_shared(&runtime, shared);
    runtime
}

fn runtime_state(shared: &Arc<RuntimeShared>) -> ExtensionRuntimeState {
    ExtensionRuntimeState {
        flag_values: shared.flag_values(),
        pending_provider_registrations: shared.pending_provider_registrations(),
        pending_native_provider_registrations: shared.pending_native_provider_registrations(),
        pending_virtual_model_registrations: shared.pending_virtual_model_registrations(),
        create_context: {
            let shared = Arc::clone(shared);
            Arc::new(move || match runtime_create_context(&shared) {
                Some(context) => context,
                None => panic!("{NOT_INITIALIZED_MESSAGE}"),
            })
        },
        assert_active: {
            let shared = Arc::clone(shared);
            Arc::new(move || shared.assert_active())
        },
        invalidate: {
            let shared = Arc::clone(shared);
            Arc::new(move |message: Option<String>| shared.invalidate(message))
        },
        track_event_bus_subscription: {
            let shared = Arc::clone(shared);
            Arc::new(move |unsubscribe: Unsubscribe| {
                RuntimeShared::track_event_bus_subscription_with(Arc::clone(&shared), unsubscribe)
            })
        },
        register_provider: {
            let shared = Arc::clone(shared);
            Arc::new(
                move |name: String, config: ProviderConfig, extension_path: Option<String>| {
                    let immediate = lock(&shared.provider_actions)
                        .as_ref()
                        .and_then(|actions| actions.register_provider.clone());
                    if let Some(register) = immediate {
                        register(name, config);
                        return;
                    }
                    lock(&shared.pending_provider_registrations).push(
                        PendingProviderRegistration {
                            name,
                            config,
                            extension_path: extension_path
                                .unwrap_or_else(|| LOADING_DEFAULT_CWD.to_string()),
                        },
                    );
                },
            )
        },
        register_native_provider: Arc::new(register_native_provider_callback(Arc::clone(shared))),
        unregister_provider: {
            let shared = Arc::clone(shared);
            Arc::new(move |name: String, _extension_path: Option<String>| {
                let immediate = lock(&shared.provider_actions)
                    .as_ref()
                    .and_then(|actions| actions.unregister_provider.clone());
                if let Some(unregister) = immediate {
                    unregister(name);
                    return;
                }
                lock(&shared.pending_provider_registrations)
                    .retain(|registration| registration.name != name);
                lock(&shared.pending_native_provider_registrations)
                    .retain(|registration| registration.provider.id() != name);
            })
        },
        mcp_servers: shared.mcp_servers.clone(),
        register_virtual_model: {
            let shared = Arc::clone(shared);
            Arc::new(
                move |definition: VirtualModelDefinition, extension_path: Option<String>| {
                    let immediate = lock(&shared.provider_actions)
                        .as_ref()
                        .and_then(|actions| actions.register_virtual_model.clone());
                    if let Some(register) = immediate {
                        register(definition);
                        return;
                    }
                    lock(&shared.pending_virtual_model_registrations).push(
                        PendingVirtualModelRegistration {
                            definition,
                            extension_path: extension_path
                                .unwrap_or_else(|| LOADING_DEFAULT_CWD.to_string()),
                        },
                    );
                },
            )
        },
        unregister_virtual_model: unregister_virtual_model_callback(shared),
    }
}

fn register_native_provider_callback(
    shared: Arc<RuntimeShared>,
) -> impl Fn(Arc<dyn kiana_ai::models::Provider>, Option<String>) + Send + Sync {
    move |provider, extension_path| {
        let immediate = lock(&shared.provider_actions)
            .as_ref()
            .and_then(|actions| actions.register_native_provider.clone());
        if let Some(register) = immediate {
            register(provider);
            return;
        }
        lock(&shared.pending_native_provider_registrations).push(
            PendingNativeProviderRegistration {
                provider,
                extension_path: extension_path.unwrap_or_else(|| LOADING_DEFAULT_CWD.to_string()),
            },
        );
    }
}

fn unregister_virtual_model_callback(
    shared: &Arc<RuntimeShared>,
) -> Arc<dyn Fn(String, String) + Send + Sync> {
    let shared = Arc::clone(shared);
    Arc::new(move |provider: String, id: String| {
        let immediate = lock(&shared.provider_actions)
            .as_ref()
            .and_then(|actions| actions.unregister_virtual_model.clone());
        if let Some(unregister) = immediate {
            unregister(provider, id);
            return;
        }
        lock(&shared.pending_virtual_model_registrations).retain(|registration| {
            registration.definition.provider != provider || registration.definition.id != id
        });
    })
}

fn runtime_action_callbacks(shared: &Arc<RuntimeShared>) -> ExtensionActions {
    ExtensionActions {
        send_message: {
            let shared = Arc::clone(shared);
            Arc::new(move |options: SendMessageOptions| {
                (runtime_actions(&shared).send_message)(options);
            })
        },
        send_user_message: {
            let shared = Arc::clone(shared);
            Arc::new(move |content: UserContent, options| {
                (runtime_actions(&shared).send_user_message)(content, options);
            })
        },
        append_entry: {
            let shared = Arc::clone(shared);
            Arc::new(move |custom_type: String, data: Option<JsonValue>| {
                (runtime_actions(&shared).append_entry)(custom_type, data);
            })
        },
        set_session_name: {
            let shared = Arc::clone(shared);
            Arc::new(move |name: String| {
                (runtime_actions(&shared).set_session_name)(name);
            })
        },
        get_session_name: {
            let shared = Arc::clone(shared);
            Arc::new(move || (runtime_actions(&shared).get_session_name)())
        },
        set_label: {
            let shared = Arc::clone(shared);
            Arc::new(move |entry_id: String, label: Option<String>| {
                (runtime_actions(&shared).set_label)(entry_id, label);
            })
        },
        get_active_tools: {
            let shared = Arc::clone(shared);
            Arc::new(move || (runtime_actions(&shared).get_active_tools)())
        },
        get_all_tools: {
            let shared = Arc::clone(shared);
            Arc::new(move || (runtime_actions(&shared).get_all_tools)())
        },
        get_settings: {
            let shared = Arc::clone(shared);
            Arc::new(move || (runtime_actions(&shared).get_settings)())
        },
        set_active_tools: {
            let shared = Arc::clone(shared);
            Arc::new(move |tool_names: Vec<String>| {
                (runtime_actions(&shared).set_active_tools)(tool_names);
            })
        },
        refresh_tools: {
            let shared = Arc::clone(shared);
            Arc::new(move || runtime_refresh_tools(&shared))
        },
        get_commands: {
            let shared = Arc::clone(shared);
            Arc::new(move || (runtime_actions(&shared).get_commands)())
        },
        set_model: {
            let shared = Arc::clone(shared);
            Arc::new(move |model: Model| {
                if lock(&shared.actions).is_none() {
                    // TS 的 `() => Promise.reject(new Error("Extension runtime not initialized"))`。
                    return Box::pin(async { panic!("{SET_MODEL_NOT_INITIALIZED_MESSAGE}") });
                }
                (runtime_actions(&shared).set_model)(model)
            })
        },
        get_thinking_level: {
            let shared = Arc::clone(shared);
            Arc::new(move || (runtime_actions(&shared).get_thinking_level)())
        },
        set_thinking_level: {
            let shared = Arc::clone(shared);
            Arc::new(move |level: ThinkingLevel| {
                (runtime_actions(&shared).set_thinking_level)(level);
            })
        },
    }
}

/// `createExtensionRuntime()`：动作方法全部是抛错桩的共享 runtime。
///
/// `refreshTools` 是空函数（加载期注册工具合法）；`setModel` 未绑定时返回一个被 poll 后
/// panic 的 future（JS 侧在 `js/api.js` 里直接用
/// `Promise.reject` 表达同一文案）。其它动作方法 panic
/// [`NOT_INITIALIZED_MESSAGE`]（Rust 的 trait 方法没有 `Result`，这是唯一等价形态）。
///
/// TS: `loader.ts#createExtensionRuntime`。
pub fn create_extension_runtime() -> Arc<ExtensionRuntime> {
    build_runtime(&Arc::new(RuntimeShared::new()))
}

/// 建立 runtime 并返回其共享状态句柄（loader 内部使用；也供 runner 的 bindCore 使用）。
pub fn create_extension_runtime_shared() -> (Arc<ExtensionRuntime>, Arc<RuntimeShared>) {
    let shared = Arc::new(RuntimeShared::new());
    let runtime = build_runtime(&shared);
    (runtime, shared)
}
