pub(super) fn render_prompt(prompt: &str) -> Vec<u8> {
    prompt
        .replace(r"\036", "\x1e")
        .replace(r"\037", "\x1f")
        .into_bytes()
}

pub(super) fn find(bytes: &[u8], marker: &[u8]) -> Option<usize> {
    if marker.is_empty() {
        return None;
    }
    bytes.windows(marker.len()).position(|part| part == marker)
}

pub(super) struct Prompt {
    pub index: usize,
    pub length: usize,
    pub status: u8,
    pub command: u64,
}

pub(super) const PROMPT_FIELDS: usize = 25;

pub(super) fn find_prompt(bytes: &[u8], prefix: &[u8]) -> Option<Prompt> {
    bytes
        .windows(prefix.len())
        .enumerate()
        .filter(|(_, part)| *part == prefix)
        .find_map(|(index, _)| {
            let tail = &bytes[index + prefix.len()..];
            let end = tail
                .iter()
                .take(PROMPT_FIELDS)
                .position(|&byte| byte == 0x1f)?;
            let field = std::str::from_utf8(&tail[..end]).ok()?;
            let (status, command) = field.split_once(':')?;
            if !status
                .bytes()
                .chain(command.bytes())
                .all(|byte| byte.is_ascii_digit())
            {
                return None;
            }
            Some(Prompt {
                index,
                length: prefix.len() + end + 1,
                status: status.parse().ok()?,
                command: command.parse().ok()?,
            })
        })
}

pub(super) fn strip_marker(mut bytes: Vec<u8>, marker: &[u8]) -> Vec<u8> {
    let mut cursor = 0;
    let mut written = 0;
    while let Some(index) = find(&bytes[cursor..], marker) {
        bytes.copy_within(cursor..cursor + index, written);
        written += index;
        cursor += index + marker.len();
    }
    bytes.copy_within(cursor.., written);
    bytes.truncate(written + bytes.len() - cursor);
    bytes
}
