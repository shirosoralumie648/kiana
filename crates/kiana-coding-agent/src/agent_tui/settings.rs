//! A picker is a draft. Browsing a model, changing the highlighted effort,
//! refreshing the catalog or toggling the save scope has no lasting effect.
use super::*;
use kiana_ai::{
    models::thinking::{clamp_thinking_level, get_supported_thinking_levels},
    types::{Message, Model, ModelThinkingLevel as Level, UserContent, UserContentBlock},
};
use kiana_config::models::recommendation::{self, ModelFacts, ModelTier, TaskContext};
use kiana_config::models::runtime::FieldSource;
use kiana_policy::PermissionMode as Mode;
use kiana_session::agent_session::ModelMutationOptions;
use std::collections::HashMap;

mod permissions;
pub(super) use permissions::label;
mod render;
mod switch_quote;

#[derive(Default)]
pub(super) struct Selection {
    pub(super) focus_effort: bool,
    save: bool,
    // Keep the options that were actually shown, even across redraws. At
    // confirmation the live registry must still offer the selected level.
    efforts: HashMap<String, Efforts>,
    bypass: Confirmation,
    quote: Option<switch_quote::PendingSwitch>,
}

#[derive(Default, PartialEq)]
enum Confirmation {
    #[default]
    None,
    Requested,
    Displayed,
}

struct Efforts {
    levels: Vec<Level>,
    selected: usize,
    // 模型不能关闭思考（没有 Off 档）时记录最低支持档，用于显示「最少思考」。
    minimum_level: Option<Level>,
}

impl Efforts {
    fn new(model: &Model, preferred: Level) -> Option<Self> {
        if model.reasoning != Some(true) {
            return None;
        }
        let levels = get_supported_thinking_levels(model);
        if levels.is_empty() {
            return None;
        }
        let level = clamp_thinking_level(model, preferred);
        let selected = levels.iter().position(|v| *v == level).unwrap_or_default();
        let minimum_level = if levels.contains(&Level::Off) {
            None
        } else {
            levels.iter().copied().find(|level| *level != Level::Off)
        };
        Some(Self {
            levels,
            selected,
            minimum_level,
        })
    }
    fn level(&self) -> Level {
        self.levels[self.selected]
    }
    fn name(&self, level: Level) -> String {
        if self.minimum_level == Some(level) {
            "最少思考".to_owned()
        } else {
            level_name(level)
        }
    }
}

pub(super) const EMPTY_VISION_PICKER_MESSAGE: &str =
    "当前没有配置支持图片的模型。按 Esc 返回后可输入 /model add 添加上游和视觉模型。";

fn effort_slider_shown(cap: usize, has_model: bool, vision_only: bool) -> bool {
    cap > 2 && has_model && !vision_only
}

impl Selection {
    pub(super) fn add_model(
        &mut self,
        session: &AgentSession,
        id: &str,
        model: &Model,
        active: Option<&Model>,
    ) {
        if model.reasoning != Some(true) {
            return;
        }
        let preferred = if active.is_some_and(|m| m.id == model.id && m.provider == model.provider)
        {
            session.thinking_level()
        } else {
            let settings = session.settings_manager();
            settings
                .get_model_thinking_level(&model.provider, &model.id)
                .or_else(|| settings.get_default_thinking_level())
                .unwrap_or_else(|| session.thinking_level())
        };
        if let Some(options) = Efforts::new(model, preferred) {
            self.efforts.insert(id.into(), options);
        }
    }

    // A refresh can remove a model or replace its supported levels. Do
    // not transfer the user's intent to save to a different default.
    fn restore(&mut self, previous: Self, id: &str) -> bool {
        match (previous.efforts.get(id), self.efforts.get_mut(id)) {
            (Some(old), Some(next)) => {
                let Some(index) = next.levels.iter().position(|l| *l == old.level()) else {
                    return false;
                };
                next.selected = index;
                self.focus_effort = previous.focus_effort;
            }
            (None, None) => {}
            _ => return false,
        }
        self.save = previous.save;
        true
    }

    pub(super) fn confirming(&self) -> bool {
        self.bypass != Confirmation::None
    }
    pub(super) fn preview_before_click(&self, id: &str) -> bool {
        self.save || self.efforts.contains_key(id)
    }

    pub(super) fn set_scope(&mut self, save: bool) {
        if !self.confirming() {
            self.save = save;
        }
    }
}

impl Ui {
    fn has_effort_choice(&self) -> bool {
        self.choices()
            .get(self.selected)
            .is_some_and(|row| self.selection.efforts.contains_key(&row.id))
    }

    fn selected_key(&self) -> Result<String, String> {
        self.choices()
            .get(self.selected)
            .map(|row| row.id.clone())
            .ok_or_else(|| {
                if self.feed.model_list.vision_only {
                    EMPTY_VISION_PICKER_MESSAGE.to_owned()
                } else {
                    "没有匹配项。按 Esc 返回。".to_owned()
                }
            })
    }

    pub(super) fn select_effort(
        &mut self,
        index: Option<usize>,
        forward: bool,
    ) -> Result<(), String> {
        if self.feed.model_list.vision_only {
            return Ok(());
        }
        let id = self.selected_key()?;
        let Some(efforts) = self.selection.efforts.get_mut(&id) else {
            return Ok(());
        };
        self.selection.focus_effort = true;
        let count = efforts.levels.len();
        efforts.selected = index
            .unwrap_or_else(|| {
                if forward {
                    efforts.selected.saturating_add(1)
                } else {
                    efforts.selected.saturating_sub(1)
                }
            })
            .min(count - 1);
        Ok(())
    }

    /// Model and permission panels use Tab to select persistence scope.
    pub(super) async fn setting_key(&mut self, kind: Picker, key: &str) -> Result<bool, String> {
        let is = |s| matches_key(key, s);
        if self.feed.model_list.vision_only
            && (is("tab")
                || is("shift+tab")
                || is("left")
                || is("right")
                || is("home")
                || is("end"))
        {
            return Ok(true);
        }
        if self.selection.confirming() {
            self.confirm_bypass(key).await?;
        } else if is("tab") || is("shift+tab") {
            self.selection.set_scope(!self.selection.save);
        } else if kind == Picker::Permissions && is("ctrl+o") {
            self.close_picker();
            self.permission_panel("report")?;
        } else if kind == Picker::Models && ["left", "right", "home", "end"].iter().any(|s| is(s)) {
            let end = if is("home") {
                Some(0)
            } else if is("end") {
                Some(usize::MAX)
            } else {
                None
            };
            self.select_effort(end, is("right"))?;
        } else if is("enter") {
            let id = self.selected_key()?;
            if kind == Picker::Permissions {
                self.choose_permission(&id).await?;
            } else {
                if let Some(tier) = model_list::tier_from_id(&id) {
                    self.apply_tier(tier).await?;
                } else if id == selection::SHOW_ALL {
                    self.set_all_models(!self.feed.model_list.all);
                } else if self
                    .choices()
                    .get(self.selected)
                    .is_some_and(|c| c.hint.starts_with("未配置"))
                {
                    return Err("未配置此渠道，请用 /model add 添加上游。".into());
                } else if id == upstream::ADD {
                    self.add_upstream()?;
                } else {
                    self.apply_model(&id).await?;
                }
            }
        } else {
            if is("down") || is("up") {
                self.selection.focus_effort = false;
            }
            return Ok(false);
        }
        Ok(true)
    }

    async fn apply_model(&mut self, id: &str) -> Result<(), String> {
        self.idle()?;
        let model = model_catalog::lookup(&self.session, id)?;
        let selected = self.selection.efforts.get(id);
        let actual = get_supported_thinking_levels(&model);
        let level = selected.map_or(Level::Off, Efforts::level);
        if selected.is_some_and(|s| s.levels != actual)
            || selected.is_none() && model.reasoning == Some(true) && !actual.is_empty()
        {
            return Err("模型能力有变化，请按 Ctrl+R 刷新后再选。".into());
        }
        let persist = self.selection.save && !self.feed.model_list.vision_only;
        let effort = if self.feed.model_list.vision_only {
            None
        } else {
            Some(level)
        };
        self.preview_model_switch(model, effort, persist).await
    }

    /// 按当前会话的任务在 `/model` 三档里推荐，并走现有切换报价。
    async fn apply_tier(&mut self, tier: ModelTier) -> Result<(), String> {
        self.idle()?;
        if self.selection.save {
            return Err("三档选择目前只作用于本会话，默认模型请直接选具体模型。".into());
        }
        let (prompt, image_count) = self.last_user_message();
        let task = TaskContext {
            prompt: &prompt,
            image_count,
            message_count: self.session.message_count(),
            long_task: self.session.goal_state().is_live(),
        };
        let runtime = self.session.model_runtime();
        let models = model_catalog::available(&self.session);
        let picked = recommendation::recommend(
            &models,
            |model| {
                let profile = runtime.model_profile(model);
                ModelFacts {
                    image_input: profile.image_input,
                    tools: profile.tools,
                    price_known: profile.origins.cost != FieldSource::Unknown,
                }
            },
            tier,
            &task,
        );
        let Some(rec) = picked else {
            self.notice = "没有满足当前任务的模型，保留当前模型".into();
            return Ok(());
        };
        let notice = format!(
            "按「{}」推荐 {}/{}：{}",
            rec.tier.label(),
            rec.model.provider,
            rec.model.id,
            rec.reason
        );
        self.preview_model_switch(rec.model, None, false).await?;
        if let Some(pending) = self.selection.quote.as_mut() {
            pending.notice = Some(notice.clone());
        }
        self.notice = notice;
        Ok(())
    }

    /// 最后一条用户消息的文本和图片数，用来判断当前任务。
    fn last_user_message(&self) -> (String, usize) {
        for message in self.session.messages().iter().rev() {
            let Some(Message::User(user)) = message.as_standard() else {
                continue;
            };
            let mut text = String::new();
            let mut images = 0;
            match &user.content {
                UserContent::Text(value) => text.push_str(value),
                UserContent::Blocks(blocks) => {
                    for block in blocks {
                        match block {
                            UserContentBlock::Text(part) => text.push_str(&part.text),
                            UserContentBlock::Image(_) => images += 1,
                        }
                    }
                }
            }
            return (text, images);
        }
        (String::new(), 0)
    }

    async fn commit_model_switch(
        &mut self,
        model: Model,
        level: Option<Level>,
        persist: bool,
    ) -> Result<(), String> {
        self.idle()?;
        let id = format!("{}/{}", model.provider, model.id);
        let options = ModelMutationOptions {
            persist: Some(persist),
        };
        let result = if let Some(level) = level {
            self.session
                .set_model_with_thinking(model, level, options)
                .await
        } else {
            self.session.set_model(model, options).await
        };
        result.map_err(|error| error.to_string())?;
        self.context_percent.take();
        self.close_picker();
        let effort = if self.session.supports_thinking() {
            format!(
                " · 推理强度 {}",
                level_name_for(self.session.model().as_ref(), self.session.thinking_level())
            )
        } else {
            String::new()
        };
        let scope = if persist {
            "已设为默认"
        } else {
            "仅本会话"
        };
        self.notice = format!("已切换至 {id}{effort} · {scope}");
        Ok(())
    }

    pub(super) fn catalog_key(&mut self, key: &str) -> Result<bool, String> {
        let is = |s| matches_key(key, s);
        if is("ctrl+r") {
            self.start_catalog(true, "")?;
            return Ok(true);
        }
        if is("ctrl+o") {
            let selected = self
                .choices()
                .get(self.selected)
                .cloned()
                .ok_or("没有选中的模型。")?;
            if let Some(tier) = model_list::tier_from_id(&selected.id) {
                self.notice = format!("「{}」按当前任务推荐，按 Enter 选择。", tier.label());
                return Ok(true);
            }
            let text = model_catalog::details(&self.session, &selected.id)?;
            self.close_picker();
            self.feed.note(false, text);
            return Ok(true);
        }
        Ok(false)
    }

    fn start_catalog(&mut self, force: bool, provider: &str) -> Result<(), String> {
        self.catalog
            .start(self.session.model_runtime(), force, provider)?;
        if force {
            self.notice = "正在刷新模型目录…".into();
        }
        Ok(())
    }

    pub(super) async fn poll_catalog(&mut self) -> bool {
        let Some(status) = self.catalog.poll().await else {
            return false;
        };
        if self.picker == Some(Picker::Models) {
            let focused = self.choices().get(self.selected).map(|row| row.id.clone());
            let query = std::mem::take(&mut self.query);
            let previous = std::mem::take(&mut self.selection);
            let all = self.feed.model_list.all;
            self.pick(Picker::Models);
            if all {
                self.set_all_models(true);
            }
            self.query = query;
            let position = focused
                .as_ref()
                .and_then(|id| self.choices().iter().position(|row| row.id == *id));
            self.selected = position
                .unwrap_or_else(|| self.selected.min(self.choices().len().saturating_sub(1)));
            self.notice = match (focused, position) {
                (Some(id), Some(_)) if self.selection.restore(previous, &id) => status,
                (None, _) => status,
                _ => "所选模型或强度已不可用，请重新核对。已恢复为仅本会话。".into(),
            };
        }
        true
    }

    pub(super) async fn model(&mut self, key: &str) -> Result<(), String> {
        self.idle()?;
        self.feed.model_list.vision_only = false;
        if matches!(key.trim(), "vision" | "图片") {
            return self.open_vision_models();
        }
        let (action, arg) = key.split_once(' ').unwrap_or((key, ""));
        if action == "add" && !self.work {
            return self.add_upstream();
        }
        if action == "info" {
            self.feed
                .note(false, model_catalog::details(&self.session, arg.trim())?);
            return Ok(());
        }
        if key == "all" && !self.work {
            self.pick(Picker::Models);
            self.set_all_models(true);
            return Ok(());
        }
        if key.is_empty() || action == "refresh" {
            self.start_catalog(action == "refresh", arg.trim())?;
            self.pick(Picker::Models);
            return Ok(());
        }
        let model = model_catalog::lookup(&self.session, key)?;
        self.preview_model_switch(model, None, false).await
    }

    pub(super) fn open_vision_models(&mut self) -> Result<(), String> {
        self.idle()?;
        self.feed.model_list.vision_only = true;
        self.pick(Picker::Models);
        self.selection.save = false;
        self.notice = "选择支持图片的模型后确认切换（仅本会话）；原图保留在会话中。".into();
        Ok(())
    }
    pub(super) fn effort(&mut self, key: &str) -> Result<(), String> {
        self.idle()?;
        if key.is_empty() && !self.work {
            self.start_catalog(false, "")?;
            self.pick(Picker::Models);
            self.selection.focus_effort = true;
            return Ok(());
        }
        if !self.session.supports_thinking() {
            return Err("当前模型不支持调整推理强度。".into());
        }
        if key.is_empty() {
            self.pick(Picker::Effort);
            return Ok(());
        }
        self.notice = model_catalog::set_effort(&self.session, key)?;
        Ok(())
    }
}

fn level_name(level: Level) -> String {
    model_catalog::effort_label(&format!("{level:?}").to_lowercase()).to_owned()
}

fn level_name_for(model: Option<&Model>, level: Level) -> String {
    if model.is_some_and(|model| model_catalog::is_minimum_thinking_level(model, level)) {
        "最少思考".to_owned()
    } else {
        level_name(level)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn vision_picker_hides_effort_slider_and_explains_empty_state() {
        assert!(!super::effort_slider_shown(20, true, true));
        assert!(super::effort_slider_shown(20, true, false));
        assert!(!super::effort_slider_shown(2, true, false));
        let msg = super::EMPTY_VISION_PICKER_MESSAGE;
        assert!(msg.contains("支持图片") && msg.contains("/model add") && msg.contains("Esc"));
    }
}
