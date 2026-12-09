use std::sync::Arc;

use kiana_ext_api::ui::ExtensionUiContext;
#[cfg(feature = "tui")]
use rquickjs::{Ctx, Object, Value};

#[cfg(feature = "tui")]
use crate::engine::EngineResult;

#[cfg(feature = "tui")]
use super::adapter;
use super::bridge::JsUiBridge;

impl JsUiBridge {
    /// 解析 UI 上下文；句柄未知时返回 `None`。
    pub(super) fn ui(&self) -> Option<&Arc<dyn ExtensionUiContext>> {
        self.ui.as_ref()
    }

    /// widget 工厂引用的槽位：`(key, placement)`。placement 归一化成 TS 的两个 Map
    /// （`extensionWidgetsAbove` / `extensionWidgetsBelow`，`interactive-mode.ts:2402-2458`）。
    ///
    /// 未知字符串与缺失值都归到 `aboveEditor`（TS 类型之外的值不做校验）。
    #[cfg(feature = "tui")]
    fn widget_slot(key: &str, placement: Option<&str>) -> (String, Option<&'static str>) {
        let label = match parse_placement(placement) {
            Some(kiana_ext_api::ui::WidgetPlacement::BelowEditor) => "belowEditor",
            _ => "aboveEditor",
        };
        (key.to_owned(), Some(label))
    }

    /// 记录（或清除）某个 widget 槽位的工厂引用，释放被替换的旧引用。
    #[cfg(feature = "tui")]
    pub(super) fn store_widget_ref(
        &self,
        key: &str,
        placement: Option<&str>,
        reference: Option<u64>,
    ) {
        let slot = Self::widget_slot(key, placement);
        let previous = match reference {
            Some(reference) => self.widget_refs.borrow_mut().insert(slot, reference),
            None => self.widget_refs.borrow_mut().remove(&slot),
        };
        if let Some(previous) = previous
            && Some(previous) != reference
        {
            adapter::release_ref(previous);
        }
    }

    /// 清除某个 key 在两个 placement 上的工厂引用（`clearWidget`）。
    #[cfg(feature = "tui")]
    pub(super) fn release_widget_refs(&self, key: &str) {
        let removed: Vec<u64> = {
            let mut refs = self.widget_refs.borrow_mut();
            let slots: Vec<(String, Option<&'static str>)> = refs
                .keys()
                .filter(|(slot, _)| slot == key)
                .cloned()
                .collect();
            slots
                .into_iter()
                .filter_map(|slot| refs.remove(&slot))
                .collect()
        };
        for reference in removed {
            adapter::release_ref(reference);
        }
    }
}

#[cfg(feature = "tui")]
impl Drop for JsUiBridge {
    fn drop(&mut self) {
        if let Some(reference) = self.editor_factory.borrow_mut().take() {
            adapter::release_ref(reference);
        }
        if let Some(reference) = self.footer_ref.get_mut().take() {
            adapter::release_ref(reference);
        }
        if let Some(reference) = self.header_ref.get_mut().take() {
            adapter::release_ref(reference);
        }
        let widget_references: Vec<u64> = self
            .widget_refs
            .get_mut()
            .drain()
            .map(|(_, reference)| reference)
            .collect();
        for reference in widget_references {
            adapter::release_ref(reference);
        }
    }
}

/// `placement` 字符串 → 枚举（缺省 `aboveEditor`）。
///
/// 只认识 `"belowEditor"`；`"aboveEditor"`、缺失与任何其它字符串都映射到
/// `AboveEditor`，与 TS 只区分两个 map 的行为一致。
pub(super) fn parse_placement(value: Option<&str>) -> Option<kiana_ext_api::ui::WidgetPlacement> {
    match value {
        Some("belowEditor") => Some(kiana_ext_api::ui::WidgetPlacement::BelowEditor),
        Some("aboveEditor") | None => Some(kiana_ext_api::ui::WidgetPlacement::AboveEditor),
        Some(_) => Some(kiana_ext_api::ui::WidgetPlacement::AboveEditor),
    }
}

/// `ThemeResult` → JS `{ success, error? }`。
#[cfg(feature = "tui")]
pub(super) fn theme_result_to_js<'js>(
    ctx: &Ctx<'js>,
    result: &kiana_ext_api::ui::ThemeResult,
) -> EngineResult<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set("success", result.success)?;
    if let Some(error) = result.error.as_deref() {
        object.set("error", rquickjs::String::from_str(ctx.clone(), error)?)?;
    }
    Ok(object.into_value())
}
