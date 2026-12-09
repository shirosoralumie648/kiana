use std::rc::Rc;

use kiana_ai::types::JsonValue;
use kiana_ext_api::ExtensionCapability;
use kiana_ext_api::types::ProviderRegistration;
use rquickjs::{Ctx, Exception, Function, Object, Value};

use crate::engine::EngineResult;

use super::api_entry::ApiEntry;
use super::host_object::throw_message;
use super::js_values::{json_value, value_to_json};
use super::{native_provider_from_js, provider_config_from_js, virtual_model_from_js};

pub(super) fn install_provider_registration<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerProvider",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      provider_or_name: Value<'js>,
                      config: Value<'js>|
                      -> EngineResult<()> {
                    entry
                        .check_capability(ExtensionCapability::ProviderRegister)
                        .map_err(|message| Exception::throw_message(&ctx, &message))?;
                    match provider_or_name.as_string() {
                        Some(name) => {
                            let name = name.to_string()?;
                            if config.is_undefined() || config.is_null() {
                                return throw_message(
                                    &ctx,
                                    "Provider config is required when registering by name",
                                );
                            }
                            let (config, models_error) = provider_config_from_js(&ctx, config)?;
                            if let Some(message) = models_error {
                                // TS 的校验在 `bindCore` 冲刷时抛错：provider 不注册，扩展保持
                                // 已加载。这里记下错误供 `bindCore` 上报（见
                                // `runtime_provider_config_errors`）。
                                if let Err(message) =
                                    entry.defer_provider_config_error(&name, message)
                                {
                                    return throw_message(&ctx, message);
                                }
                                return Ok(());
                            }
                            if let Err(message) =
                                entry.register_provider_checked(ProviderRegistration::Config {
                                    name,
                                    config,
                                })
                            {
                                return throw_message(&ctx, message);
                            }
                        }
                        None => {
                            // TS：`applyRuntimeChange(() => runtime.registerNativeProvider(provider, extension.path))`。
                            // 原生对象物化成 `Arc<dyn Provider>`（见 [`JsNativeProvider`]）。
                            let provider = native_provider_from_js(&ctx, provider_or_name)?;
                            if let Err(message) = entry
                                .register_provider_checked(ProviderRegistration::Native(provider))
                            {
                                return throw_message(&ctx, message);
                            }
                        }
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "unregisterProvider",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: String| -> EngineResult<()> {
                    match entry.unregister_provider_checked(&name) {
                        Ok(()) => Ok(()),
                        Err(message) => throw_message(&ctx, message),
                    }
                },
            )?,
        )?;
    }
    Ok(())
}

pub(super) fn install_mcp_registration<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerMcpServer",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: String, config: Value<'js>| -> EngineResult<()> {
                    let config = value_to_json(&ctx, config)?;
                    if let Err(message) = entry.register_mcp_server_raw(&name, &config) {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "unregisterMcpServer",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: String| -> EngineResult<()> {
                    match entry.unregister_mcp_server_checked(&name) {
                        Ok(()) => Ok(()),
                        Err(message) => throw_message(&ctx, message),
                    }
                },
            )?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "getMcpServers",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>| -> EngineResult<Value<'js>> {
                    match entry.get_mcp_servers_checked() {
                        Ok(servers) => {
                            let json = serde_json::to_value(servers).unwrap_or(JsonValue::Null);
                            json_value(&ctx, &json)
                        }
                        Err(message) => throw_message(&ctx, message),
                    }
                },
            )?,
        )?;
    }
    Ok(())
}

pub(super) fn install_virtual_model_registration<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerVirtualModel",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, model: Value<'js>| -> EngineResult<()> {
                    let model = virtual_model_from_js(&ctx, model)?;
                    if let Err(message) = entry.register_virtual_model_checked(model) {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "unregisterVirtualModel",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, provider: String, id: String| -> EngineResult<()> {
                    match entry.unregister_virtual_model_checked(&provider, &id) {
                        Ok(()) => Ok(()),
                        Err(message) => throw_message(&ctx, message),
                    }
                },
            )?,
        )?;
    }
    Ok(())
}
