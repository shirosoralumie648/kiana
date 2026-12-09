use super::*;
use kiana_config::logging::{LogLevel, log};

impl Core {
    pub(super) fn builtin_read_options(
        &self,
        settings: &kiana_config::settings::schema::Settings,
    ) -> ReadToolOptions {
        ReadToolOptions {
            text: settings
                .raw("tools")
                .and_then(|tools| tools.get("read").cloned())
                .map_or_else(Default::default, |read| {
                    kiana_tools::read::ReadTextSettings::from_json(&read, |message| {
                        log(LogLevel::Warn, "kiana::read", &message);
                    })
                }),
            auto_resize_images: self.settings_manager.get_image_auto_resize(),
            read_state: Some(Arc::clone(&self.read_state)),
            ..Default::default()
        }
    }
}
