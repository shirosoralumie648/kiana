//! 内置对话、图片与分类模型的只读再导出入口。这里与各渠道工厂共用 `providers::catalog` 的表。
//!
//! `build.rs` 校验渠道数据并写出 `OUT_DIR/model_catalog.json`，目录模块在首次访问时解析。
//! 更新内置快照时同时维护数据文件和清单，单个用户的覆盖项由 `kiana-config` 在运行时合并。

pub use crate::providers::catalog::{
    CLASSIFIER_MODELS, IMAGE_MODELS, MODELS, get_all_models, get_classifier_model,
    get_classifier_models, get_image_model, get_image_models, get_model, get_models,
};
