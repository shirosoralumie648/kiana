//! 分享文档的 Markdown / HTML 渲染。
//!
//! HTML 只做最小转义和结构映射：段落内的换行按 HTML 空白规则折叠为空格。

use super::ShareFormat;

pub(super) fn render_document(masked_content: &str, format: ShareFormat) -> String {
    match format {
        ShareFormat::Markdown => masked_content.to_string(),
        ShareFormat::Html => html_document(masked_content),
    }
}

fn html_document(masked_content: &str) -> String {
    let body = markdown_to_html(masked_content);
    let mut html = String::new();
    html.push_str("<!doctype html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html.push_str("<title>Kiana 分享</title>\n<style>\n");
    html.push_str(":root { color-scheme: light dark; }\n");
    html.push_str("body { margin: 0 auto; padding: 1.25rem; max-width: 46rem; font-family: system-ui, -apple-system, \"Segoe UI\", sans-serif; line-height: 1.6; }\n");
    html.push_str("h1 { font-size: 1.4rem; }\n");
    html.push_str("h2 { font-size: 1.05rem; margin-top: 1.5rem; }\n");
    html.push_str(
        "pre { overflow-x: auto; padding: 0.75rem; border-radius: 0.5rem; background: #f3f3f3; }\n",
    );
    html.push_str("code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }\n");
    html.push_str("@media (prefers-color-scheme: dark) { pre { background: #222; } }\n");
    html.push_str("</style>\n</head>\n<body>\n<main>\n");
    html.push_str(&body);
    html.push_str("</main>\n</body>\n</html>\n");
    html
}

fn markdown_to_html(text: &str) -> String {
    fn flush_paragraph(html: &mut String, paragraph: &mut String) {
        if paragraph.is_empty() {
            return;
        }
        html.push_str("<p>");
        html.push_str(&escape_html(paragraph));
        html.push_str("</p>\n");
        paragraph.clear();
    }

    let mut html = String::new();
    let mut in_code = false;
    let mut code = String::new();
    let mut paragraph = String::new();

    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            flush_paragraph(&mut html, &mut paragraph);
            if in_code {
                html.push_str("<pre><code>");
                html.push_str(&escape_html(&code));
                html.push_str("</code></pre>\n");
                code.clear();
                in_code = false;
            } else {
                in_code = true;
            }
            continue;
        }
        if in_code {
            code.push_str(line);
            code.push('\n');
            continue;
        }
        if let Some(heading) = line.strip_prefix("# ") {
            flush_paragraph(&mut html, &mut paragraph);
            html.push_str("<h1>");
            html.push_str(&escape_html(heading));
            html.push_str("</h1>\n");
            continue;
        }
        if let Some(heading) = line.strip_prefix("## ") {
            flush_paragraph(&mut html, &mut paragraph);
            html.push_str("<h2>");
            html.push_str(&escape_html(heading));
            html.push_str("</h2>\n");
            continue;
        }
        if line.trim().is_empty() {
            flush_paragraph(&mut html, &mut paragraph);
            continue;
        }
        if !paragraph.is_empty() {
            paragraph.push('\n');
        }
        paragraph.push_str(line);
    }
    flush_paragraph(&mut html, &mut paragraph);
    if in_code {
        html.push_str("<pre><code>");
        html.push_str(&escape_html(&code));
        html.push_str("</code></pre>\n");
    }
    html
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}
