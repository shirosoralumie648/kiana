use super::content_digest;

/// 生成跨平台的稳定 slug。保留 ASCII 词干，非 ASCII 标题追加 8 位摘要。
/// 输出只含 `[a-z0-9-]`，最多 48 字符，实际重名由 store 分配数字后缀。
pub fn slugify(name: &str) -> String {
    const MAX_LENGTH: usize = 48;
    const HASH_LENGTH: usize = 8;
    let has_non_ascii = name.chars().any(|ch| !ch.is_ascii() && !ch.is_whitespace());
    let max_stem = if has_non_ascii {
        MAX_LENGTH - HASH_LENGTH - 1
    } else {
        MAX_LENGTH
    };
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= max_stem {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("memory");
    }
    if has_non_ascii {
        let digest = content_digest(name.as_bytes());
        out.push('-');
        out.push_str(&digest[..HASH_LENGTH]);
    } else if matches!(out.as_str(), "con" | "prn" | "aux" | "nul")
        || matches!(
            out.as_bytes(),
            [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
        )
    {
        // Windows reserves device basenames even with the `.md` extension.
        out.insert_str(0, "memory-");
    }
    out
}
