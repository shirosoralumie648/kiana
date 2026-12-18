//! Verify file criteria inside the allowed workspace.

use super::*;

pub(super) fn evaluate_file_criterion(criterion: &str, root: Option<&Path>) -> CriterionResult {
    let prefix = if criterion.starts_with("file_written:") {
        "file_written:"
    } else {
        "file:"
    };
    let Some(file) = criterion.strip_prefix(prefix) else {
        return (
            "unchecked",
            "unsupported_criterion",
            "No deterministic check for this criterion".into(),
        );
    };
    // A JSON expectation can contain colons, slashes and CSV delimiters.
    // Only the path may be resolved against the checkout, and the literal
    // must reach the same evaluator used for the worker's terminal checks.
    let exact = match crate::acceptance::exact_json_spec(criterion) {
        Some(Ok(pair)) => Some(pair),
        Some(Err(message)) => return ("unchecked", "file_unverifiable", message.into()),
        None => None,
    };
    let trimmed = file.trim();
    let (file, mode, csv_columns_json) = if let Some((path, _)) = exact {
        (path, None, None)
    } else {
        let (file, csv) = if let Some((p, rest)) = trimmed.split_once(" csv-columns:") {
            (p.trim(), Some(rest.trim().to_owned()))
        } else if let Some((p, c)) = trimmed.split_once(":col=") {
            let cols: Vec<&str> = c.split(',').map(str::trim).collect();
            (p.trim(), Some(stringify(&json!(cols))))
        } else {
            (trimmed, None)
        };
        let (path, suffix) = [" exists", " non-empty", " json-valid"]
            .into_iter()
            .find_map(|suffix| file.strip_suffix(suffix).map(|path| (path, Some(suffix))))
            .unwrap_or((file, None));
        (path, suffix, csv)
    };
    let path = Path::new(file);
    let outside = || {
        (
            "unchecked",
            "path_outside_workdir",
            "Path must resolve inside the workspace".into(),
        )
    };
    if file.is_empty()
        || file.contains(['\\', ':'])
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return outside();
    }
    let Some(root) = root else {
        return (
            "unchecked",
            "workdir_unknown",
            "Workspace root is unknown".into(),
        );
    };
    let Ok(root) = root.canonicalize() else {
        return (
            "unchecked",
            "workdir_unavailable",
            "Workspace root cannot be resolved".into(),
        );
    };
    if !root.is_dir() {
        return (
            "unchecked",
            "workdir_unavailable",
            "Workspace root is not a directory".into(),
        );
    }
    let resolved = match resolve_criterion_file(&root, path) {
        Ok(path) => path,
        Err(failure) => return failure,
    };
    if exact.is_some() || csv_columns_json.is_some() || mode.is_some() || prefix == "file_written:"
    {
        let Some(relative) = resolved.strip_prefix(&root).ok().and_then(Path::to_str) else {
            return outside();
        };
        let criterion = if let Some((_, literal)) = exact {
            format!("file:{relative} json-exact:{literal}")
        } else if let Some(columns_json) = csv_columns_json {
            format!("file:{relative} csv-columns:{columns_json}")
        } else {
            format!("{prefix}{relative}{}", mode.unwrap_or_default())
        };
        let context = AcceptanceContext::new(root, &[]);
        if let Some(leaf) = evaluate_acceptance(&[criterion], &context)
            .leaves
            .into_iter()
            .next()
        {
            return if !leaf.checked {
                if leaf.detail.starts_with("refusing to follow symlink") {
                    return symlink_escape();
                }
                ("unchecked", "file_unverifiable", leaf.detail)
            } else if leaf.holds {
                ("holds", "file_verified", leaf.detail)
            } else {
                ("failed", "file_check_failed", leaf.detail)
            };
        }
    }
    (
        "holds",
        "file_exists",
        "Required regular file exists".into(),
    )
}

fn symlink_escape() -> CriterionResult {
    (
        "unchecked",
        "path_outside_workdir",
        "A symlink in the file path escapes the workspace or cannot be resolved".into(),
    )
}

fn resolve_criterion_file(root: &Path, path: &Path) -> Result<PathBuf, CriterionResult> {
    let mut resolved = root.to_owned();
    for part in path.components() {
        resolved.push(part);
        match resolved.canonicalize() {
            Ok(candidate) if candidate.starts_with(root) => resolved = candidate,
            Ok(_) => return Err(symlink_escape()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if resolved
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_symlink())
                {
                    return Err(symlink_escape());
                }
                return Err(("failed", "file_missing", "Required file is missing".into()));
            }
            Err(_) => {
                return Err((
                    "unchecked",
                    "file_unavailable",
                    "Required file cannot be inspected".into(),
                ));
            }
        }
    }
    if !resolved.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err((
            "failed",
            "not_regular_file",
            "Required path is not a regular file".into(),
        ));
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_expectation_is_data_and_never_part_of_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let value = r#"{"url":"https://example.org/hi","note":" csv-columns: :col=1","ok":true}"#;
        let criterion = format!("file:file name.json json-exact:{value}");
        let path = root.join("file name.json");
        std::fs::write(&path, value).unwrap();
        assert_eq!(evaluate_file_criterion(&criterion, Some(root)).0, "holds");
        std::fs::write(&path, value.replace("true", "false")).unwrap();
        let (decision, code, detail) = evaluate_file_criterion(&criterion, Some(root));
        assert_eq!((decision, code), ("failed", "file_check_failed"));
        assert!(!detail.contains("example.org"));
        assert_eq!(
            evaluate_file_criterion("file:file name.json json-valid", Some(root)).0,
            "holds"
        );
        assert_eq!(
            evaluate_file_criterion("file:missing json-exact:{", Some(root)).0,
            "unchecked"
        );
        assert_eq!(
            evaluate_file_criterion("file:../outside.json json-exact:{}", Some(root)).1,
            "path_outside_workdir"
        );
        assert_eq!(
            evaluate_file_criterion(&criterion, None).1,
            "workdir_unknown"
        );
    }
}
