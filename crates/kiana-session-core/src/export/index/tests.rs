use super::html::{escape_inline_script, fill_template};
use super::session_export::{ExportFormat, node_basename, resolve_output_path};
use super::theme::{Rgb, adjust_brightness, derive_export_colors, parse_color};

#[test]
fn parse_color_accepts_hex_and_rgb_only() {
    assert_eq!(
        parse_color("#343541"),
        Some(Rgb {
            r: 52.0,
            g: 53.0,
            b: 65.0
        })
    );
    assert_eq!(
        parse_color("rgb(24, 24, 30)"),
        Some(Rgb {
            r: 24.0,
            g: 24.0,
            b: 30.0
        })
    );
    assert_eq!(
        parse_color("rgb( 1 ,\t2 ,\n3 )"),
        Some(Rgb {
            r: 1.0,
            g: 2.0,
            b: 3.0
        })
    );
    assert!(parse_color("#fff").is_none());
    assert!(parse_color("#1234567").is_none());
    assert!(parse_color("#12345g").is_none());
    assert!(parse_color("rgba(1,2,3,1)").is_none());
    assert!(parse_color("oklch(0.7 0.1 200)").is_none());
    assert!(parse_color("red").is_none());
    assert!(parse_color("rgb(1,2,3) ").is_none());
}

#[test]
fn derive_export_colors_matches_verified_vectors() {
    let dark = derive_export_colors("#343541");
    assert_eq!(dark.page_bg, "rgb(36, 37, 46)");
    assert_eq!(dark.card_bg, "rgb(44, 45, 55)");
    assert_eq!(dark.info_bg, "rgb(72, 68, 65)");

    let light = derive_export_colors("#ffffff");
    assert_eq!(light.page_bg, "rgb(245, 245, 245)");
    assert_eq!(light.card_bg, "#ffffff");
    assert_eq!(light.info_bg, "rgb(255, 255, 235)");

    let unknown = derive_export_colors("oklch(0.7 0.1 200)");
    assert_eq!(unknown.page_bg, "rgb(24, 24, 30)");
    assert_eq!(unknown.card_bg, "rgb(30, 30, 36)");
    assert_eq!(unknown.info_bg, "rgb(60, 55, 40)");
}

#[test]
fn adjust_brightness_formats_like_ts() {
    assert_eq!(adjust_brightness("#343541", 0.7), "rgb(36, 37, 46)");
    assert_eq!(adjust_brightness("nope", 0.5), "nope");
}

#[test]
fn node_basename_matches_node_vectors() {
    assert_eq!(node_basename("session.jsonl", ".jsonl"), "session");
    assert_eq!(node_basename(".jsonl", ".jsonl"), "");
    assert_eq!(node_basename("/.jsonl", ".jsonl"), ".jsonl");
    assert_eq!(node_basename("a/.jsonl", ".jsonl"), ".jsonl");
    assert_eq!(node_basename("bc", "bc"), "");
    assert_eq!(node_basename("/bc", "bc"), "bc");
    assert_eq!(node_basename("a/bc", "bc"), "bc");
    assert_eq!(node_basename("b.jsonl.jsonl", ".jsonl"), "b.jsonl");
    assert_eq!(node_basename("b", ".jsonl"), "b");
    assert_eq!(node_basename("a/b/c.jsonl", ".jsonl"), "c");
    assert_eq!(node_basename("/foo/bar/", ".jsonl"), "bar");
    assert_eq!(node_basename("/", ".jsonl"), "");
}

#[test]
fn template_fills_original_markers_with_literal_values() {
    let template = "start {{CSS}} middle {{JS}} after {{JS}} end {{UNKNOWN}}";
    let replacement = "{{JS}} $$ $& $` $' $";
    assert_eq!(
        fill_template(template, [("{{CSS}}", replacement), ("{{JS}}", "{{CSS}}")]),
        "start {{JS}} $$ $& $` $' $ middle {{CSS}} after {{JS}} end {{UNKNOWN}}"
    );
}

#[test]
fn inline_script_neutralizes_html_markers_without_losing_case() {
    assert_eq!(
        escape_inline_script(r#"const s = "</ScRiPt><!--é</script";"#),
        r#"const s = "<\/ScRiPt>\x3C!--é<\/script";"#
    );
}

#[test]
fn output_path_uses_normalize_path_without_resolving() {
    let path = resolve_output_path(Some("../relative/out.html"), "session", ExportFormat::Html);
    assert_eq!(path, "../relative/out.html");
    assert_eq!(
        resolve_output_path(Some(""), "session", ExportFormat::Html),
        "kiana-session-session.html"
    );
    assert_eq!(
        resolve_output_path(None, "b.jsonl", ExportFormat::Html),
        "kiana-session-b.jsonl.html"
    );
}
