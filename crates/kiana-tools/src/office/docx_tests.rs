use std::collections::HashMap;

use super::parse;

#[test]
fn nested_tables_keep_positions_revisions_and_document_order() {
    let document = r#"<w:document><w:body>
      <w:p><w:r><w:t>正文</w:t></w:r></w:p>
      <w:tbl><w:tr><w:tc>
        <w:p><w:r><w:t>之前</w:t></w:r></w:p>
        <w:sdt><w:sdtContent><w:tbl><w:tr><w:trPr><w:gridBefore w:val="1"/></w:trPr>
          <w:tc><w:p><w:r><w:t>100</w:t></w:r></w:p></w:tc>
          <w:tc><w:p><w:r><w:t>200</w:t></w:r></w:p><w:p><w:r><w:t>第二段</w:t></w:r></w:p></w:tc>
          <w:tc><w:p/></w:tc>
        </w:tr><w:tr><w:tc><w:p><w:del w:author="Reviewer"><w:r><w:delText>100</w:delText></w:r></w:del><w:ins w:author="Reviewer"><w:r><w:t>200</w:t></w:r></w:ins></w:p>
          <w:tbl><w:tr><w:tc><w:p><w:r><w:t>深层</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        </w:tc></w:tr></w:tbl></w:sdtContent></w:sdt>
        <w:p><w:r><w:t>之后</w:t></w:r></w:p>
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>另一表</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
      </w:tc></w:tr></w:tbl></w:body></w:document>"#;
    let entries = HashMap::from([(
        "word/document.xml".to_string(),
        document.as_bytes().to_vec(),
    )]);
    let output = parse(&entries).expect("parse document");
    let expected = [
        "第 1 段: 正文",
        "Table 1 R1C1: 之前",
        "Table 1 R1C1 Table 1 R1C2: 100",
        "Table 1 R1C1 Table 1 R1C3: 200 第二段",
        "Table 1 R1C1 Table 1 R1C4: ",
        "Table 1 R1C1 Table 1 R2C1: 〔修订·删除 Reviewer：100〕〔修订·插入 Reviewer：200〕",
        "Table 1 R1C1 Table 1 R2C1 Table 1 R1C1: 深层",
        "Table 1 R1C1: 之后",
        "Table 1 R1C1 Table 2 R1C1: 另一表",
    ];
    let mut remaining = output.as_str();
    for line in expected {
        let (_, after) = remaining
            .split_once(line)
            .unwrap_or_else(|| panic!("missing {line:?} in {output}"));
        assert_eq!(output.matches(line).count(), 1, "{output}");
        remaining = after;
    }
    assert!(!output.contains("100200"), "{output}");
    assert_eq!(output.matches("深层").count(), 1);
}

#[test]
fn oversized_rendered_document_returns_error() {
    let body = "x".repeat(super::MAX_RENDERED_BYTES);
    let document = format!("<document><body><p><r><t>{body}</t></r></p></body></document>");
    let entries = HashMap::from([("word/document.xml".to_string(), document.into_bytes())]);
    let error = parse(&entries).expect_err("rendered text must have a bound");
    assert!(matches!(error, super::OfficeReadError::TooLarge(_)));
}
