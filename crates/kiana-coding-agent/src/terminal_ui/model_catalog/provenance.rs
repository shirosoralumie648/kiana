//! Explain the effective values without exposing a catalog URL or credentials.
use super::{FieldSource, ModelProfile, origin};
use std::fmt::Write;

fn date(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.format("%Y-%m-%d").to_string())
}

fn attribution(profile: &ModelProfile, key: &str, source: FieldSource) -> String {
    let label = origin(source);
    let changed = match source {
        FieldSource::Gateway => profile.gateway.as_ref().map(|g| g.fetched_at),
        FieldSource::Cloud => {
            if let Some(stamp) = profile
                .public_catalog
                .as_ref()
                .and_then(|p| p.sources.get(key))
                && let Some(date) = date(stamp.updated_at)
            {
                let publisher = match stamp.source.as_str() {
                    "official" => "官方",
                    "builtin" => "内置快照",
                    "OpenRouter" => "OpenRouter",
                    "models.dev" => "models.dev",
                    _ => "未知",
                };
                return format!("{label} · {publisher} · {date}");
            }
            None
        }
        FieldSource::Local => kiana_ai::providers::all::get_builtin_model_data_generated_at(),
        FieldSource::Configured | FieldSource::Unknown => None,
    };
    changed
        .and_then(date)
        .map(|date| format!("{label} · {date}"))
        .unwrap_or_else(|| label.into())
}

pub(super) fn append(text: &mut String, profile: &ModelProfile) {
    let Some(info) = profile.public_catalog.as_ref() else {
        return;
    };
    if let Some(reason) = info.warning {
        let fallback = if info.version.is_some() {
            "沿用已验签缓存"
        } else {
            "沿用内置资料"
        };
        let _ = write!(text, "\n{reason}，{fallback}。");
    } else if let Some(version) = info.version {
        let label = if info.cached {
            "已验签缓存"
        } else {
            "签名已验证"
        };
        let _ = write!(
            text,
            "\n云端目录   {} · {label}",
            date(version).unwrap_or_default()
        );
        if info.sources.is_empty() {
            text.push_str(" · 无唯一匹配");
        }
    }
    let fields = &profile.origins;
    let mut groups: Vec<(String, Vec<&str>)> = Vec::new();
    for (name, key, source) in [
        ("接口", "api", fields.api),
        ("上下文", "contextWindow", fields.context_window),
        ("输出", "maxTokens", fields.max_tokens),
        ("推理", "reasoning", fields.reasoning),
        ("档位", "thinkingLevels", fields.thinking_levels),
        ("图片", "input", fields.image_input),
        ("工具", "tools", fields.tools),
        ("输入价格", "cost.input", fields.cost),
        ("输出价格", "cost.output", fields.cost),
        ("缓存读取价格", "cost.cacheRead", fields.cost),
        ("缓存写入价格", "cost.cacheWrite", fields.cost),
    ] {
        if matches!(source, FieldSource::Unknown | FieldSource::Configured) {
            continue;
        }
        let label = attribution(profile, key, source);
        if let Some((_, names)) = groups.iter_mut().find(|(s, _)| *s == label) {
            names.push(name);
        } else {
            groups.push((label, vec![name]));
        }
    }
    for (label, names) in groups {
        let _ = write!(text, "\n{}   {label}", names.join("、"));
    }
}
