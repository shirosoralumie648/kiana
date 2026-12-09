use std::fs;

use serde_json::json;

use super::super::tests::TempDir;
use super::*;

#[test]
fn groups_search_lines_with_byte_spans_and_honors_ignore_with_a_glob() {
    let temp = TempDir::new();
    let root = temp.path();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(
        root.join(".gitignore"),
        "ignored.txt\n/sub/*.txt\n!/sub/keep.txt\n",
    )
    .unwrap();
    for (path, text) in [
        ("a.txt", "θ NeedLE needle\r\nNEEDLE\r\n"),
        ("sub/keep.txt", "Needle\n"),
        ("sub/skip.txt", "Needle\n"),
        ("a.rs", "Needle\n"),
        ("ignored.txt", "Needle\n"),
        (".hidden.txt", "Needle\n"),
    ] {
        fs::write(root.join(path), text).unwrap();
    }

    let query = "q=needl[e]&regex=true&glob=**%2F*.txt&limit=3";
    let expect = json!([
        {"path": "a.txt", "matches": [
            {"line":1,"col":4,"preview":"θ NeedLE needle","submatches":[{"start":3,"end":9},{"start":10,"end":16}]},
            {"line":2,"col":1,"preview":"NEEDLE","submatches":[{"start":0,"end":6}]}
        ]},
        {"path": "sub/keep.txt", "matches": [
            {"line":1,"col":1,"preview":"Needle","submatches":[{"start":0,"end":6}]}
        ]}
    ]);
    assert_eq!(search(root, Some(query)).unwrap(), expect);
    let mut rows = BTreeMap::<String, Vec<LineMatch>>::new();
    let options = SearchQuery::parse(Some(query)).unwrap();
    let path_matches = pattern::glob(&options.glob, false).unwrap();
    fallback::search(root, &options, path_matches, |path, row| {
        rows.entry(path).or_default().push(row);
        Ok(true)
    })
    .unwrap();
    let fallback = json!(
        rows.into_iter()
            .map(|(path, matches)| FileMatches { path, matches })
            .collect::<Vec<_>>()
    );
    assert_eq!(fallback, expect);
    assert_eq!(
        search(root, Some("q=needle&case=true&limit=1")).unwrap()[0]["path"],
        "a.txt"
    );
    assert_eq!(
        search(root, Some("q=needl[e]&regex=true&glob=*.txt&limit=1")).unwrap()[0]["matches"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn invalid_regex_glob_and_limit_are_parameters_errors() {
    let temp = TempDir::new();
    for query in [
        "q=%5B&regex=true",
        "q=anything&glob=%5B",
        "q=anything&limit=0",
        "q=a&case=true&case=true",
    ] {
        let error = search(temp.path(), Some(query)).unwrap_err();
        assert_eq!(error.status, StatusCode::BAD_REQUEST, "{query}");
    }
    assert!(pattern::content("[", true, false).is_err());
}

#[cfg(unix)]
#[test]
fn search_never_follows_an_external_symlink() {
    use std::os::unix::fs::symlink;

    let temp = TempDir::new();
    let outside = TempDir::new();
    fs::write(outside.path().join("secret.txt"), "do not index this\n").unwrap();
    symlink(outside.path(), temp.path().join("escape")).unwrap();
    symlink(
        outside.path().join("secret.txt"),
        temp.path().join("file.txt"),
    )
    .unwrap();
    assert_eq!(search(temp.path(), Some("q=index")).unwrap(), json!([]));
    let options = SearchQuery::parse(Some("q=index")).unwrap();
    fallback::search(
        temp.path(),
        &options,
        |_| true,
        |_, _| panic!("external path entered"),
    )
    .unwrap();
}
