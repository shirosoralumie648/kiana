use serde_json::Value;

/// Maintainer-reviewed examples are registered here after an offline review.
/// An empty registry is intentional until a safe, stable built-in contract is approved.
const REVIEWED_EXAMPLES: &[(&str, u64, &str, &str)] = &[];

pub(super) fn reviewed(
    tool_name: &str,
    schema: &Value,
    remaining_bytes: &mut usize,
) -> Option<(u64, Value)> {
    const MAX_EXAMPLE_BYTES: usize = 512;
    let schema_text = kiana_json::stringify(schema);
    let (_, version, expected_schema, example_text) = REVIEWED_EXAMPLES
        .iter()
        .find(|(name, _, _, _)| *name == tool_name)?;
    if *expected_schema != schema_text || *version == 0 {
        return None;
    }
    let example: Value = serde_json::from_str(example_text).ok()?;
    let serialized = kiana_json::stringify(&example);
    if !example.is_object()
        || serialized.len() > MAX_EXAMPLE_BYTES
        || serialized.len() > *remaining_bytes
        || !kiana_ai::utils::validation::check_json_schema(schema, &example)
    {
        return None;
    }
    *remaining_bytes -= serialized.len();
    Some((*version, example))
}

#[cfg(test)]
pub(super) fn reviewed_fixture(
    tool_name: &str,
    schema: &Value,
    version: u64,
    example: Value,
    remaining_bytes: &mut usize,
) -> Option<(u64, Value)> {
    const MAX_EXAMPLE_BYTES: usize = 512;
    if version == 0 || tool_name.is_empty() {
        return None;
    }
    let serialized = kiana_json::stringify(&example);
    (example.is_object()
        && serialized.len() <= MAX_EXAMPLE_BYTES
        && serialized.len() <= *remaining_bytes
        && kiana_ai::utils::validation::check_json_schema(schema, &example))
    .then(|| {
        *remaining_bytes -= serialized.len();
        (version, example)
    })
}
