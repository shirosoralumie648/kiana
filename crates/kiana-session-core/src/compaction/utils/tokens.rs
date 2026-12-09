//! Selects a text prefix that fits the supplied token budget.

use kiana_ai::utils::estimate::estimate_text_tokens;

/// Find the longest UTF-8 prefix that stays within the shared token estimate.
/// The estimate is monotonic because each code point contributes a nonnegative cost.
pub(crate) fn prefix_within_tokens(text: &str, budget: u64) -> &str {
    let (mut low, mut high) = (0, text.len());
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let prefix = &text[..text.floor_char_boundary(mid)];
        if estimate_text_tokens(prefix) <= budget {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    &text[..text.floor_char_boundary(low)]
}
