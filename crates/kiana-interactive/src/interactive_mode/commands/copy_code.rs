use std::borrow::Cow;

use kiana_ai::types::AssistantContentBlock;
use kiana_tui::components::select_list::{SelectItem, SelectList, SelectListLayoutOptions};
use kiana_tui::components::text_component::Text;
use kiana_tui::text::truncate_to_width;
use kiana_tui::tui::Container;
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};

use crate::display_text::escape_display_text;

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus, shared_component};

const MAX_RECENT_MESSAGES: usize = 160;
const MAX_RECENT_REPLIES: usize = 20;
const MAX_MARKDOWN_BYTES: usize = 1024 * 1024;
const MAX_CODE_BLOCKS: usize = 100;

struct CodeBlock {
    language: String,
    text: String,
}

fn fenced_code_blocks(source: &str, limit: usize) -> Vec<CodeBlock> {
    // The parser handles CRLF directly but needs LF for standalone CR separators.
    // Replace only those one-byte separators, so its ranges still address the source.
    let markdown = if source
        .as_bytes()
        .iter()
        .enumerate()
        .any(|(index, &byte)| byte == b'\r' && source.as_bytes().get(index + 1) != Some(&b'\n'))
    {
        let mut normalized = source.as_bytes().to_vec();
        for index in 0..normalized.len() {
            if normalized[index] == b'\r' && normalized.get(index + 1) != Some(&b'\n') {
                normalized[index] = b'\n';
            }
        }
        Cow::Owned(String::from_utf8(normalized).expect("only ASCII line endings were changed"))
    } else {
        Cow::Borrowed(source)
    };

    let mut blocks = Vec::new();
    let mut current = None;
    for (event, span) in Parser::new(markdown.as_ref()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                current = Some(CodeBlock {
                    language: info
                        .split([' ', '\t'])
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                    text: String::new(),
                });
            }
            Event::Text(text) => {
                if let Some(CodeBlock { text: code, .. }) = &mut current {
                    if span.is_empty() {
                        // CommonMark can consume part of a tab as container indentation.
                        code.push_str(text.as_ref());
                    } else {
                        let mut start = span.start;
                        // For CRLF, the range starts after CR and can span further LF lines.
                        if source.as_bytes().get(start) == Some(&b'\n')
                            && start > 0
                            && source.as_bytes()[start - 1] == b'\r'
                        {
                            start -= 1;
                        }
                        code.push_str(&source[start..span.end]);
                    }
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some(block) = current.take() {
                    blocks.push(block);
                    if blocks.len() == limit {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    blocks
}

fn set_copy_selection(
    list: &mut SelectList,
    mut blocks: Vec<String>,
    mut copy: impl FnMut(String) + 'static,
) {
    list.on_select = Some(Box::new(move |item| {
        let Ok(index) = item.value.parse::<usize>() else {
            return;
        };
        // Taking the list also prevents a duplicate write before deferred teardown.
        if let Some(text) = std::mem::take(&mut blocks).into_iter().nth(index) {
            copy(text);
        }
    }));
}

impl InteractiveMode {
    pub(super) fn show_copy_code_selector(&mut self) {
        let replies = self.session().agent().with_state(|state| {
            let mut bytes_left = MAX_MARKDOWN_BYTES;
            let mut replies = Vec::new();
            let assistants = state
                .messages
                .iter()
                .rev()
                .take(MAX_RECENT_MESSAGES)
                .filter_map(|message| message.as_assistant())
                .filter_map(|assistant| {
                    let text_blocks = || {
                        assistant.content.iter().filter_map(|block| match block {
                            AssistantContentBlock::Text(text) => Some(&text.text),
                            _ => None,
                        })
                    };
                    let size = text_blocks().map(String::len).sum::<usize>();
                    (size > 0).then_some((size, text_blocks()))
                });
            for (index, (size, text_blocks)) in assistants.take(MAX_RECENT_REPLIES).enumerate() {
                if size <= bytes_left {
                    replies.push((index + 1, text_blocks.cloned().collect::<Vec<_>>()));
                    bytes_left -= size;
                }
            }
            replies
        });

        let translator = self.inner.borrow().render_core_host.translator();
        let mut items = Vec::new();
        let mut blocks = Vec::new();
        for (reply, sources) in replies {
            let remaining = MAX_CODE_BLOCKS - blocks.len();
            if remaining == 0 {
                break;
            }
            // The transcript renders each text content block as its own Markdown document.
            let reply_blocks = sources
                .iter()
                .flat_map(|source| fenced_code_blocks(source, remaining))
                .take(remaining);
            for (index, block) in reply_blocks.enumerate() {
                let reply = reply.to_string();
                let ordinal = (index + 1).to_string();
                let origin =
                    translator.t("copyCode.origin", &[("reply", &reply), ("block", &ordinal)]);
                let language =
                    truncate_to_width(&escape_display_text(&block.language), 16, "…", false);
                let preview = block
                    .text
                    .split(['\r', '\n'])
                    .map(|line| line.trim_matches(' '))
                    .find(|line| !line.is_empty())
                    .map(escape_display_text)
                    .unwrap_or_else(|| translator.t("copyCode.empty", &[]));
                let preview = truncate_to_width(&preview, 58, "…", false);
                let label = if language.is_empty() {
                    format!("{origin} · {preview}")
                } else {
                    format!("{origin} · {language} · {preview}")
                };
                items.push(SelectItem::with_label(blocks.len().to_string(), label));
                blocks.push(block.text);
            }
        }
        if items.is_empty() {
            self.show_status(&translator.t("copyCode.none", &[]));
            return;
        }

        let title = translator.t("copyCode.title", &[]);
        let hint = translator.t("copyCode.hint", &[]);
        let status = translator.t("copyCode.copied", &[]);
        self.show_selector(move |mode, done| {
            let weak = mode.downgrade();
            let select_done = done.clone();
            let mut list = SelectList::new(
                items,
                6,
                kiana_tui::theme::get_select_list_theme(),
                SelectListLayoutOptions::default(),
            );
            set_copy_selection(&mut list, blocks, move |text| {
                select_done.finish();
                let weak = weak.clone();
                let status = status.clone();
                tokio::task::spawn_local(async move {
                    let result = kiana_core::clipboard::copy_to_clipboard(&text).await;
                    if let Some(inner) = weak.upgrade() {
                        let mut mode = InteractiveMode { inner };
                        match result {
                            Ok(()) => mode.show_status(&status),
                            Err(error) => mode.show_error(&error.to_string()),
                        }
                    }
                });
            });
            list.on_cancel = Some(Box::new(move || done.finish()));

            let mut container = Container::new();
            container.add_child(Box::new(Text::with_padding(title, 1, 0)));
            container.add_child(Box::new(list));
            container.add_child(Box::new(Text::with_padding(hint, 1, 0)));
            SelectorCreation {
                component: shared_component(container),
                focus: SelectorFocus::Child(1),
                dispose: None,
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use kiana_tui::tui::Component;

    use super::*;

    #[test]
    fn preserves_body_indentation_blank_lines_and_line_endings() {
        let source = "text\r\n\r\n````rust\r\n\r\n\tlet x = \"é\";  \n    ```\r\n\r\n````\r\n\r\n~~~text\rfin\r~~~";
        let blocks = fenced_code_blocks(source, 2);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].language, "rust");
        assert_eq!(blocks[0].text, "\r\n\tlet x = \"é\";  \n    ```\r\n\r\n");
        assert_eq!(blocks[1].text, "fin\r");
    }

    #[test]
    fn handles_nested_fences_and_ignores_indented_code_and_html() {
        let source = "    ```fake\n    sample\n\n<!--\n```fake\n\n-->\n\n> - ~~~py\r\n>     def fn():\r\n>       return 1\n>   ~~~\n\n  ```\n    x\n  \n  ```\n\n```\nEOF";
        let code: Vec<_> = fenced_code_blocks(source, 10)
            .into_iter()
            .map(|block| block.text)
            .collect();
        assert_eq!(code, ["  def fn():\r\n    return 1\n", "  x\n\n", "EOF"]);
    }

    #[test]
    fn preserves_controls_in_text_sent_to_clipboard() {
        let body = "\tprint('newest')\x1b\u{009b}אב\u{200d}\u{2069}\r\n";
        let source = format!("```py\u{202e}\r\n{body}```");
        let blocks: Vec<_> = fenced_code_blocks(&source, 1)
            .into_iter()
            .map(|block| block.text)
            .collect();
        let mut list = SelectList::new(
            vec![SelectItem::with_label("0", "escaped preview")],
            6,
            kiana_tui::components::select_list::SelectListTheme::plain(),
            SelectListLayoutOptions::default(),
        );
        let copied = Rc::new(RefCell::new(Vec::new()));
        let captured = Rc::clone(&copied);
        set_copy_selection(&mut list, blocks, move |text| {
            captured.borrow_mut().push(text)
        });
        list.handle_input("\r");
        assert_eq!(copied.borrow().as_slice(), [body]);
    }
}
