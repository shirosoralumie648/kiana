//! Narrow repository-relative write scopes and check shared writer conflicts.

use super::FleetError;

pub(crate) fn validate_scope(scope: &[String]) -> Result<(), FleetError> {
    for item in scope {
        let path = base(item);
        if item == "**" {
            continue;
        }
        if path.starts_with('~')
            || path.split('/').any(|part| {
                part.is_empty()
                    || part.trim() != part
                    || part.ends_with('.')
                    || part.chars().any(|ch| {
                        ch.is_control()
                            || matches!(ch, '\\' | ':' | '*' | '?' | '[' | ']' | '{' | '}')
                    })
            })
        {
            return Err(FleetError::Invalid(format!("invalid write scope {item:?}")));
        }
    }
    Ok(())
}

pub(crate) fn within(child: &[String], parent: &[String]) -> bool {
    child
        .iter()
        .all(|item| parent.iter().any(|allowed| covers(allowed, item)))
}

pub(super) fn overlaps(left: &[String], right: &[String]) -> bool {
    left.iter().any(|left| {
        right
            .iter()
            .any(|right| covers(left, right) || covers(right, left))
    })
}

fn base(scope: &str) -> &str {
    scope.strip_suffix("/**").unwrap_or(scope)
}

fn covers(parent: &str, child: &str) -> bool {
    if parent == "**" || parent == child {
        return true;
    }
    parent.ends_with("/**")
        && base(child)
            .strip_prefix(base(parent))
            .is_some_and(|suffix| suffix.starts_with('/'))
}
