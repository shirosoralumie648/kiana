//! 工作表 XML 的轻量标签扫描器：只找跨度，不做 DOM 往返。

pub(super) struct Tag {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) name: String,
    pub(super) attrs: Vec<(String, String)>,
    pub(super) self_closing: bool,
}

impl Tag {
    pub(super) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str())
    }
}

pub(super) struct ElementSpan {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) inner_start: usize,
    pub(super) inner_end: usize,
    pub(super) self_closing: bool,
}

pub(super) struct RowSpan {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) row: u32,
    pub(super) inner_start: usize,
    pub(super) inner_end: usize,
    pub(super) self_closing: bool,
}

pub(super) struct CellSpan {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) col: u32,
    pub(super) attrs: Vec<(String, String)>,
}

pub(super) fn scan_rows(inner: &str) -> Vec<RowSpan> {
    let mut rows = Vec::new();
    let mut cursor = 0usize;
    let mut sequence = 0u32;
    while let Some(relative) = inner[cursor..].find('<') {
        let start = cursor + relative;
        if inner[start..].starts_with("<!--") {
            cursor = skip_comment(inner, start);
            continue;
        }
        let Some(tag) = parse_tag(inner, start) else {
            cursor = start + 1;
            continue;
        };
        if tag.name != "row" {
            cursor = tag.end;
            continue;
        }
        sequence += 1;
        let row = tag
            .attr("r")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(sequence);
        if tag.self_closing {
            rows.push(RowSpan {
                start,
                end: tag.end,
                row,
                inner_start: tag.end,
                inner_end: tag.end,
                self_closing: true,
            });
            cursor = tag.end;
        } else {
            let Some(close) = find_close_tag(inner, "row", tag.end) else {
                break;
            };
            let Some(close_end) = close_end(inner, close) else {
                break;
            };
            rows.push(RowSpan {
                start,
                end: close_end,
                row,
                inner_start: tag.end,
                inner_end: close,
                self_closing: false,
            });
            cursor = close_end;
        }
    }
    rows
}

pub(super) fn scan_cells(row_inner: &str) -> Vec<CellSpan> {
    let mut cells = Vec::new();
    let mut cursor = 0usize;
    let mut last_col = 0u32;
    while let Some(relative) = row_inner[cursor..].find('<') {
        let start = cursor + relative;
        if row_inner[start..].starts_with("<!--") {
            cursor = skip_comment(row_inner, start);
            continue;
        }
        let Some(tag) = parse_tag(row_inner, start) else {
            cursor = start + 1;
            continue;
        };
        if tag.name != "c" {
            cursor = tag.end;
            continue;
        }
        let col = tag
            .attr("r")
            .and_then(crate::office::xlsx::parse_cell_ref)
            .map(|(_, col)| col)
            .unwrap_or(last_col + 1);
        last_col = col;
        let end = if tag.self_closing {
            tag.end
        } else {
            let Some(close) = find_close_tag(row_inner, "c", tag.end) else {
                break;
            };
            let Some(close_end) = close_end(row_inner, close) else {
                break;
            };
            close_end
        };
        cells.push(CellSpan {
            start,
            end,
            col,
            attrs: tag.attrs,
        });
        cursor = end;
    }
    cells
}

pub(super) fn parse_tag(text: &str, start: usize) -> Option<Tag> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'<') {
        return None;
    }
    let mut index = start + 1;
    let name_start = index;
    while index < bytes.len() && !is_name_end(bytes[index]) {
        index += 1;
    }
    if index == name_start {
        return None;
    }
    let name = text[name_start..index].to_string();
    let mut attrs = Vec::new();
    loop {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            return None;
        }
        if bytes[index] == b'>' {
            return Some(Tag {
                start,
                end: index + 1,
                name,
                attrs,
                self_closing: false,
            });
        }
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'>') {
            return Some(Tag {
                start,
                end: index + 2,
                name,
                attrs,
                self_closing: true,
            });
        }
        if bytes[index] == b'/' {
            return None;
        }
        let attr_start = index;
        while index < bytes.len()
            && bytes[index] != b'='
            && !bytes[index].is_ascii_whitespace()
            && bytes[index] != b'>'
            && bytes[index] != b'/'
        {
            index += 1;
        }
        let attr_name = text[attr_start..index].to_string();
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if bytes.get(index) == Some(&b'=') {
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            let quote = *bytes.get(index)?;
            if quote != b'"' && quote != b'\'' {
                return None;
            }
            index += 1;
            let value_start = index;
            while index < bytes.len() && bytes[index] != quote {
                index += 1;
            }
            let value = text[value_start..index].to_string();
            index += 1;
            attrs.push((attr_name, value));
        } else {
            attrs.push((attr_name, String::new()));
        }
    }
}

fn is_name_end(byte: u8) -> bool {
    byte.is_ascii_whitespace() || byte == b'>' || byte == b'/'
}

fn skip_comment(text: &str, start: usize) -> usize {
    match text[start..].find("-->") {
        Some(offset) => start + offset + 3,
        None => text.len(),
    }
}

fn find_close_tag(text: &str, name: &str, from: usize) -> Option<usize> {
    let mut search = from;
    while let Some(relative) = text[search..].find("</") {
        let pos = search + relative;
        let rest = &text[pos + 2..];
        if rest.starts_with(name) {
            let after = rest.as_bytes().get(name.len()).copied();
            if matches!(
                after,
                Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')
            ) {
                return Some(pos);
            }
        }
        search = pos + 2;
    }
    None
}

fn close_end(text: &str, close: usize) -> Option<usize> {
    text[close..].find('>').map(|offset| close + offset + 1)
}

pub(super) fn find_element(text: &str, name: &str, from: usize) -> Option<ElementSpan> {
    let mut cursor = from;
    while let Some(relative) = text[cursor..].find('<') {
        let start = cursor + relative;
        if text[start..].starts_with("<!--") {
            cursor = skip_comment(text, start);
            continue;
        }
        let Some(tag) = parse_tag(text, start) else {
            cursor = start + 1;
            continue;
        };
        if tag.name == name {
            if tag.self_closing {
                return Some(ElementSpan {
                    start,
                    end: tag.end,
                    inner_start: tag.end,
                    inner_end: tag.end,
                    self_closing: true,
                });
            }
            let close = find_close_tag(text, name, tag.end)?;
            let end = close_end(text, close)?;
            return Some(ElementSpan {
                start,
                end,
                inner_start: tag.end,
                inner_end: close,
                self_closing: false,
            });
        }
        cursor = tag.end;
    }
    None
}
