use super::*;

#[test]
fn js_slice_matches_array_prototype_slice() {
    let items = ["a", "b", "c", "d"];
    assert_eq!(js_slice(&items, 0.0, None), vec!["a", "b", "c", "d"]);
    assert_eq!(js_slice(&items, 1.5, Some(4.5)), vec!["b", "c", "d"]);
    assert_eq!(js_slice(&items, 0.0, Some(-2.0)), vec!["a", "b"]);
    assert_eq!(js_slice(&items, -2.0, None), vec!["c", "d"]);
    assert_eq!(
        js_slice(&items, -100.0, Some(100.0)),
        vec!["a", "b", "c", "d"]
    );
    assert_eq!(js_slice(&items, 2.0, Some(1.0)), Vec::<&str>::new());
    assert_eq!(js_slice(&items, -2.0, Some(-1.0)), vec!["c"]);
}

#[test]
fn offset_truthiness_follows_js() {
    assert!(!js_truthy(0.0));
    assert!(!js_truthy(-0.0));
    assert!(!js_truthy(f64::NAN));
    assert!(js_truthy(-1.0));
    assert!(js_truthy(0.5));
}

#[test]
fn nan_limit_propagates_through_math_min_like_js() {
    // TS: `Math.min(startLine + limit, allLines.length)` 在 limit 为 NaN 时得 NaN，
    // `slice(startLine, NaN)` 为空数组，`userLimitedLines` 也是 NaN（不输出 more lines）。
    let items = ["a", "b", "c"];
    let start_line = 0.0;
    let end_line = js_math_min(start_line + f64::NAN, items.len() as f64);
    assert!(end_line.is_nan());
    let user_limited_lines = end_line - start_line;
    assert!(user_limited_lines.is_nan());
    assert!(js_slice(&items, start_line, Some(end_line)).is_empty());
    let within_file = start_line + user_limited_lines < items.len() as f64;
    assert!(!within_file);
    // Rust 的 `f64::min` 会错误地返回另一侧（这里不是 JS 语义）。
    assert_eq!((f64::NAN).min(3.0), 3.0);
}
