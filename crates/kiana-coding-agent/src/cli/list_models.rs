//! `cli/list-models.ts`（115 行）：`kiana --list-models` 的表格输出。
//!
//! 列宽按 UTF-16 码元（`padEnd`）计算，列间两个空格；排序用 `localeCompare`。
//!
//! # 为什么需要
//! `--list-models` 要在不启动会话/TUI 的情况下回答“当前配置下有哪些可用模型”，供人阅读
//! 也方便脚本 grep。数据来自 [`ModelRuntime::get_available`]，即运行时维护的可用模型快照；
//! 一个模型都没有时打印配置引导文案而不是空表。
//!
//! # 输出格式
//! - 六列：`provider`、`model`、`context`、`max-out`、`thinking`、`images`；列宽取表头与
//!   该列所有单元格的 UTF-16 码元数最大值（等价 JS 的 `String.length`/`padEnd`，emoji
//!   按代理对计 2），列间固定两个空格。
//! - 排序先按 provider 做 `localeCompare`，同一 provider 再按 model id；fuzzy 过滤阶段
//!   按分数产生的顺序随后被这次稳定排序重排。
//! - 远端未声明的 token 限制用 ~ 标记本地参考值，未声明的能力显示 ?。
//!
//! # 错误与输出通道
//! - `models.json` 的加载/合成错误不会中止：先以黄色 `Warning:` 前缀写 stderr，再继续列表。
//! - [`ModelRuntime::get_available`] 返回的 [`AuthError`] 原样上抛；调用方打印
//!   `Error: …` 并以退出码 1 结束。
//! - 表头/数据/引导文案走 stdout，警告走 stderr；都经由 [`Output`]。
//! - 调用方是 `crate::app::main` 的 `--list-models` 分支，它传入 15 秒的取消作用域。
//!
//! TS: `packages/coding-agent/src/cli/list-models.ts`

use kiana_ai::auth::types::AuthError;
use kiana_ai::types::{Model, ModelInputModality};
use kiana_ai::utils::abort::AbortScope;
use kiana_config::models::runtime::{FieldSource, ModelRuntime};
use kiana_server::print_mode::{
    MODELS_CONFIG_UNAVAILABLE_HELP, NO_MODELS_HELP, models_config_error,
};
use kiana_tui::autocomplete::locale_compare;
use kiana_tui::fuzzy::fuzzy_filter;

use crate::cli::args::pad_end_utf16;
use crate::cli::setup::{Output, Style};

/// `formatTokenCount(count)`（`1000000 → "1M"`、`1500000 → "1.5M"`、`200000 → "200K"`）。
///
/// 先按原值选百万元/千元分支，再决定是否补一位小数：因此 `999_999` 得到 `"1000.0K"`、
/// `999_999_999` 得到 `"1000.0M"`，不会进位成 `"1M"`/`"1G"`。小数部分用
/// `js_to_fixed(…, 1)`（JS `toFixed(1)`，逢半远离零），不能用 Rust 的 `{:.1}` 替代。
///
/// `count` 先转成 `f64`：超过 2^53 的 u64 在这个转换里会损失精度。
pub fn format_token_count(count: u64) -> String {
    let count = count as f64;
    if count >= 1_000_000.0 {
        let millions = count / 1_000_000.0;
        if millions.fract() == 0.0 {
            format!("{millions}M")
        } else {
            format!("{}M", kiana_ai::model_catalog::js_to_fixed(millions, 1))
        }
    } else if count >= 1_000.0 {
        let thousands = count / 1_000.0;
        if thousands.fract() == 0.0 {
            format!("{thousands}K")
        } else {
            format!("{}K", kiana_ai::model_catalog::js_to_fixed(thousands, 1))
        }
    } else {
        format!("{count}")
    }
}

/// 表格的一行（表头也复用一个 `Row`，只是文案不同）。
struct Row {
    provider: String,
    model: String,
    context: String,
    max_out: String,
    thinking: String,
    images: String,
}

impl Row {
    fn cells(&self) -> [&str; 6] {
        [
            &self.provider,
            &self.model,
            &self.context,
            &self.max_out,
            &self.thinking,
            &self.images,
        ]
    }
}

/// `listModels(modelRuntime, searchPattern?, signal?)`。
///
/// 输出写到进程通道（[`Output::process`]）；测试可用 [`list_models_with_output`] 捕获。
///
/// # 错误
/// 只有 [`ModelRuntime::get_available`] 的 [`AuthError`] 会向上返回；“加载 models.json
/// 失败”“无模型”“无匹配”都只写输出并返回 `Ok(())`。
pub async fn list_models(
    model_runtime: &ModelRuntime,
    search_pattern: Option<&str>,
    signal: Option<AbortScope>,
) -> Result<(), AuthError> {
    list_models_with_output(model_runtime, search_pattern, signal, &Output::process()).await
}

/// 在指定通道列出模型。可选搜索词按渠道和型号做模糊匹配。
pub async fn list_models_with_output(
    model_runtime: &ModelRuntime,
    search_pattern: Option<&str>,
    signal: Option<AbortScope>,
    output: &Output,
) -> Result<(), AuthError> {
    list_provider_models(model_runtime, None, search_pattern, signal, output).await
}

pub(crate) async fn list_provider_models(
    model_runtime: &ModelRuntime,
    provider: Option<&str>,
    search_pattern: Option<&str>,
    signal: Option<AbortScope>,
    output: &Output,
) -> Result<(), AuthError> {
    let style = Style::detect();

    // models.json 的加载/合成错误只作为警告：TS 仍然展示能加载到的模型，不中止命令。
    let runtime_error = model_runtime.get_error();
    let config_error = models_config_error(runtime_error.as_deref());
    if let Some(load_error) = runtime_error.as_deref() {
        let displayed = config_error.as_deref().unwrap_or(load_error);
        output.write_line_stderr(&style.yellow(&format!(
            "Warning: errors loading models.json:\n{displayed}"
        )));
    }

    let mut models = model_runtime
        .get_available(
            provider,
            kiana_ai::auth::types::AuthOperationOptions { signal },
        )
        .await?;

    if models.is_empty() {
        if config_error.is_some() {
            output.write_line_stdout(MODELS_CONFIG_UNAVAILABLE_HELP);
        } else {
            output.write_line_stdout(NO_MODELS_HELP);
        }
        return Ok(());
    }

    // `all` exposes the unfiltered account catalog; explicit model selection is
    // unaffected by this presentation filter.
    let show_all = search_pattern == Some("all");
    if !show_all {
        models.retain(|model| !kiana_config::models::resolver::is_known_non_chat_model(model));
    }
    let search_pattern = if show_all { None } else { search_pattern };

    // TS 的 `if (searchPattern)`：空串是 falsy，与未给出一样不过滤；只有真非空才做
    // fuzzy 过滤（纯空白串会进入 fuzzy_filter，而它 trim 后为空，原样返回）。
    let search_pattern = search_pattern.filter(|pattern| !pattern.is_empty());
    let mut filtered_models: Vec<Model> = match search_pattern {
        Some(pattern) => fuzzy_filter(models, pattern, |model| {
            format!("{} {}", model.provider, model.id)
        }),
        None => models,
    };

    if filtered_models.is_empty() && search_pattern.is_none() && !show_all {
        output.write_line_stdout("默认列表没有对话模型；使用 --list-models all 查看全部。");
        return Ok(());
    }
    if filtered_models.is_empty() {
        output.write_line_stdout(&format!(
            "No models matching \"{}\"",
            search_pattern.unwrap_or_default()
        ));
        return Ok(());
    }

    // `localeCompare` 语义（运行时 locale 的 ICU collation），provider 为主序、id 为次序。
    filtered_models.sort_by(|left, right| {
        locale_compare(&left.provider, &right.provider)
            .then_with(|| locale_compare(&left.id, &right.id))
    });

    let rows: Vec<Row> = filtered_models
        .iter()
        .map(|model| model_row(model_runtime, model))
        .collect();

    let headers = Row {
        provider: "provider".to_string(),
        model: "model".to_string(),
        context: "context".to_string(),
        max_out: "max-out".to_string(),
        thinking: "thinking".to_string(),
        images: "images".to_string(),
    };

    // Match padEnd(str.length), including UTF-16 surrogate pairs.
    let table = std::iter::once(&headers).chain(&rows);
    let mut widths = [0; 6];
    for row in table.clone() {
        for (width, cell) in widths.iter_mut().zip(row.cells()) {
            *width = (*width).max(cell.encode_utf16().count());
        }
    }
    for row in table {
        let cells = row
            .cells()
            .into_iter()
            .zip(widths)
            .map(|(cell, width)| pad_end_utf16(cell, width))
            .collect::<Vec<_>>();
        output.write_line_stdout(&cells.join("  "));
    }
    Ok(())
}

fn model_row(runtime: &ModelRuntime, model: &Model) -> Row {
    let account = runtime
        .has_account_catalog(&model.provider)
        .then(|| runtime.model_profile(model))
        .filter(|p| p.gateway.is_some());
    let tokens = |count: Option<u64>, local: bool| {
        let text = format_token_count(count.unwrap_or(0));
        if local { format!("~{text}") } else { text }
    };
    let origins = account.as_ref().map(|p| &p.origins);
    let window_source = origins.map(|f| f.context_window).or_else(|| {
        runtime
            .model_provider_config(&model.provider)
            .filter(|config| config.models.iter().flatten().any(|m| m.id == model.id))
            .map(|_| runtime.model_profile(model).origins.context_window)
    });
    let images = model.input.contains(&ModelInputModality::Image);
    let estimate = account
        .as_ref()
        .filter(|p| p.origins.context_window == FieldSource::Unknown)
        .and_then(|p| p.gateway.as_ref())
        .and_then(|g| g.declared.as_ref())
        .and_then(|d| d.estimated_context_window);
    Row {
        provider: model.provider.clone(),
        model: model.id.clone(),
        context: context_label(model.context_window, window_source, estimate),
        max_out: tokens(
            model.max_tokens,
            origins.is_some_and(|f| f.max_tokens == FieldSource::Local),
        ),
        thinking: match model.reasoning {
            None if origins.is_some() => "?",
            Some(true) => "yes",
            _ => "no",
        }
        .into(),
        images: if images {
            "yes"
        } else if origins
            .is_some_and(|f| matches!(f.image_input, FieldSource::Unknown | FieldSource::Local))
        {
            "?"
        } else {
            "no"
        }
        .into(),
    }
}

fn context_label(
    actual: Option<u64>,
    source: Option<FieldSource>,
    estimate: Option<u64>,
) -> String {
    if source == Some(FieldSource::Unknown)
        && let Some(value) = estimate
    {
        return format!("{} (estimated)", format_token_count(value));
    }
    if source == Some(FieldSource::Unknown) {
        return "?".into();
    }
    let value = format_token_count(actual.unwrap_or(0));
    if source == Some(FieldSource::Local) {
        format!("~{value}")
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimated_context_is_distinct_from_configured_limit() {
        assert_eq!(
            context_label(None, Some(FieldSource::Unknown), Some(128_000)),
            "128K (estimated)"
        );
        assert_eq!(
            context_label(Some(64_000), Some(FieldSource::Configured), Some(128_000)),
            "64K"
        );
        assert_eq!(context_label(None, Some(FieldSource::Unknown), None), "?");
        assert_eq!(
            context_label(Some(128_000), Some(FieldSource::Unknown), None),
            "?"
        );
    }

    #[test]
    fn format_token_count_matches_js_to_fixed_semantics() {
        // 期望值由 Node 26 直接计算（`toFixed(1)` 的半数行为与 Rust 格式化不同）。
        for (count, expected) in [
            (0, "0"),
            (999, "999"),
            (1000, "1K"),
            (1234, "1.2K"),
            (1500, "1.5K"),
            (1999, "2.0K"),
            (2000, "2K"),
            (999_999, "1000.0K"),
            (1_000_000, "1M"),
            (1_500_000, "1.5M"),
            (1_234_567, "1.2M"),
            (1_999_999, "2.0M"),
            (2_500_000, "2.5M"),
            (100_000_000, "100M"),
            (999_999_999, "1000.0M"),
        ] {
            assert_eq!(format_token_count(count), expected, "{count}");
        }
    }
}
