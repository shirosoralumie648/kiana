use std::cell::RefCell;
use std::rc::Rc;

use indexmap::IndexMap;
use kiana_ai::models::get_supported_thinking_levels;
use kiana_ai::{Model, ModelThinkingLevel};
use kiana_tui::components::settings_list::{SettingsDoneCallback, SubmenuFactory};
use kiana_tui::ui_kit::key_display_text;
use kiana_tui::{Component, SelectItem, SelectListLayoutOptions, SettingItem};

use super::values::muted;
use super::{SettingsCallbacks, SettingsConfig};
use crate::components::settings_submenu::{
    StepText, SteppedSubmenu, SteppedSubmenuOptions, SteppedSubmenuStep,
};
use crate::render_core::i18n::Translator;

const CLEAR_OVERRIDE: &str = "__clear__";

struct ModelEffort {
    models: IndexMap<String, Model>,
    levels: RefCell<IndexMap<String, ModelThinkingLevel>>,
    current: Option<String>,
    default: String,
    default_level: ModelThinkingLevel,
    translator: Translator,
}

impl ModelEffort {
    fn summary(&self) -> String {
        let count = self.levels.borrow().len();
        if count == 0 {
            self.translator.t("settings.value.none", &[])
        } else {
            self.translator.t(
                "settings.model.configured",
                &[("count", &count.to_string())],
            )
        }
    }

    fn model_items(&self) -> Vec<SelectItem> {
        let mut models: Vec<_> = self.models.iter().collect();
        models.sort_by(|(left_key, left), (right_key, right)| {
            let priority = |key: &String| match key {
                key if Some(key) == self.current.as_ref() => 0,
                key if key == &self.default => 1,
                _ => 2,
            };
            priority(left_key).cmp(&priority(right_key)).then_with(|| {
                kiana_tui::autocomplete::locale_compare(&left.provider, &right.provider)
            })
        });
        let mut items: Vec<_> = models
            .into_iter()
            .map(|(key, model)| SelectItem {
                value: key.clone(),
                label: format!("{} {}", model.id, muted(&format!("[{}]", model.provider))),
                description: self
                    .levels
                    .borrow()
                    .get(key)
                    .map(|level| self.level_label(*level)),
            })
            .collect();
        if items.is_empty() {
            items.push(
                SelectItem::with_label("__none__", self.translator.t("settings.model.none", &[]))
                    .with_description(self.translator.t("settings.model.login", &[])),
            );
        }
        items
    }

    fn level_items(&self, key: &str) -> Vec<SelectItem> {
        let Some(model) = self.models.get(key) else {
            return Vec::new();
        };
        let levels = if model.reasoning == Some(true) {
            get_supported_thinking_levels(model)
        } else {
            vec![ModelThinkingLevel::Off]
        };
        let configured = self.levels.borrow().get(key).copied();
        let mut options: Vec<_> = levels
            .into_iter()
            .map(|level| {
                let name = level_name(level);
                let mark = if Some(level) == configured {
                    "✓ "
                } else {
                    "  "
                };
                SelectItem::with_label(name, format!("{mark}{}", self.level_label(level)))
                    .with_description(
                        self.translator
                            .t(&format!("settings.model.level_description.{name}"), &[]),
                    )
            })
            .collect();
        if configured.is_some() {
            options.push(
                SelectItem::with_label(
                    CLEAR_OVERRIDE,
                    self.translator.t("settings.model.clear_level", &[]),
                )
                .with_description(self.translator.t(
                    "settings.model.revert_level",
                    &[("level", &self.level_label(self.default_level))],
                )),
            );
        }
        options
    }

    fn level_label(&self, level: ModelThinkingLevel) -> String {
        self.translator
            .t(&format!("settings.model.level.{}", level_name(level)), &[])
    }

    fn model_step(self: &Rc<Self>) -> SteppedSubmenuStep {
        let data = Rc::clone(self);
        let selection = Rc::clone(self);
        let tr = &self.translator;
        SteppedSubmenuStep::new(
            "model",
            tr.t("settings.model.title", &[]),
            tr.t("settings.model.select", &[]),
            Rc::new(move |_| data.model_items()),
        )
        .with_preselect(Rc::new(move |_| {
            selection.current.clone().or_else(|| {
                selection
                    .models
                    .contains_key(&selection.default)
                    .then(|| selection.default.clone())
            })
        }))
        .with_searchable(true)
        .with_layout(SelectListLayoutOptions {
            min_primary_column_width: Some(12.0),
            max_primary_column_width: Some(46.0),
            truncate_primary: None,
        })
    }

    fn level_step(self: &Rc<Self>) -> SteppedSubmenuStep {
        let data = Rc::clone(self);
        let title = Rc::clone(self);
        let selection = Rc::clone(self);
        SteppedSubmenuStep::new(
            "level",
            StepText::Dynamic(Rc::new(move |selections| {
                let key = selected_model(selections);
                let name = title.models.get(key).map_or_else(
                    || key.to_owned(),
                    |model| format!("{} [{}]", model.id, model.provider),
                );
                title
                    .translator
                    .t("settings.model.level_title", &[("model", &name)])
            })),
            self.translator.t("settings.model.select_level", &[]),
            Rc::new(move |selections| data.level_items(selected_model(selections))),
        )
        .with_preselect(Rc::new(move |selections| {
            selection
                .levels
                .borrow()
                .get(selected_model(selections))
                .map(|level| level_name(*level).to_owned())
        }))
    }

    fn update(&self, callbacks: &SettingsCallbacks, selections: &IndexMap<String, String>) {
        let key = selected_model(selections);
        let Some(model) = self.models.get(key) else {
            return;
        };
        let Some(value) = selections.get("level") else {
            return;
        };
        if value == CLEAR_OVERRIDE {
            (callbacks.on_model_thinking_level_remove)(&model.provider, &model.id);
            self.levels.borrow_mut().shift_remove(key);
        } else if let Some(level) = kiana_ai::models::thinking::EXTENDED_THINKING_LEVELS
            .iter()
            .copied()
            .find(|level| level_name(*level) == value)
        {
            (callbacks.on_model_thinking_level_change)(&model.provider, &model.id, level);
            self.levels.borrow_mut().insert(key.to_owned(), level);
        }
    }

    fn open(
        self: &Rc<Self>,
        callbacks: Rc<SettingsCallbacks>,
        done: SettingsDoneCallback,
    ) -> Box<dyn Component> {
        let data = Rc::clone(self);
        let summary = Rc::clone(self);
        let done = RefCell::new(done);
        Box::new(SteppedSubmenu::new(
            vec![self.model_step(), self.level_step()],
            Rc::new(move |selections| data.update(&callbacks, selections)),
            Rc::new(move || (done.borrow_mut())(Some(summary.summary()), None)),
            SteppedSubmenuOptions {
                looping: true,
                translator: Some(self.translator.clone()),
                ..Default::default()
            },
        ))
    }
}

pub(super) fn item(
    config: &SettingsConfig,
    callbacks: Rc<SettingsCallbacks>,
    translator: &Translator,
) -> SettingItem {
    let session = Rc::new(ModelEffort {
        models: config
            .available_default_models
            .iter()
            .map(|model| (model_key(model), model.clone()))
            .collect(),
        levels: RefCell::new(config.model_thinking_levels.clone()),
        current: config.current_model.as_ref().map(model_key),
        default: config.default_model.clone(),
        default_level: config.thinking_level,
        translator: translator.clone(),
    });
    let current_value = session.summary();
    let submenu: SubmenuFactory = Rc::new(move |_, done| session.open(Rc::clone(&callbacks), done));
    let cycle_key = key_display_text("app.thinking.cycle");
    SettingItem {
        id: "model-thinking".into(),
        label: translator.t("settings.item.model-thinking.label", &[]),
        description: Some(translator.t(
            "settings.item.model-thinking.description",
            &[("cycle_thinking_key", &cycle_key)],
        )),
        current_value,
        values: None,
        submenu: Some(submenu),
    }
}

fn model_key(model: &Model) -> String {
    format!("{}/{}", model.provider, model.id)
}

fn selected_model(selections: &IndexMap<String, String>) -> &str {
    selections
        .get("model")
        .map(String::as_str)
        .unwrap_or_default()
}

fn level_name(level: ModelThinkingLevel) -> &'static str {
    match level {
        ModelThinkingLevel::Off => "off",
        ModelThinkingLevel::Minimal => "minimal",
        ModelThinkingLevel::Low => "low",
        ModelThinkingLevel::Medium => "medium",
        ModelThinkingLevel::High => "high",
        ModelThinkingLevel::Xhigh => "xhigh",
        ModelThinkingLevel::Max => "max",
    }
}
