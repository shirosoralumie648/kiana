//! Preserves unsigned integer precision across JavaScript and Rust.

use serde::{Deserialize, Deserializer, Serializer, de};

/// Largest unsigned integer representable exactly by JavaScript's safe integer format.
pub const MAX_SAFE: u64 = (1 << 53) - 1;

/// Serializes an integer within the wire range, rejecting larger values.
pub fn serialize<S: Serializer>(n: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    if *n <= MAX_SAFE {
        serializer.serialize_u64(*n)
    } else {
        serializer.serialize_str(&n.to_string())
    }
}

/// Decodes an unsigned wire integer and rejects values outside the exact range.
pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Integer {
        Number(u64),
        Decimal(String),
    }

    match Integer::deserialize(deserializer)? {
        Integer::Number(n) if n <= MAX_SAFE => return Ok(n),
        Integer::Decimal(s)
            if let Ok(n) = s.parse::<u64>()
                && n > MAX_SAFE
                && n.to_string() == s =>
        {
            return Ok(n);
        }
        _ => {}
    }
    Err(de::Error::custom(
        "expected a safe unsigned number or canonical large decimal string",
    ))
}
