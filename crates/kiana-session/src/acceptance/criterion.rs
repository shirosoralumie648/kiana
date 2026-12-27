//! Parse the same leaf shape for preflight and evidence evaluation.
//! Preflight is lexical only. It must never open a file in the PM directory.
use super::*;

enum Check<'a> {
    File(&'a str, FileMode<'a>, AcceptanceFamily),
    Tests(&'a str),
    RunAnswered,
    Invalid(AcceptanceFamily, &'static str),
}

fn parse(criterion: &str) -> Check<'_> {
    use AcceptanceFamily::*;
    if kiana_protocol::mesh_sync::relay::work::is_run_answered_criterion(criterion) {
        return Check::RunAnswered;
    }
    if let Some(rest) = strip_prefix_ci(criterion, "file_written:") {
        return Check::File(rest.trim(), FileMode::Written, FileWritten);
    }
    if let Some(rest) = strip_prefix_ci(criterion, "file:") {
        let rest = rest.trim();
        if let Some(spec) = exact_json_spec(criterion) {
            return match spec {
                Ok((path, expected)) => {
                    Check::File(path, FileMode::Json(Some(expected)), FileJsonExact)
                }
                Err(detail) => Check::Invalid(FileJsonExact, detail),
            };
        }
        for (suffix, mode, family) in [
            ("exists", FileMode::Exists, FileExists),
            ("non-empty", FileMode::NonEmpty, FileNonEmpty),
            ("json-valid", FileMode::Json(None), FileJsonValid),
        ] {
            if let Some(path) = strip_suffix_word_ci(rest, suffix) {
                return Check::File(path.trim(), mode, family);
            }
        }
        if let Some(index) = rest.to_ascii_lowercase().rfind(" csv-columns:") {
            let path = rest[..index].trim();
            let columns = &rest[index + " csv-columns:".len()..];
            return Check::File(path, FileMode::CsvColumns(columns.trim()), FileCsvColumns);
        }
        return Check::Invalid(Undecidable, "unrecognized file criterion");
    }
    if let Some(command) = strip_prefix_ci(criterion, "tests_passed:") {
        return Check::Tests(command.trim());
    }
    Check::Invalid(Undecidable, "no deterministic check for this criterion")
}

/// Describe a frozen check using exactly the evaluator's grammar without
/// opening its target. Review surfaces must not run code or read the checkout.
pub(crate) fn criterion_target(criterion: &str) -> Option<(AcceptanceFamily, &str, Option<&str>)> {
    if !portable_criterion(criterion) {
        return None;
    }
    match parse(criterion.trim()) {
        Check::File(path, mode, family) => Some((
            family,
            path,
            match mode {
                FileMode::Json(Some(value)) | FileMode::CsvColumns(value) => Some(value),
                _ => None,
            },
        )),
        Check::Tests(command) => Some((AcceptanceFamily::TestsPassed, command, None)),
        Check::RunAnswered => None,
        Check::Invalid(..) => None,
    }
}

/// A reusable team contract cannot depend on a machine-specific absolute path.
pub(crate) fn portable_criterion(criterion: &str) -> bool {
    if criterion.contains(['\n', '\r', '\0']) {
        return false;
    }
    match parse(criterion.trim()) {
        Check::File(path, mode, _) => {
            let relative = path.replace('\\', "/");
            let path = Path::new(&relative);
            !relative.contains(':')
                && path
                    .components()
                    .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
                && path.file_name().is_some()
                && !matches!(mode, FileMode::CsvColumns(spec) if parse_columns_spec(spec).is_none())
        }
        Check::Tests(command) => !command.is_empty(),
        Check::RunAnswered => true,
        Check::Invalid(..) => false,
    }
}

pub(super) fn evaluate_leaf(criterion: &str, context: &AcceptanceContext<'_>) -> AcceptanceLeaf {
    let mut leaf = AcceptanceLeaf {
        criterion: bound_detail(criterion, 512),
        family: AcceptanceFamily::Undecidable,
        checked: false,
        holds: false,
        detail: String::new(),
    };
    match parse(criterion) {
        Check::File(path, mode, family) => {
            leaf.family = family;
            evaluate_file(path, mode, context, &mut leaf);
        }
        Check::Tests(command) => {
            leaf.family = AcceptanceFamily::TestsPassed;
            evaluate_tests_passed(command, context, &mut leaf);
        }
        Check::RunAnswered => {
            use kiana_protocol::mesh_sync::relay::work::answer_text_holds;
            leaf.family = AcceptanceFamily::RunAnswered;
            match context.answer {
                None => {
                    leaf.detail = "Run produced no final answer to verify".into();
                }
                Some(value) => {
                    leaf.checked = true;
                    leaf.holds = answer_text_holds(Some(value)).unwrap_or(false);
                    leaf.detail = if leaf.holds {
                        "Run succeeded with a non-empty answer".into()
                    } else {
                        "Run answer was empty".into()
                    };
                }
            }
        }
        Check::Invalid(family, detail) => {
            leaf.family = family;
            leaf.detail = detail.into();
        }
    }
    leaf
}
