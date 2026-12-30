#![cfg(feature = "tui")]

use std::collections::BTreeSet;
use std::path::Path;

use base64::Engine as _;

use kiana_session::export_adapter::theme_export_colors_from_theme;
use kiana_session_core::export::{ExportError, ExportOptions, export_from_file};
use kiana_tui::theme::THEME_COLOR_NAMES;
use kiana_tui::theme::theme::{
    get_theme_export_colors, load_theme_from_path, set_registered_themes,
};
use serde_json::json;
use sha2::{Digest, Sha256};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../kiana-session-core/tests/fixtures"
);

fn export_with_theme(
    fixture: &str,
    output: &Path,
    name: Option<&str>,
) -> Result<String, ExportError> {
    let path = export_from_file(
        fixture,
        Some(ExportOptions {
            output_path: Some(output.to_string_lossy().into_owned()),
            theme_name: name.map(str::to_owned),
            theme_resolver: Some(theme_export_colors_from_theme),
            ..Default::default()
        }),
    )?;
    std::fs::read_to_string(path).map_err(ExportError::Io)
}

// Existing full-document hashes were recorded with v3 headers. Check the v4
// header explicitly, then restore only that byte to retain the full HTML baseline.
fn v3_baseline_html(html: &str) -> String {
    let marker = "<script id=\"session-data\" type=\"application/json\">";
    let start = html.find(marker).unwrap() + marker.len();
    let end = start + html[start..].find("</script>").unwrap();
    let payload = base64::engine::general_purpose::STANDARD
        .decode(&html[start..end])
        .unwrap();
    let payload = String::from_utf8(payload).unwrap();
    let current = "{\"header\":{\"type\":\"session\",\"version\":4,";
    let legacy = "{\"header\":{\"type\":\"session\",\"version\":3,";
    assert!(payload.starts_with(current));
    let payload = payload.replacen(current, legacy, 1);
    let encoded = base64::engine::general_purpose::STANDARD.encode(payload);
    format!("{}{}{}", &html[..start], encoded, &html[end..])
}

#[test]
fn dark_theme_preserves_full_html_baselines() {
    let fixtures = [
        (
            "golden-session.jsonl",
            include_str!("golden/export_html.sha256"),
        ),
        (
            "golden-usage-session.jsonl",
            include_str!("golden/export_html_usage.sha256"),
        ),
        (
            "unknown-fields-session.jsonl",
            include_str!("golden/unknown-fields.sha256"),
        ),
        (
            "raw-entries-session.jsonl",
            include_str!("golden/raw-entries.sha256"),
        ),
    ];
    let folder = tempfile::tempdir().unwrap();
    let output = folder.path().join("export.html");
    for (name, expected) in fixtures {
        let fixture = format!("{FIXTURES}/{name}");
        let html = export_with_theme(&fixture, &output, Some("dark")).unwrap();
        assert_eq!(
            hex::encode(Sha256::digest(v3_baseline_html(&html))),
            expected.trim(),
            "{name}"
        );
    }

    kiana_tui::theme::init_theme(Some("dark"), false);
    let fixture = format!("{FIXTURES}/golden-session.jsonl");
    let current = export_with_theme(&fixture, &output, None).unwrap();
    assert_eq!(
        hex::encode(Sha256::digest(v3_baseline_html(&current))),
        include_str!("golden/export_html.sha256").trim()
    );
}

#[test]
fn dark_theme_vars_cover_every_token_and_export_background() {
    let folder = tempfile::tempdir().unwrap();
    let fixture = format!("{FIXTURES}/golden-session.jsonl");
    let html =
        export_with_theme(&fixture, &folder.path().join("export.html"), Some("dark")).unwrap();
    let token_start = html.find("--accent: ").unwrap();
    let mut lines = html[token_start..].lines().map(str::trim);
    let tokens: BTreeSet<_> = lines
        .by_ref()
        .take(THEME_COLOR_NAMES.len())
        .map(|line| line.split_once(": ").expect("CSS declaration").0)
        .map(|property| property.strip_prefix("--").expect("CSS custom property"))
        .collect();
    assert_eq!(tokens, THEME_COLOR_NAMES.into_iter().collect());
    assert_eq!(
        lines.take(3).collect::<Vec<_>>(),
        [
            "--exportPageBg: #21252c;",
            "--exportCardBg: #282c34;",
            "--exportInfoBg: #4e2f1b;",
        ]
    );
}

#[test]
fn unknown_theme_propagates_theme_error() {
    let folder = tempfile::tempdir().unwrap();
    let fixture = format!("{FIXTURES}/golden-session.jsonl");
    let output = folder.path().join("export.html");
    let error = export_with_theme(&fixture, &output, Some("no-such-theme")).unwrap_err();
    assert_eq!(error.to_string(), "Theme not found: no-such-theme");
    assert!(!output.exists());
}

#[test]
fn unsafe_theme_colors_use_derived_backgrounds_in_html() {
    let folder = tempfile::tempdir().unwrap();
    let style_escape = "red;}</style><script>alert(1)</script>";
    let external_url = "url(https://evil.example)";
    let recognized_literal = "oklch(0.5 0.1 45);}</style><script>alert(1)</script>";
    let safe_color = "oklch(80% 0.2 30 / 0.8)";
    let themes = [
        (
            "export-unsafe-css-values",
            json!({"pageBg": style_escape, "cardBg": external_url}),
        ),
        (
            "export-unsafe-css-literal",
            json!({"pageBg": recognized_literal, "cardBg": "#12zz", "infoBg": safe_color}),
        ),
    ];
    let instances = themes
        .iter()
        .map(|(name, colors)| {
            let path = folder.path().join(format!("{name}.json"));
            let definition = json!({
                "name": name,
                "colors": {"userMessageBg": "#343541"},
                "export": colors,
            });
            std::fs::write(&path, kiana_json::stringify(&definition)).unwrap();
            load_theme_from_path(&path, None).unwrap()
        })
        .collect();
    set_registered_themes(instances).unwrap();

    assert_eq!(
        get_theme_export_colors(Some("export-unsafe-css-literal"))
            .page_bg
            .as_deref(),
        Some(recognized_literal)
    );
    let fixture = format!("{FIXTURES}/golden-session.jsonl");
    for (name, _) in themes {
        let html =
            export_with_theme(&fixture, &folder.path().join("themed.html"), Some(name)).unwrap();
        for value in [style_escape, external_url, recognized_literal, "#12zz"] {
            assert!(!html.contains(value), "{name}: {value}");
        }
        for css in [
            "--exportPageBg: rgb(36, 37, 46);",
            "--body-bg: rgb(36, 37, 46);",
            "--exportCardBg: rgb(44, 45, 55);",
            "--container-bg: rgb(44, 45, 55);",
        ] {
            assert!(html.contains(css), "{name}: {css}");
        }
        let info = if name == "export-unsafe-css-literal" {
            safe_color
        } else {
            "rgb(72, 68, 65)"
        };
        assert!(html.contains(&format!("--exportInfoBg: {info};")));
        assert!(html.contains(&format!("--info-bg: {info};")));
    }
}
