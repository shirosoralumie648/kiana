use indexmap::IndexMap;
use kiana_core::source_info::{SyntheticSourceInfoOptions, create_synthetic_source_info};
use kiana_ext_api::types::{Extension, ExtensionFlag, RegisteredCommand};

pub(super) fn extension(
    path: &str,
    replaceable: bool,
    commands: &[&str],
    flags: &[&str],
) -> Extension {
    let source_info = create_synthetic_source_info(
        path,
        SyntheticSourceInfoOptions {
            source: "test".to_string(),
            ..Default::default()
        },
    );
    let mut command_map = IndexMap::new();
    for name in commands {
        command_map.insert(
            (*name).to_string(),
            RegisteredCommand {
                name: (*name).to_string(),
                source_info: source_info.clone(),
                description: Some(format!("{name} description")),
                #[cfg(feature = "tui")]
                get_argument_completions: None,
                handler: std::sync::Arc::new(|_, _| Box::pin(async {})),
            },
        );
    }
    let mut flag_map = IndexMap::new();
    for name in flags {
        flag_map.insert((*name).to_string(), ExtensionFlag::default());
    }
    Extension {
        path: path.to_string(),
        resolved_path: path.to_string(),
        hidden: None,
        replaceable: Some(replaceable),
        source_info,
        handlers: IndexMap::new(),
        tools: IndexMap::new(),
        #[cfg(feature = "tui")]
        message_renderers: IndexMap::new(),
        #[cfg(feature = "tui")]
        tool_renderers: None,
        markdown_transformer: None,
        #[cfg(feature = "tui")]
        entry_renderers: None,
        commands: command_map,
        flags: flag_map,
        shortcuts: IndexMap::new(),
    }
}
