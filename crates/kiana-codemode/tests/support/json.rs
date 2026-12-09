/// Exercise a type's Serde implementation byte for byte in protocol fixtures.
pub(crate) fn serialize_json(value: &impl serde::Serialize) -> serde_json::Result<String> {
    let mut bytes = Vec::new();
    serde_json::to_writer(&mut bytes, value)?;
    Ok(String::from_utf8(bytes).expect("Serde JSON emits UTF-8"))
}
