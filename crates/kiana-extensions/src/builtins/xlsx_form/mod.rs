//! `extensions/xlsx-form/`：把 `xlsx_form` 注册为内置扩展。
//!
//! 工具本体在 `kiana_tools::office::xlsx_form`：`preview` 只读扫描模板并生成填写计划，
//! `fill` 按计划写一份新的输出副本，`verify` 重新打开校验，`repair` 只在疑似区域恢复并
//! 重填。这里只定义 `ToolDefinition`、参数 schema 与执行转发。
//!
//! 工具默认不激活（`default_active: Some(false)`），需要 `--tools`/`defaultTools` 或
//! `setActiveTools()` 才会声明给模型。

pub mod index;
