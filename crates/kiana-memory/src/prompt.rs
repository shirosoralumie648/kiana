use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

/// Keep memory text verbatim except where it could open or close a prompt boundary.
pub(crate) fn protect_memory_delimiters(text: &str) -> Cow<'_, str> {
    static DELIMITER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)</?memory-(?:context|summary)(?:[\s/>]|$)")
            .expect("the hard-coded memory delimiter pattern is valid")
    });
    DELIMITER.replace_all(text, |matched: &regex::Captures<'_>| {
        format!("&lt;{}", &matched[0][1..])
    })
}
