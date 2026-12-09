use crate::remote::env::WatchMode;
use serde_json::{Value, json};

use crate::remote::connection::Json;

use super::WatcherState;

pub(super) fn watch_body(state: &WatcherState) -> Json {
    let targets = state.targets.iter().map(|target| {
        let exclude = target.exclude.as_ref();
        json!({
            "path": target.path,
            "recursive": target.recursive == Some(true),
            "exclude": {
                "hidden": exclude.and_then(|exclude| exclude.hidden) == Some(true),
                "names": exclude.and_then(|exclude| exclude.names.as_deref()).unwrap_or_default(),
            }
        })
    }).collect();
    let mut body = Json::from_iter([("targets".to_owned(), Value::Array(targets))]);
    if let Some(mode) = state.options.mode {
        let mode = match mode {
            WatchMode::Native => "native",
            WatchMode::Polling => "polling",
        };
        body.insert("mode".to_owned(), Value::from(mode));
    }
    if let Some(interval) = state.options.poll_interval_ms {
        body.insert(
            "pollIntervalMs".to_owned(),
            crate::remote::js_number(interval),
        );
    }
    if let Some(max_directories) = state.options.max_directories {
        body.insert("maxDirectories".to_owned(), Value::from(max_directories));
    }
    body
}
