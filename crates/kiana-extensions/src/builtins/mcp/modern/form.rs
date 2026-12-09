use kiana_ext_api::ui::{ExtensionUIDialogOptions, ExtensionUiContext, NotifyKind};
use kiana_mcp::protocol_types::{
    ElicitationAction, ElicitationCreateResult, ElicitationEnumOption, ElicitationMultiSelectItems,
    ElicitationProperty, FormElicitationParams,
};
use serde_json::{Map, Value};

use super::display_text;

pub(super) async fn elicit(
    ui: &dyn ExtensionUiContext,
    server: &str,
    form: FormElicitationParams,
    opts: ExtensionUIDialogOptions,
) -> ElicitationCreateResult {
    let title = format!("MCP form · {server}");
    let message = display_text(&form.message, 600);
    let question = format!("{message}\nShare your form answers with {server}?");
    if !ui.confirm(&title, &question, Some(opts.clone())).await {
        return ElicitationCreateResult::new(ElicitationAction::Decline, None);
    }

    let schema = form.requested_schema;
    let mut answers = Map::new();
    for (name, property) in &schema.properties {
        let label = field_label(server, name, property);
        if !schema.required.contains(name) {
            let options = ["Enter a value".to_owned(), "Skip field".to_owned()];
            match ui.select(&label, &options, Some(opts.clone())).await {
                Some(choice) if choice == options[1] => continue,
                Some(choice) if choice == options[0] => {}
                _ => return ElicitationCreateResult::new(ElicitationAction::Cancel, None),
            }
        }
        let Some(value) = field_value(ui, &label, property, &opts).await else {
            return ElicitationCreateResult::new(ElicitationAction::Cancel, None);
        };
        answers.insert(name.clone(), value);
    }
    ElicitationCreateResult::new(ElicitationAction::Accept, Some(answers))
}

fn field_label(server: &str, name: &str, property: &ElicitationProperty) -> String {
    let text = match property {
        ElicitationProperty::String { text, .. }
        | ElicitationProperty::Boolean { text, .. }
        | ElicitationProperty::Array { text, .. } => text,
        ElicitationProperty::Number(bounds) | ElicitationProperty::Integer(bounds) => &bounds.text,
    };
    let name = display_text(name, 100);
    let title = text.title.as_deref().map(|title| display_text(title, 100));
    let description = text
        .description
        .as_deref()
        .map(|description| display_text(description, 160));
    let label = title.map_or(name.clone(), |title| format!("{title} ({name})"));
    let label = description.map_or_else(
        || label.clone(),
        |description| format!("{label} · {description}"),
    );
    format!("{server} · {label}")
}

async fn field_value(
    ui: &dyn ExtensionUiContext,
    title: &str,
    property: &ElicitationProperty,
    opts: &ExtensionUIDialogOptions,
) -> Option<Value> {
    loop {
        let value = match property {
            ElicitationProperty::String {
                choices: Some(choices),
                ..
            } => {
                let choices = plain_choices(choices);
                choose_one(ui, title, &choices, opts).await?.into()
            }
            ElicitationProperty::String {
                one_of: Some(choices),
                ..
            } => choose_one(ui, title, choices, opts).await?.into(),
            ElicitationProperty::String { .. } => {
                ui.input(title, None, Some(opts.clone())).await?.into()
            }
            ElicitationProperty::Boolean { .. } => {
                let options = ["True".to_owned(), "False".to_owned()];
                let selected = ui.select(title, &options, Some(opts.clone())).await?;
                Value::Bool(options.iter().position(|option| *option == selected)? == 0)
            }
            ElicitationProperty::Number(_) | ElicitationProperty::Integer(_) => {
                let text = ui
                    .input(title, Some("Enter a number"), Some(opts.clone()))
                    .await?;
                kiana_json::parse_native(text.trim()).unwrap_or(Value::Null)
            }
            ElicitationProperty::Array {
                items,
                min_items,
                max_items,
                ..
            } => {
                let choices = match items {
                    ElicitationMultiSelectItems::Plain { choices, .. } => plain_choices(choices),
                    ElicitationMultiSelectItems::Titled { choices } => choices.clone(),
                };
                Value::Array(choose_many(ui, title, choices, *min_items, *max_items, opts).await?)
            }
        };
        if property.matches(&value) {
            return Some(value);
        }
        ui.notify(
            "Value does not match the MCP form field. Try again.",
            Some(NotifyKind::Warning),
        );
    }
}

fn plain_choices(values: &[String]) -> Vec<ElicitationEnumOption> {
    values
        .iter()
        .map(|value| ElicitationEnumOption {
            title: value.clone(),
            value: value.clone(),
        })
        .collect()
}

fn choice_labels(choices: &[ElicitationEnumOption]) -> Vec<String> {
    choices
        .iter()
        .enumerate()
        .map(|(index, choice)| {
            let title = display_text(&choice.title, 120);
            format!("{}. {title}", index + 1)
        })
        .collect()
}

async fn choose_one(
    ui: &dyn ExtensionUiContext,
    title: &str,
    choices: &[ElicitationEnumOption],
    opts: &ExtensionUIDialogOptions,
) -> Option<String> {
    let labels = choice_labels(choices);
    let selected = ui.select(title, &labels, Some(opts.clone())).await?;
    let index = labels.iter().position(|label| label == &selected)?;
    Some(choices[index].value.clone())
}

async fn choose_many(
    ui: &dyn ExtensionUiContext,
    title: &str,
    mut remaining: Vec<ElicitationEnumOption>,
    min_items: Option<usize>,
    max_items: Option<usize>,
    opts: &ExtensionUIDialogOptions,
) -> Option<Vec<Value>> {
    let mut values = Vec::new();
    loop {
        if remaining.is_empty() || max_items == Some(values.len()) {
            return (values.len() >= min_items.unwrap_or_default()).then_some(values);
        }
        let mut labels = choice_labels(&remaining);
        if values.len() >= min_items.unwrap_or_default() {
            labels.push("Done".into());
        }
        let prompt = format!("{title} · {} selected", values.len());
        let selected = ui.select(&prompt, &labels, Some(opts.clone())).await?;
        if selected == "Done" {
            return labels.contains(&selected).then_some(values);
        }
        let index = labels.iter().position(|label| label == &selected)?;
        let value = remaining.remove(index).value;
        remaining.retain(|choice| choice.value != value);
        values.push(Value::String(value));
    }
}
