//! Pin recent model selections without promoting stale or unavailable entries.
use super::*;
use kiana_ai::types::Model;
use kiana_config::models::recommendation::ModelTier;
use selection::SHOW_ALL;

pub(super) const TIER_CHEAP: &str = "@tier-cheap";
pub(super) const TIER_BALANCED: &str = "@tier-balanced";
pub(super) const TIER_BEST: &str = "@tier-best";

pub(super) fn tier_id(tier: ModelTier) -> &'static str {
    match tier {
        ModelTier::Cheap => TIER_CHEAP,
        ModelTier::Balanced => TIER_BALANCED,
        ModelTier::Best => TIER_BEST,
    }
}

pub(super) fn tier_from_id(id: &str) -> Option<ModelTier> {
    match id {
        TIER_CHEAP => Some(ModelTier::Cheap),
        TIER_BALANCED => Some(ModelTier::Balanced),
        TIER_BEST => Some(ModelTier::Best),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct ModelList {
    pub(super) all: bool,
    pub(super) vision_only: bool,
    recent: VecDeque<String>,
}

fn id(model: &Model) -> String {
    format!("{}/{}", model.provider, model.id)
}

impl ModelList {
    pub(super) fn remember(&mut self, key: String) {
        self.recent.retain(|s| s != &key);
        self.recent.push_front(key);
        self.recent.truncate(3);
    }

    fn rank(&self, models: &mut [Model]) {
        models.sort_by_cached_key(|model| {
            let key = id(model);
            self.recent.iter().position(|s| s == &key).unwrap_or(3)
        });
    }
}

impl Ui {
    pub(super) fn model_rows(&mut self, all: bool) -> Vec<Choice> {
        let runtime = self.session.model_runtime();
        let active = self.session.model();
        if let Some(model) = &active {
            self.feed.model_list.remember(id(model));
        }
        self.feed.model_list.all = all;
        let vision_only = self.feed.model_list.vision_only;
        let mut models = model_catalog::available(&self.session);
        self.feed.model_list.rank(&mut models);
        let mut items = Vec::new();
        if !self.work && !vision_only {
            for tier in ModelTier::ALL {
                items.push(Choice::new(tier_id(tier), tier.label(), "按当前任务推荐"));
            }
            let hint = if models.is_empty() {
                "尚无可用模型 · 管理渠道"
            } else {
                "测试连接、编辑或删除渠道"
            };
            items.push(Choice::new(upstream::ADD, "添加上游…", hint));
        }
        let mut ready = HashSet::new();
        for model in models {
            if !all && kiana_config::models::resolver::is_known_non_chat_model(&model) {
                continue;
            }
            if vision_only
                && !model
                    .input
                    .contains(&kiana_ai::types::ModelInputModality::Image)
            {
                continue;
            }
            let key = id(&model);
            if !ready.insert(key.clone()) {
                continue;
            }
            if !self.work {
                self.selection
                    .add_model(&self.session, &key, &model, active.as_ref());
            }
            let prefix = if active
                .as_ref()
                .is_some_and(|a| a.id == model.id && a.provider == model.provider)
            {
                "✓ 当前  "
            } else {
                ""
            };
            let hint = format!(
                "{prefix}{}  ·  {}  ·  {}",
                model.provider,
                model_catalog::label(runtime, &model),
                model.api
            );
            let hint = if vision_only {
                format!("{hint}  ·  支持图片")
            } else {
                hint
            };
            items.push(Choice::new(key, &model.id, &hint));
        }
        if self.work || vision_only {
            return items;
        }
        let catalog = runtime.get_models(None);
        let count = catalog.len();
        if all {
            for model in catalog {
                let key = id(&model);
                if !ready.contains(&key) {
                    items.push(Choice::new(
                        key,
                        &model.id,
                        &format!("未配置 · {}", model.provider),
                    ));
                }
            }
        }
        let label = if all {
            "只显示可用模型".into()
        } else {
            format!("显示全部 {count} 个模型")
        };
        items.push(Choice::new(SHOW_ALL, &label, "输入 all 切换"));
        items
    }

    pub(super) fn set_all_models(&mut self, all: bool) {
        self.feed.model_list.vision_only = false;
        self.query = Editor::default();
        self.picker_rows = self.model_rows(all);
        self.selected = self
            .picker_rows
            .iter()
            .position(|c| c.hint.starts_with('✓'))
            .unwrap_or(0);
        self.notice = if all {
            "全部模型 · 未配置的渠道请用 /model add".into()
        } else {
            "显示可用模型".into()
        };
    }
}
