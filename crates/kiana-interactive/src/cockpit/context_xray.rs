use kiana_session::cockpit_projection::{CacheLedgerSnapshot, CacheMissReason, ContextXRay};
use kiana_tui::sanitizer::{SanitizeOptions, sanitize, sanitize_single_line};
use kiana_tui::text::wrap_text_with_ansi;
use kiana_tui::theme::ThemeColor;

use crate::workbench::operations::i18n::{Locale, MessageKey as Key};

use super::{ContextSummary, Line};

const PROMPT_LAYERS: [(Key, Key); 7] = [
    (
        Key::InspectorPromptMode,
        Key::InspectorPromptModeDescription,
    ),
    (
        Key::InspectorPromptTruth,
        Key::InspectorPromptTruthDescription,
    ),
    (
        Key::InspectorPromptTools,
        Key::InspectorPromptToolsDescription,
    ),
    (
        Key::InspectorPromptRole,
        Key::InspectorPromptRoleDescription,
    ),
    (
        Key::InspectorPromptProject,
        Key::InspectorPromptProjectDescription,
    ),
    (
        Key::InspectorPromptSkills,
        Key::InspectorPromptSkillsDescription,
    ),
    (
        Key::InspectorPromptWorkspace,
        Key::InspectorPromptWorkspaceDescription,
    ),
];

pub(super) fn document(context: Option<&ContextSummary>, locale: Locale) -> String {
    let mut document = summary_lines(context, locale)
        .into_iter()
        .map(|line| sanitize_single_line(&line.text))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(context) = context.filter(|context| !context.raw_system_prompt.is_empty()) {
        document.push_str("\n\n");
        document.push_str(&locale.text(Key::InspectorPromptRaw));
        document.push('\n');
        document.push_str(&context.raw_system_prompt);
    }
    document
}

pub(super) fn drawer_lines(
    context: Option<&ContextSummary>,
    locale: Locale,
    width: usize,
    show_raw_prompt: bool,
) -> Vec<Line> {
    let mut lines = summary_lines(context, locale);
    let raw_prompt = context
        .map(|context| context.raw_system_prompt.as_str())
        .filter(|raw| !raw.is_empty());
    if raw_prompt.is_some() {
        let action = if show_raw_prompt {
            Key::InspectorPromptCollapse
        } else {
            Key::InspectorPromptExpand
        };
        lines.push(Line::new(locale.text(action), ThemeColor::Accent));
    }
    let mut wrapped: Vec<_> = lines
        .into_iter()
        .flat_map(|line| {
            wrap_text_with_ansi(&sanitize_single_line(&line.text), width)
                .into_iter()
                .map(move |text| Line::new(text, line.color))
        })
        .collect();
    if let Some(raw) = raw_prompt.filter(|_| show_raw_prompt) {
        wrapped.push(Line::new(
            locale.text(Key::InspectorPromptRaw),
            ThemeColor::Accent,
        ));
        let safe_text = sanitize(raw, SanitizeOptions::default()).replace('\t', "   ");
        wrapped.extend(
            wrap_text_with_ansi(&safe_text, width)
                .into_iter()
                .map(Line::plain),
        );
    }
    wrapped
}

fn summary_lines(context: Option<&ContextSummary>, locale: Locale) -> Vec<Line> {
    let Some(context) = context else {
        return vec![Line::plain(locale.text(Key::InspectorNoContext))];
    };
    let view = &context.report;
    let cache = if context.has_cache_usage {
        format!("{:.0}%", 100.0 * view.cache_hit_ratio)
    } else {
        "—".into()
    };
    let mut lines = vec![
        Line::plain(locale.format(
            Key::InspectorContextUse,
            &[
                &view.total_tokens.to_string(),
                &view.window_limit.to_string(),
                &percent(view.total_tokens, view.window_limit),
            ],
        )),
        Line::plain(locale.format(Key::InspectorContextCache, &[&cache])),
    ];
    let bucket_keys = [
        Key::InspectorRules,
        Key::InspectorPlanBucket,
        Key::InspectorMemory,
        Key::InspectorFiles,
        Key::InspectorHistory,
    ];
    for (bucket, key) in view.buckets.iter().zip(bucket_keys) {
        lines.push(Line::plain(locale.format(
            Key::InspectorContextBucket,
            &[
                &locale.text(key),
                &bucket.tokens.to_string(),
                &percent(bucket.tokens, view.total_tokens),
            ],
        )));
    }
    append_prompt_layers(&mut lines, view, locale);
    append_cache_ledger(&mut lines, view.cache_ledger, locale);
    lines
}

fn percent(tokens: u64, total: u64) -> String {
    format!("{:.0}", 100.0 * tokens as f64 / total.max(1) as f64)
}

fn append_prompt_layers(lines: &mut Vec<Line>, view: &ContextXRay, locale: Locale) {
    lines.push(Line::new(
        locale.text(Key::InspectorPrompt),
        ThemeColor::Accent,
    ));
    for (layer, (title, description)) in view.system_prompt_layers.iter().zip(PROMPT_LAYERS) {
        let tier = if layer.cache == "CACHED_PREFIX" {
            Key::InspectorCachedPrefix
        } else {
            Key::InspectorDynamicSuffix
        };
        lines.push(Line::plain(locale.format(
            Key::InspectorPromptLayer,
            &[
                &format!("{} · {}", layer.layer, locale.text(title)),
                &locale.text(tier),
                &layer.tokens.to_string(),
            ],
        )));
        lines.push(Line::new(locale.text(description), ThemeColor::Muted));
        if !layer.sections.is_empty() {
            let sections = layer
                .sections
                .iter()
                .map(|name| section_label(view, name, locale))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(Line::new(format!("  {sections}"), ThemeColor::Muted));
        }
    }
}

fn section_label(view: &ContextXRay, name: &str, locale: Locale) -> String {
    if name != "output_language" {
        return name.to_owned();
    }
    let label = locale.text(Key::InspectorPromptOutputLanguage);
    view.buckets
        .iter()
        .flat_map(|bucket| &bucket.items)
        .find(|item| item.id.as_deref() == Some(name))
        .map_or_else(
            || label.clone(),
            |item| {
                locale.format(
                    Key::InspectorPromptSectionTokens,
                    &[&label, &item.tokens.to_string()],
                )
            },
        )
}

fn append_cache_ledger(lines: &mut Vec<Line>, ledger: Option<CacheLedgerSnapshot>, locale: Locale) {
    use CacheMissReason::{
        CompactionRepay, ModelOrPrefixChanged, NormalSuffixGrowth, UpstreamTtlExpired,
    };

    lines.push(Line::new(
        locale.text(Key::InspectorCacheLedger),
        ThemeColor::Accent,
    ));
    let Some(ledger) = ledger else {
        lines.push(Line::plain(
            locale.text(Key::InspectorCacheLedgerUnavailable),
        ));
        return;
    };
    let latest = ledger.latest_reason.map_or_else(
        || locale.text(Key::InspectorCacheLedgerNoMiss),
        |reason| {
            locale.format(
                Key::InspectorCacheLedgerLatest,
                &[&locale.text(cause_key(reason))],
            )
        },
    );
    lines.push(Line::plain(latest));
    for (reason, count) in [
        (NormalSuffixGrowth, ledger.normal_suffix_growth),
        (CompactionRepay, ledger.compaction_repay),
        (UpstreamTtlExpired, ledger.upstream_ttl_expired),
        (ModelOrPrefixChanged, ledger.model_or_prefix_changed),
    ] {
        lines.push(Line::plain(locale.format(
            Key::InspectorCacheLedgerCount,
            &[
                &locale.text(cause_key(reason)),
                &count.requests.to_string(),
                &count.tokens.to_string(),
            ],
        )));
    }
}

fn cause_key(reason: CacheMissReason) -> Key {
    match reason {
        CacheMissReason::NormalSuffixGrowth => Key::InspectorCacheNormalSuffixGrowth,
        CacheMissReason::CompactionRepay => Key::InspectorCacheCompactionRepay,
        CacheMissReason::UpstreamTtlExpired => Key::InspectorCacheUpstreamTtlExpired,
        CacheMissReason::ModelOrPrefixChanged => Key::InspectorCacheModelOrPrefixChanged,
    }
}

#[cfg(test)]
#[path = "../../tests/support/context_xray.rs"]
mod tests;
