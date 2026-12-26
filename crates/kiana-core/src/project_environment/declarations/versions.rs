//! Version parsing and Node-style range matching for declarations.

pub(in crate::project_environment) type Version = [u32; 3];

fn parse_version_prefix(text: &str) -> Option<(Version, usize, usize)> {
    let bytes = text.as_bytes();
    let mut version = [0u32; 3];
    let mut fields = 0usize;
    let mut cursor = 0usize;
    while fields < 3 && cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
        let start = cursor;
        while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
            cursor += 1;
        }
        if cursor - start > 9 {
            return None;
        }
        version[fields] = text[start..cursor].parse().ok()?;
        fields += 1;
        if cursor < bytes.len()
            && bytes[cursor] == b'.'
            && cursor + 1 < bytes.len()
            && bytes[cursor + 1].is_ascii_digit()
        {
            cursor += 1;
        } else {
            break;
        }
    }
    (fields > 0).then_some((version, fields, cursor))
}

pub(in crate::project_environment) fn numeric_version(text: &str) -> Option<(Version, usize)> {
    let stripped = text
        .strip_prefix('v')
        .or_else(|| text.strip_prefix('V'))
        .unwrap_or(text);
    let (version, fields, consumed) = parse_version_prefix(stripped)?;
    (consumed == stripped.len()).then_some((version, fields))
}

pub(in crate::project_environment) fn find_version(text: &str) -> Option<(Version, usize)> {
    let bytes = text.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if !byte.is_ascii_digit() || (index > 0 && bytes[index - 1].is_ascii_digit()) {
            continue;
        }
        if let Some((version, fields, _)) = parse_version_prefix(&text[index..]) {
            return Some((version, fields));
        }
    }
    None
}

pub(in crate::project_environment) fn prefix_matches(
    installed: Version,
    requested: Version,
    fields: usize,
) -> bool {
    fields > 0 && fields <= 3 && installed[..fields] == requested[..fields]
}

fn bump_prefix(version: Version, fields: usize) -> Version {
    match fields {
        0 => [0, 0, 0],
        1 => [version[0].saturating_add(1), 0, 0],
        2 => [version[0], version[1].saturating_add(1), 0],
        _ => [version[0], version[1], version[2].saturating_add(1)],
    }
}

fn range_version(text: &str) -> Option<(Version, usize)> {
    let stripped = text.trim().trim_start_matches('v').trim_start_matches('V');
    let mut version = [0u32; 3];
    let mut fields = 0usize;
    for part in stripped.split('.') {
        if fields == 3 {
            return None;
        }
        if part == "*" || part.eq_ignore_ascii_case("x") {
            break;
        }
        if part.is_empty() || part.len() > 9 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        version[fields] = part.parse().ok()?;
        fields += 1;
    }
    (fields > 0).then_some((version, fields))
}

fn comparator_matches(installed: Version, token: &str) -> bool {
    if matches!(token, "*" | "x" | "X") {
        return true;
    }
    let (operator, rest) = [
        (">=", 2),
        ("<=", 2),
        (">", 1),
        ("<", 1),
        ("=", 1),
        ("^", 1),
        ("~", 1),
    ]
    .iter()
    .find_map(|(operator, len)| {
        token
            .starts_with(*operator)
            .then(|| (*operator, &token[*len..]))
    })
    .unwrap_or(("", token));
    let Some((version, fields)) = range_version(rest) else {
        return true;
    };
    match operator {
        "^" => {
            let upper = if version[0] > 0 {
                [version[0] + 1, 0, 0]
            } else if version[1] > 0 {
                [0, version[1] + 1, 0]
            } else {
                [0, 0, version[2] + 1]
            };
            installed >= version && installed < upper
        }
        "~" => {
            let upper = if fields >= 2 {
                [version[0], version[1] + 1, 0]
            } else {
                [version[0] + 1, 0, 0]
            };
            installed >= version && installed < upper
        }
        ">=" => installed >= version,
        ">" => {
            if fields < 3 {
                installed >= bump_prefix(version, fields)
            } else {
                installed > version
            }
        }
        "<=" => {
            if fields < 3 {
                installed < bump_prefix(version, fields)
            } else {
                installed <= version
            }
        }
        "<" => installed < version,
        "=" => {
            if fields < 3 {
                prefix_matches(installed, version, fields)
            } else {
                installed == version
            }
        }
        _ => prefix_matches(installed, version, fields),
    }
}

pub(in crate::project_environment) fn range_matches(installed: Version, range: &str) -> bool {
    let range = range.trim();
    if range.is_empty() || matches!(range, "*" | "x" | "X") {
        return true;
    }
    range.split("||").any(|part| {
        let part = part.trim();
        if part.is_empty() {
            return false;
        }
        if let Some((low, high)) = part.split_once(" - ") {
            let low = range_version(low);
            let high = range_version(high);
            return match (low, high) {
                (Some((low, _)), Some((high, high_fields))) => {
                    installed >= low
                        && if high_fields < 3 {
                            installed < bump_prefix(high, high_fields)
                        } else {
                            installed <= high
                        }
                }
                _ => true,
            };
        }
        part.split_whitespace()
            .all(|token| comparator_matches(installed, token))
    })
}
