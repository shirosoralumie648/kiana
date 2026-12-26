//! 从会话设置和读取状态注册表构造内置 read 工具的选项。

use super::*;

impl Core {
    pub(super) fn builtin_read_options(
        &self,
        settings: &kiana_config::settings::schema::Settings,
    ) -> ReadToolOptions {
        let configured_pdf = settings
            .tools
            .as_ref()
            .and_then(|tools| tools.read.as_ref())
            .and_then(|read| read.pdf.as_ref());
        let mut pdf = kiana_tools::pdf::PdfReadSettings::default();
        if let Some(configured) = configured_pdf {
            if let Some(max_pages) = configured.max_pages {
                pdf.max_pages = usize::try_from(max_pages).unwrap_or(usize::MAX);
            }
            if let Some(inline_pages) = configured.inline_pages {
                pdf.inline_pages = usize::try_from(inline_pages).unwrap_or(usize::MAX);
            }
        }
        ReadToolOptions {
            pdf,
            text: settings
                .raw("tools")
                .and_then(|tools| tools.get("read").cloned())
                .map_or_else(Default::default, |read| {
                    kiana_tools::read::ReadTextSettings::from_json(&read, |message| {
                        kiana_core::tracing::warn!(target: "kiana::read", "{message}");
                    })
                }),
            auto_resize_images: self.settings_manager.get_image_auto_resize(),
            read_state: Some(Arc::clone(&self.read_state)),
            path_filter: Some(self.builtin_read_path_filter()),
            ..Default::default()
        }
    }
}
