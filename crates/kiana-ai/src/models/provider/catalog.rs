//! Provider 目录的每次读取都使用同一份已发布的动态模型。

use std::sync::{Arc, Mutex};

use super::{AnyModel, Model, ModelType, is_model_type, known_model_type};

pub(super) struct Catalog {
    baseline: Vec<AnyModel>,
    dynamic: Mutex<Arc<[AnyModel]>>,
}

impl Catalog {
    pub(super) fn new(baseline: Vec<AnyModel>) -> Self {
        Self {
            baseline,
            dynamic: Mutex::default(),
        }
    }

    pub(super) fn replace(&self, models: Vec<AnyModel>) {
        let next: Arc<[AnyModel]> = models.into();
        *self.dynamic.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }

    /// 只为选中的结果复制字段。刷新可以并行发布，正在读取的调用仍使用原快照。
    fn project<T>(&self, select: impl FnMut(&AnyModel) -> Option<T>) -> Vec<T> {
        let dynamic = Arc::clone(&self.dynamic.lock().unwrap_or_else(|e| e.into_inner()));
        if dynamic.is_empty() {
            return self.baseline.iter().filter_map(select).collect();
        }
        let mut entries: Vec<_> = self.baseline.iter().collect();
        for model in dynamic.iter() {
            // 只覆盖同类型、同 ID 的第一项。重复更新不改变插入位置。
            let kind = known_model_type(model);
            if let Some(index) = entries.iter().position(|entry| {
                known_model_type(entry) == kind && entry.model().id == model.model().id
            }) {
                entries[index] = model;
            } else {
                entries.push(model);
            }
        }
        entries.into_iter().filter_map(select).collect()
    }

    pub(super) fn chat(&self) -> Vec<Model> {
        self.project(|entry| is_model_type(entry, ModelType::Chat).then(|| entry.model().clone()))
    }

    pub(super) fn all(&self) -> Vec<AnyModel> {
        self.project(|entry| Some(entry.clone()))
    }
}

#[cfg(test)]
mod tests;
