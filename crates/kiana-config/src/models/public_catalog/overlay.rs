//! Supplemental metadata is applied only to a model already selected by
//! the provider/configuration pipeline. It never appends a model or alters
//! the transport. The gateway's original declared fields survive caching.
use super::PublicCatalog;
use super::wire::{Row, Snapshot};
use crate::models::config_file::{ModelsJsonModel, ModelsJsonProvider};
use crate::models::remote_catalog::CatalogMetadata;
use kiana_ai::types::{AnyModel, Model, ModelInputModality, ModelType};
use std::{collections::HashMap, sync::Arc};

pub(in crate::models) struct Overlay {
    data: Arc<Snapshot>,
    declared: HashMap<String, CatalogMetadata>,
}

impl PublicCatalog {
    pub(in crate::models) fn overlay(
        &self,
        declared: Option<&HashMap<String, CatalogMetadata>>,
    ) -> Option<Overlay> {
        let data = Arc::clone(&self.state().record.as_ref()?.snapshot);
        Some(Overlay {
            data,
            declared: declared.cloned().unwrap_or_default(),
        })
    }
}

impl Overlay {
    pub(in crate::models) fn apply(
        &self,
        models: &mut [AnyModel],
        config: Option<&ModelsJsonProvider>,
    ) {
        for entry in models {
            if entry.model_type() != ModelType::Chat {
                continue;
            }
            let model = match entry {
                AnyModel::Chat(model) | AnyModel::Remote { model, .. } => model,
                _ => continue,
            };
            let Some(row) = self.data.lookup(&model.provider, &model.id) else {
                continue;
            };
            let definition = config
                .and_then(|c| c.models.as_ref())
                .and_then(|items| items.iter().rev().find(|m| m.id == model.id));
            let declared = self.declared.get(&model.id);
            apply(model, row, declared, definition, config);
        }
    }
}

fn apply(
    model: &mut Model,
    row: &Row,
    declared: Option<&CatalogMetadata>,
    definition: Option<&ModelsJsonModel>,
    config: Option<&ModelsJsonProvider>,
) {
    let manual = |key: &str| {
        [
            definition.and_then(|m| m.compat.as_ref()),
            config.and_then(|c| c.compat.as_ref()),
        ]
        .into_iter()
        .flatten()
        .any(|compat| compat.get(key).is_some())
    };
    let mut effective = declared.cloned().unwrap_or_default();
    if definition.is_some_and(|d| d.context_window.is_some()) {
        effective.context_window = None;
    } else {
        effective.context_window.get_or_insert(row.context_window);
    }
    if definition.is_some_and(|d| d.max_tokens.is_some()) {
        effective.max_tokens = None;
    } else {
        effective.max_tokens.get_or_insert(row.max_tokens);
    }
    if definition.is_some_and(|d| d.reasoning.is_some()) {
        effective.reasoning = None;
    } else {
        effective.reasoning.get_or_insert(row.reasoning);
    }
    if definition.is_some_and(|d| d.input.is_some()) {
        effective.image_input = None;
    } else {
        effective
            .image_input
            .get_or_insert(row.input.contains(&ModelInputModality::Image));
    }
    if manual("thinkingSupportedLevels")
        || definition.is_some_and(|d| d.thinking_level_map.is_some())
    {
        effective.thinking_levels = None;
    } else if effective.thinking_levels.is_none() {
        effective.thinking_levels.clone_from(&row.thinking_levels);
    }
    effective.tools = if manual("supportsTools") {
        None
    } else {
        effective.tools.or(row.tools)
    };
    if definition.is_some_and(|d| d.cost.is_some()) {
        effective.cost = None;
    } else if effective.cost.is_none() {
        let mut base = row.cost.clone();
        // A base-rate update must not silently remove existing tier rules.
        base.tiers.clone_from(&model.cost.tiers);
        effective.cost = Some(base);
    }
    effective.apply(model);
}
