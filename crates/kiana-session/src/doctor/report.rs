//! Formats diagnostic checks and configuration metadata.

use std::path::Path;

use kiana_config::settings::ConfigLayerView;
use kiana_core::config::expand_tilde_path;
use serde_json::{Value, json};

use super::{
    CONFIG_AUDIT_CHECK, CONFIG_INACTIVE_CHECK, CONFIG_WATCH_CHECK, Check, non_empty_env, summarize,
    summary_has_failure,
};

/// 渲染配置层级块。空视图返回空串，块末尾不带换行。
pub fn render_config_layers(view: &ConfigLayerView) -> String {
    if view.layers().is_empty() {
        return String::new();
    }

    let mut block = String::from("Config layers (low to high precedence):\n");
    for layer in view.layers() {
        let path = layer.path.as_deref().map(Path::to_string_lossy);
        block.push_str(&format!(
            "  {} path={} exists={} keys={} fingerprint={} strict={} applied={}\n",
            layer.source.as_str(),
            path.as_deref().unwrap_or("-"),
            layer.exists,
            layer.keys,
            layer.fingerprint.as_deref().unwrap_or("-"),
            layer.strict,
            layer.applied,
        ));
        for diagnostic in &layer.diagnostics {
            let key_path = if diagnostic.key_path.is_empty() {
                "(root)"
            } else {
                &diagnostic.key_path
            };
            block.push_str(&format!(
                "    diagnostic: {} at {} (line {}, column {}): {}\n",
                diagnostic.code, key_path, diagnostic.line, diagnostic.column, diagnostic.message,
            ));
        }
    }
    block.push_str("Config fingerprint: ");
    block.push_str(view.fingerprint());
    block
}

/// 渲染人类可读报告。末尾不带换行；调用方用 `write_line_stdout` 写出。
pub fn render_report(checks: &[Check], layers: &ConfigLayerView) -> String {
    let mut report = String::from("Kiana doctor (read-only)\n\n");
    for check in checks {
        report.push_str(check.status.prefix());
        report.push_str(check.name);
        report.push_str(": ");
        report.push_str(&check.detail);
        report.push('\n');
        if let Some(hint) = &check.hint {
            report.push_str("       hint: ");
            report.push_str(hint);
            report.push('\n');
        }
    }
    let block = render_config_layers(layers);
    if !block.is_empty() {
        report.push('\n');
        report.push_str(&block);
        report.push('\n');
    }
    let summary = summarize(checks);
    report.push_str(&format!(
        "\nSummary: {} OK, {} WARN, {} FAIL",
        summary.ok, summary.warn, summary.fail
    ));
    report
}

/// 渲染单行 JSON 报告，末尾不带换行。
pub fn render_json_report(checks: &[Check], layers: &ConfigLayerView) -> String {
    render_json_report_with_config(checks, layers, &[])
}

pub fn render_json_report_with_config(
    checks: &[Check],
    layers: &ConfigLayerView,
    config_checks: &[Check],
) -> String {
    let config_status = |check: &Check| {
        if config_checks.is_empty() || check.hint.is_none() {
            json!({ "status": check.status.json_label(), "detail": check.detail })
        } else {
            json!({ "status": check.status.json_label(), "detail": check.detail, "hint": check.hint })
        }
    };
    let audit = config_checks
        .iter()
        .chain(checks)
        .find(|check| check.name == CONFIG_AUDIT_CHECK)
        .map_or_else(
            || json!({ "status": "warn", "detail": "config audit check was not collected" }),
            config_status,
        );
    let watch = config_checks
        .iter()
        .chain(checks)
        .find(|check| check.name == CONFIG_WATCH_CHECK)
        .map_or_else(
            || json!({ "status": "warn", "detail": "config watch check was not collected" }),
            config_status,
        );
    let inactive = config_checks
        .iter()
        .chain(checks)
        .find(|check| check.name == CONFIG_INACTIVE_CHECK)
        .map_or_else(
            || config_status(&super::inactive_settings_check(layers)),
            config_status,
        );
    let rows: Vec<_> = checks
        .iter()
        .map(|check| {
            json!({
                "name": check.name,
                "status": check.status.json_label(),
                "detail": check.detail,
                "hint": check.hint,
            })
        })
        .collect();
    let mut config = layers.to_json_value();
    if let Some(config) = config.as_object_mut() {
        config.insert("watch".to_owned(), watch);
        config.insert("audit".to_owned(), audit);
        config.insert("inactive".to_owned(), inactive);
    }
    let mut report = json!({
        "ok": !summary_has_failure(checks),
        "checks": rows,
        "config": config,
    });
    let mut homes = vec![expand_tilde_path("~")];
    homes.extend(
        ["HOME", "USERPROFILE"]
            .into_iter()
            .filter_map(non_empty_env),
    );
    homes.sort_unstable_by_key(|home| std::cmp::Reverse(home.len()));
    for home in homes {
        let path = Path::new(&home);
        if path.is_absolute() && path.parent().is_some() {
            redact_home(&mut report, home.trim_end_matches(['/', '\\']));
        }
    }
    kiana_json::js_object::stringify(&report)
}

fn redact_home(value: &mut Value, home: &str) {
    match value {
        Value::String(text) => *text = redact_home_in_text(text, home),
        Value::Array(values) => values.iter_mut().for_each(|value| redact_home(value, home)),
        Value::Object(entries) => entries
            .values_mut()
            .for_each(|value| redact_home(value, home)),
        _ => {}
    }
}

fn is_path_segment_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.')
}

fn redact_home_in_text(text: &str, home: &str) -> String {
    if home.is_empty() || !text.contains(home) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find(home) {
        let start = cursor + rel;
        let end = start + home.len();
        let before_ok = text[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !is_path_segment_char(ch) && ch != '/' && ch != '\\');
        let after_ok = text[end..]
            .chars()
            .next()
            .is_none_or(|ch| ch == '/' || ch == '\\' || !is_path_segment_char(ch));
        if before_ok && after_ok {
            out.push_str(&text[cursor..start]);
            out.push('~');
            cursor = end;
        } else {
            let next_char_len = text[start..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&text[cursor..start + next_char_len]);
            cursor = start + next_char_len;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

// ---------------------------------------------------------------------------
// 版本与终端
