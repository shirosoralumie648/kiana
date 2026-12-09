use std::sync::{Arc, Mutex};

use kiana_core::syntax_highlight::{
    HighlightOptions, HighlightTheme, highlight, supports_language,
};

use super::{Theme, ThemeColor, chalk_wrap, current_theme, lock};

// Keep the wrapper within the scanner's input budget before initializing its language catalogue.
const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;
const MAX_HIGHLIGHT_LINES: usize = 10_000;
const MAX_HIGHLIGHT_LINE_BYTES: usize = 4 * 1024;

type CliHighlightCache = Mutex<Option<(Arc<Theme>, HighlightTheme)>>;
static CLI_HIGHLIGHT_CACHE: CliHighlightCache = Mutex::new(None);

fn build_cli_highlight_theme(theme: &Arc<Theme>) -> HighlightTheme {
    let colors = [
        ("default", ThemeColor::MdCodeBlock),
        ("keyword", ThemeColor::SyntaxKeyword),
        ("built_in", ThemeColor::SyntaxType),
        ("literal", ThemeColor::SyntaxNumber),
        ("number", ThemeColor::SyntaxNumber),
        ("regexp", ThemeColor::SyntaxString),
        ("string", ThemeColor::SyntaxString),
        ("subst", ThemeColor::Text),
        ("comment", ThemeColor::SyntaxComment),
        ("doctag", ThemeColor::SyntaxComment),
        ("meta", ThemeColor::Muted),
        ("function", ThemeColor::SyntaxFunction),
        ("title", ThemeColor::SyntaxFunction),
        ("class", ThemeColor::SyntaxType),
        ("type", ThemeColor::SyntaxType),
        ("tag", ThemeColor::SyntaxPunctuation),
        ("name", ThemeColor::SyntaxKeyword),
        ("attr", ThemeColor::SyntaxVariable),
        ("variable", ThemeColor::SyntaxVariable),
        ("params", ThemeColor::SyntaxVariable),
        ("operator", ThemeColor::SyntaxOperator),
        ("punctuation", ThemeColor::SyntaxPunctuation),
        ("addition", ThemeColor::ToolDiffAdded),
        ("deletion", ThemeColor::ToolDiffRemoved),
    ];
    let mut highlight_theme = HighlightTheme::with_capacity(colors.len() + 3);
    for (scope, color) in colors {
        let theme = Arc::clone(theme);
        highlight_theme.insert(
            scope.to_owned(),
            Arc::new(move |text| colorize_span(&theme, color, text)),
        );
    }
    for (scope, open, close) in [
        ("emphasis", "\x1b[3m", "\x1b[23m"),
        ("strong", "\x1b[1m", "\x1b[22m"),
        ("link", "\x1b[4m", "\x1b[24m"),
    ] {
        highlight_theme.insert(
            scope.to_owned(),
            Arc::new(move |text| chalk_wrap(open, close, text)),
        );
    }
    highlight_theme
}

fn colorize_span(theme: &Theme, color: ThemeColor, text: &str) -> String {
    if !text.contains('\n') {
        return theme.fg(color, text);
    }
    let mut colored = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (content, newline) = if let Some(content) = line.strip_suffix("\r\n") {
            (content, "\r\n")
        } else if let Some(content) = line.strip_suffix('\n') {
            (content, "\n")
        } else {
            (line, "")
        };
        if !content.is_empty() {
            colored.push_str(&theme.fg(color, content));
        }
        colored.push_str(newline);
    }
    colored
}

fn get_cli_highlight_theme(theme: &Arc<Theme>) -> HighlightTheme {
    let mut cache = lock(&CLI_HIGHLIGHT_CACHE);
    if let Some((cached_theme, highlight_theme)) = cache.as_ref()
        && Arc::ptr_eq(cached_theme, theme)
    {
        return highlight_theme.clone();
    }
    let built = build_cli_highlight_theme(theme);
    *cache = Some((Arc::clone(theme), built.clone()));
    built
}

fn fits_highlight_budget(code: &str) -> bool {
    code.len() <= MAX_HIGHLIGHT_BYTES
        && code.split('\n').enumerate().all(|(index, line)| {
            index < MAX_HIGHLIGHT_LINES && line.len() <= MAX_HIGHLIGHT_LINE_BYTES
        })
}

/// Highlights a code block using one snapshot of the current theme. Unrecognized languages and
/// inputs beyond the scanner's budget keep their original lines with the `mdCodeBlock` color.
pub fn highlight_code(code: &str, lang: Option<&str>) -> Vec<String> {
    let Some(theme) = current_theme() else {
        return code.split('\n').map(str::to_owned).collect();
    };
    let Some(language) = lang
        .filter(|name| !name.is_empty() && fits_highlight_budget(code) && supports_language(name))
    else {
        return code
            .split('\n')
            .map(|line| theme.fg(ThemeColor::MdCodeBlock, line))
            .collect();
    };
    let options = HighlightOptions {
        language: Some(language.to_owned()),
        ignore_illegals: true,
        language_subset: None,
        theme: get_cli_highlight_theme(&theme),
    };
    highlight(code, &options)
        .split('\n')
        .map(str::to_owned)
        .collect()
}
