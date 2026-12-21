//! Listing stays inside one scope. Estimate text a chunk at a time so
//! opening /context does not load a multi-megabyte command log at once.
use super::*;

impl OutputArchive {
    fn references(&self) -> impl Iterator<Item = (String, String, String)> + '_ {
        self.store
            .list()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|name| {
                let (id, source) = name.strip_suffix(".log")?.split_once('.')?;
                let tail = id.strip_prefix(&self.scope)?.strip_prefix('-')?;
                let original = if let Some(original) = tail.strip_prefix("r-") {
                    if restored_id(&self.scope, original)?.as_str() != id {
                        return None;
                    }
                    original
                } else {
                    if tail.len() != 32 || !tail.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return None;
                    }
                    id
                };
                if !source
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                {
                    return None;
                }
                Some((
                    id.to_owned(),
                    format!("{ARTIFACT_SCHEME}{original}"),
                    source.to_string(),
                ))
            })
    }

    pub fn has_entries(&self) -> bool {
        self.references().next().is_some()
    }

    pub fn inventory(&self) -> Vec<(String, String, u64)> {
        self.references()
            .filter_map(|(id, uri, source)| {
                let mut offset = 0;
                let mut tokens = 0u64;
                let size = self.store.resolve(&id).ok()?.bytes;
                while offset < size {
                    let chunk = self.store.read_range_bytes(&id, offset, 65536).ok()?;
                    let text = match std::str::from_utf8(&chunk) {
                        Ok(text) => text,
                        Err(err) if err.error_len().is_none() => {
                            std::str::from_utf8(&chunk[..err.valid_up_to()]).ok()?
                        }
                        Err(_) => return None,
                    };
                    if text.is_empty() {
                        return None;
                    }
                    tokens = tokens.saturating_add(estimate_plain_text_tokens(text));
                    offset += text.len() as u64;
                }
                Some((uri, source, tokens))
            })
            .collect()
    }
}
