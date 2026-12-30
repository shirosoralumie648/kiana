use kiana_core::zip::{ZipEntry, create_zip_archive};

use super::super::{OfficeFormat, parse_office};

#[test]
fn native_tables_keep_slide_order_coordinates_and_merge_markers() {
    let files = [
        (
            "ppt/presentation.xml",
            r#"<presentation><sldIdLst><sldId r:id="r1"/></sldIdLst></presentation>"#,
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            r#"<Relationships><Relationship Id="r1" Type="slide" Target="slides/slide1.xml"/></Relationships>"#,
        ),
        (
            "ppt/slides/slide1.xml",
            r#"<p:sld><p:cSld><p:spTree>
          <p:sp><p:nvSpPr><p:cNvPr name="Title"/></p:nvSpPr><p:txBody><a:p><a:r><a:t>Title91</a:t></a:r></a:p></p:txBody></p:sp>
          <p:graphicFrame><a:graphic><a:graphicData><a:tbl>
            <a:tr><a:tc gridSpan="2"><a:txBody><a:p><a:r><a:t>项目 </a:t></a:r><a:r><a:t>金额</a:t></a:r></a:p></a:txBody></a:tc><a:tc hMerge="1"><a:txBody><a:p/></a:txBody></a:tc></a:tr>
            <a:tr><a:tc><a:txBody><a:p><a:r><a:t>Income91</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p/></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>120.45</a:t></a:r></a:p></a:txBody></a:tc></a:tr>
          </a:tbl></a:graphicData></a:graphic></p:graphicFrame>
          <p:graphicFrame><a:graphic><a:graphicData><a:tbl>
            <a:tr><a:tc rowSpan="2"><a:txBody><a:p><a:r><a:t>跨行</a:t></a:r></a:p></a:txBody></a:tc></a:tr>
            <a:tr><a:tc vMerge="1"><a:txBody><a:p/></a:txBody></a:tc></a:tr>
          </a:tbl></a:graphicData></a:graphic></p:graphicFrame>
          <p:graphicFrame><a:graphic><a:graphicData><c:chart r:id="chart1"/></a:graphicData></a:graphic></p:graphicFrame>
          <p:graphicFrame><a:graphic><a:graphicData><a:other/></a:graphicData></a:graphic></p:graphicFrame>
          <p:sp><p:nvSpPr><p:cNvPr name="End"/></p:nvSpPr><p:txBody><a:p><a:r><a:t>End91</a:t></a:r></a:p></p:txBody></p:sp>
        </p:spTree></p:cSld></p:sld>"#,
        ),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            r#"<Relationships><Relationship Id="chart1" Type="chart" Target="../charts/chart1.xml"/></Relationships>"#,
        ),
        (
            "ppt/charts/chart1.xml",
            r#"<chartSpace><chart><plotArea><barChart><ser><val><numCache><pt idx="0"><v>25</v></pt></numCache></val></ser></barChart></plotArea></chart></chartSpace>"#,
        ),
    ];
    let entries = files
        .iter()
        .map(|(name, data)| ZipEntry {
            name: (*name).to_string(),
            data: data.as_bytes().to_vec(),
        })
        .collect::<Vec<_>>();
    let bytes = create_zip_archive(&entries).expect("zip");
    let text = parse_office(OfficeFormat::Pptx, &bytes).expect("parse pptx");
    let title = text.find("Title91").unwrap();
    let table = text.find("[表格 1]").unwrap();
    let end = text.find("End91").unwrap();
    assert!(title < table && table < end, "{text}");
    assert!(text.contains("行 1 列 1 (跨列=2): \"项目 金额\""), "{text}");
    assert!(text.contains("行 1 列 2 (合并占位): \"\""), "{text}");
    assert!(text.contains("行 2 列 2: \"\""), "{text}");
    assert!(text.contains("行 2 列 3: \"120.45\""), "{text}");
    assert_eq!(text.matches("120.45").count(), 1);
    assert!(
        text.contains("[表格 2]\n  行 1 列 1 (跨行=2): \"跨行\"\n  行 2 列 1 (合并占位): \"\""),
        "{text}"
    );
    assert!(text.contains("[图表] barChart"), "{text}");
    assert!(text.contains("系列 : 25"), "{text}");
    assert!(text.contains("[未读取的图形对象]"), "{text}");
}
