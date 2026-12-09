//! Apply provider-specific fields from model configuration and request options.

use crate::types::{Model, StreamOptions};
use serde_json::{Map, Value};

pub(super) fn fields<'a>(
    model: &'a Model,
    base: &'a StreamOptions,
) -> impl Iterator<Item = (String, Value)> + 'a {
    model
        .sampling_params
        .iter()
        .chain(&base.sampling_params)
        .flat_map(|params| {
            params
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
        })
}

pub(super) fn extend(mut payload: Value, model: &Model, base: &StreamOptions) -> Value {
    if let Some(body) = payload.as_object_mut() {
        body.extend(fields(model, base));
    }
    payload
}

pub(super) async fn google_payload(
    mut params: Value,
    model: &Model,
    base: &StreamOptions,
) -> Value {
    let extensions = fields(model, base).collect::<Map<String, Value>>();
    if !extensions.is_empty() {
        params["config"]["httpOptions"]["extraBody"] = Value::Object(extensions);
    }
    base.apply_on_payload(params.clone(), model)
        .await
        .unwrap_or(params)
}
