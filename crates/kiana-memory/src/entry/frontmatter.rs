use super::metadata;

/// 拆分 frontmatter 与正文。
pub(crate) fn split_frontmatter(text: &str) -> Result<(String, String), String> {
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return Err("empty file".into());
    };
    if first.trim_end_matches(['\r', '\n']) != "---" {
        return Err("missing opening `---`".into());
    }
    let mut header = String::new();
    let mut consumed = first.len();
    let mut closed = false;
    for line in lines {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.trim_end() == "---" {
            consumed += line.len();
            closed = true;
            break;
        }
        header.push_str(line);
        consumed += line.len();
    }
    if !closed {
        return Err("missing closing `---`".into());
    }
    let body = text[consumed..].to_string();
    Ok((header, body))
}

/// Parse canonical fields while accepting blank lines, comments and manually quoted values.
pub(crate) fn parse_fields(
    header: &str,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut map = std::collections::BTreeMap::new();
    for (index, raw_line) in header.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let Some(colon) = line.find(':') else {
            return Err(format!("expected `key: value` on line {}", index + 1));
        };
        let key = line[..colon].trim();
        let value = line[colon + 1..].trim();
        if key.is_empty() {
            return Err(format!("empty key on line {}", index + 1));
        }
        if !matches!(
            key,
            "id" | "name" | "description" | "type" | "revision" | "derived_from" | "source_key"
        ) && !metadata::is_metadata_field(key)
        {
            return Err(format!("unknown frontmatter field `{key}`"));
        }
        if map.contains_key(key) {
            return Err(format!("duplicate frontmatter field `{key}`"));
        }
        let parsed = if value.starts_with('"') {
            serde_json::from_str::<String>(value)
                .map_err(|error| format!("invalid quoted value for `{key}`: {error}"))?
        } else if let Some(quoted) = value.strip_prefix('\'') {
            let quoted = quoted
                .strip_suffix('\'')
                .ok_or_else(|| format!("unclosed quoted value for `{key}`"))?;
            quoted.replace("''", "'")
        } else {
            value.to_string()
        };
        map.insert(key.to_string(), parsed);
    }
    Ok(map)
}

pub(super) fn required_field(
    fields: &std::collections::BTreeMap<String, String>,
    key: &str,
) -> Result<String, String> {
    fields
        .get(key)
        .cloned()
        .ok_or_else(|| format!("missing frontmatter field `{key}`"))
}

pub(super) fn parse_string_array(value: &str) -> Result<Vec<String>, String> {
    let trimmed = value.trim();
    if trimmed.starts_with('[') {
        serde_json::from_str::<Vec<String>>(trimmed)
            .map_err(|error| format!("invalid derived_from array: {error}"))
    } else if trimmed.is_empty() {
        Ok(Vec::new())
    } else {
        Ok(vec![trimmed.to_string()])
    }
}
