//! WP21 control-plane wire contracts and transport-independent reconciliation.

macro_rules! wire_enum {
    ($doc:literal, $name:ident { $($variant:ident => $wire:literal),+ $(,)? }) => {
        #[doc = $doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            $(#[serde(rename = $wire)] $variant),+
        }

        impl $name {
            /// All supported values in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Returns the stable string carried by the wire protocol.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire),+
                }
            }
        }
    };
}

pub mod commands;
pub mod envelope;
pub mod errors;
pub mod foreground;
pub mod framing;
pub mod hello;
pub mod partitions;
pub mod sanitize;

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// Current framing version of the v3 control protocol.
pub const TRANSPORT_VERSION: u32 = 1;
/// Current version of the v3 request, response, and event schema.
pub const SCHEMA_VERSION: u32 = 3;
/// Largest sequence value that can be carried as an exact JavaScript integer.
pub const MAX_SAFE_SEQ: u64 = 9_007_199_254_740_991;
/// Bundled manifest containing v3 wire strings and localization metadata.
pub const MANIFEST_JSON: &str = include_str!("../../../../protocol/manifest.json");

/// Returns the parsed protocol manifest, initialized on first access.
pub fn manifest() -> &'static serde_json::Value {
    static MANIFEST: OnceLock<serde_json::Value> = OnceLock::new();
    MANIFEST.get_or_init(|| serde_json::from_str(MANIFEST_JSON).expect("valid protocol manifest"))
}

/// An additive enum extension is preserved verbatim for unsupported-state rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WireState<T> {
    Known(T),
    UnsupportedState(String),
}

impl<T> WireState<T> {
    /// Reports whether the decoded wire state is unknown to this client.
    pub fn is_unsupported(&self) -> bool {
        matches!(self, Self::UnsupportedState(_))
    }

    /// Returns the localization key for an unrecognized wire state, if present.
    pub fn unsupported_label_key(&self) -> Option<&'static str> {
        self.is_unsupported().then_some("state.unsupported")
    }
}

impl<T> From<T> for WireState<T> {
    fn from(value: T) -> Self {
        Self::Known(value)
    }
}

pub(crate) fn safe_seq<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let seq = u64::deserialize(d)?;
    if seq > MAX_SAFE_SEQ {
        return Err(serde::de::Error::custom(
            "sequence is not a safe JSON integer",
        ));
    }
    Ok(seq)
}

pub(crate) fn serialize_seq<S: serde::Serializer>(seq: &u64, s: S) -> Result<S::Ok, S::Error> {
    if *seq > MAX_SAFE_SEQ {
        return Err(serde::ser::Error::custom(
            "sequence is not a safe JSON integer",
        ));
    }
    s.serialize_u64(*seq)
}

pub(crate) fn required_option<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(d)
}
