//! Public, opaque metadata for the append-only backup API. Clients authenticate
//! the same fields as associated data. Only a device with the recovery key
//! can turn an object or a stream identifier back into personal information.
use serde::{Deserialize, Serialize};

pub const MAGIC: &[u8; 4] = b"KBA1";
pub const NONCE_SIZE: usize = 12;
pub const OVERHEAD: usize = MAGIC.len() + NONCE_SIZE + 16;
pub const MAX_CHUNK: usize = 256 * 1024;
pub const MAX_STREAM: u64 = 128 * 1024 * 1024;
pub const ZERO: &str = "0000000000000000000000000000000000000000000000000000000000000000";
pub const HEADERS: [&str; 5] = [
    "x-kiana-vault",
    "x-kiana-project",
    "x-kiana-previous",
    "x-kiana-tag",
    "x-kiana-final",
];

pub fn opaque(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Head {
    pub vault: String,
    pub stream: String,
    pub project: String,
    pub tag: String,
    pub parts: u32,
    /// Number of contiguous parts up to the most recent complete snapshot.
    pub committed: u32,
    pub length: u64,
    pub updated_at: u64,
}

impl Head {
    pub fn valid(&self) -> bool {
        [self.vault.as_str(), &self.project, &self.stream, &self.tag]
            .into_iter()
            .all(opaque)
            && self.parts > 0
            && self.committed <= self.parts
            && u64::from(self.parts) <= self.length
            && self.length <= MAX_STREAM
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Listing {
    pub items: Vec<Head>,
    pub more: bool,
}

/// The tag is a keyed commitment to the plaintext up to the end of this part.
/// It lets a client recover after losing the response to a successful write.
#[derive(Clone, Debug)]
pub struct Part {
    pub vault: String,
    pub project: String,
    pub stream: String,
    pub index: u32,
    pub previous: String,
    pub tag: String,
    pub complete: bool,
}
impl Part {
    pub fn values(&self) -> [&str; 5] {
        [
            &self.vault,
            &self.project,
            &self.previous,
            &self.tag,
            if self.complete { "1" } else { "0" },
        ]
    }
    pub fn valid(&self) -> bool {
        opaque(&self.stream)
            && self.values()[..4].iter().all(|s| opaque(s))
            && self.tag != ZERO
            && (self.index == 0) == (self.previous == ZERO)
            && u64::from(self.index) < MAX_STREAM
    }
    pub fn from_headers(
        stream: &str,
        index: u32,
        read: impl Fn(&str) -> Option<String>,
    ) -> Option<Self> {
        let [vault, project, previous, tag, complete] = HEADERS.map(read);
        let part = Self {
            vault: vault?,
            project: project?,
            stream: stream.to_owned(),
            index,
            previous: previous?,
            tag: tag?,
            complete: match complete?.as_str() {
                "1" => true,
                "0" => false,
                _ => return None,
            },
        };
        part.valid().then_some(part)
    }
    pub fn path(&self) -> String {
        format!("/api/backups/{}/{}", self.stream, self.index)
    }
    pub fn aad(&self) -> Vec<u8> {
        // All values except the decimal index have fixed lengths.
        format!(
            "KBA1/{}/{}/{}",
            self.stream,
            self.index,
            self.values().join("/")
        )
        .into_bytes()
    }
}

pub fn valid_object(data: &[u8]) -> bool {
    data.starts_with(MAGIC) && data.len() > OVERHEAD && data.len() <= MAX_CHUNK + OVERHEAD
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn part_addresses_and_commit_boundaries_are_authenticated() {
        let name = "e".repeat(64);
        let p = Part {
            stream: name.clone(),
            index: 0,
            vault: name.clone(),
            project: name.clone(),
            previous: ZERO.into(),
            tag: name,
            complete: false,
        };
        assert!(p.valid());
        let values = p.values();
        let read = |key: &str| {
            HEADERS
                .iter()
                .position(|h| *h == key)
                .map(|idx| values[idx].to_string())
        };
        let mut restored = Part::from_headers(&p.stream, 0, read).unwrap();
        assert_eq!(p.aad(), restored.aad());
        restored.complete = true;
        assert_ne!(p.aad(), restored.aad());
        assert!(Part::from_headers(&p.stream, 1, read).is_none());
        assert!(Part::from_headers("../session", 0, read).is_none());
    }
}
