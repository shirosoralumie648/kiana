/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

#[path = "fixtures/model_runtime/mod.rs"]
mod model_runtime;

mod auth_guidance;
mod auth_keyring;
mod auth_lock;
mod auth_storage;
mod auth_storage_keyring;
mod cache_warmer;
mod client_identity;
mod cloud_sync_config;
mod gateway_model_catalog;
mod model_catalog_protocol;
mod model_catalog_refresh;
mod model_config;
mod model_overlays;
mod model_registry;
mod model_resolver;
mod model_runtime_auth_options;
mod model_runtime_classifiers;
mod model_runtime_cloudflare_compat;
mod model_runtime_credential_sync;
mod model_runtime_images;
mod model_runtime_modify_models_compat;
mod models_store;
mod provider_composer;
mod radius;
mod regression_7027_credential_refresh_hang;
mod regression_7572_provider_retry_settings_merge;
mod remote_catalog_provider;
mod resolve_config_value;
mod runtime_credentials;
mod virtual_models_adapter;
mod virtual_models_runtime;
