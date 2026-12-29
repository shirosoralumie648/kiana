use std::path::Path;

use kiana_core::zip::{ZipEntry, create_zip_archive};

use super::error::OfficeReadError;
use super::{OfficeFormat, page_office_text, parse_office};

fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let entries: Vec<ZipEntry> = files
        .iter()
        .map(|(name, data)| ZipEntry {
            name: (*name).to_string(),
            data: data.as_bytes().to_vec(),
        })
        .collect();
    create_zip_archive(&entries).expect("create zip archive")
}

const DOCX_DOCUMENT: &str = r#"<w:document>
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>第一章 概述</w:t></w:r></w:p>
    <w:p><w:r><w:t>正文第一段。</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="MyHeading"/></w:pPr><w:r><w:t>样式标题</w:t></w:r></w:p>
    <w:tbl>
      <w:tr>
        <w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>合并表头</w:t></w:r></w:p></w:tc>
      </w:tr>
      <w:tr>
        <w:tc><w:p><w:r><w:t>甲</w:t></w:r></w:p></w:tc>
        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>乙</w:t></w:r></w:p></w:tc>
        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t>丙</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
    <w:p><w:r><w:drawing><wp:inline><wp:docPr id="1" name="图片 1" descr="示例图"/><a:graphic><a:graphicData><a:blip r:embed="rId5"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
    <w:p><w:commentRangeStart w:id="1"/><w:r><w:t>有批注的段落</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p>
    <w:p><w:r><w:t>前文</w:t></w:r><w:ins w:author="李四" w:date="2026-01-03T00:00:00Z"><w:r><w:t>新增文字</w:t></w:r></w:ins><w:del w:author="王五" w:date="2026-01-04T00:00:00Z"><w:r><w:delText>旧文字</w:delText></w:r></w:del></w:p>
  </w:body>
</w:document>"#;

const DOCX_STYLES: &str = r#"<w:styles>
  <w:style w:styleId="MyHeading"><w:name w:val="我的标题"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
</w:styles>"#;

const DOCX_COMMENTS: &str = r#"<w:comments>
  <w:comment w:id="1" w:author="张三" w:date="2026-01-02T03:04:05Z"><w:p><w:r><w:t>这里需要补充</w:t></w:r></w:p></w:comment>
</w:comments>"#;

const DOCX_RELS: &str = r#"<Relationships>
  <Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
</Relationships>"#;

#[test]
fn docx_renders_headings_paragraphs_tables_images_comments_and_revisions() {
    let bytes = zip(&[
        ("word/document.xml", DOCX_DOCUMENT),
        ("word/styles.xml", DOCX_STYLES),
        ("word/comments.xml", DOCX_COMMENTS),
        ("word/_rels/document.xml.rels", DOCX_RELS),
    ]);
    let text = parse_office(OfficeFormat::Docx, &bytes).expect("parse docx");

    assert!(text.contains("第 1 段 [标题 1] # 第一章 概述"), "{text}");
    assert!(text.contains("第 2 段: 正文第一段。"), "{text}");
    assert!(text.contains("第 3 段 [标题 2] ## 样式标题"), "{text}");
    assert!(text.contains("Table 1: 2 行"), "{text}");
    assert!(text.contains("Table 1 R1C1: 合并表头 [跨 2 列]"), "{text}");
    assert!(text.contains("Table 1 R2C1: 甲"), "{text}");
    assert!(text.contains("Table 1 R2C2: 乙 [纵向合并起始]"), "{text}");
    assert!(text.contains("Table 1 R2C3: 丙 [纵向合并续]"), "{text}");
    assert!(
        text.contains("第 4 段 [图片]: media/image1.png (name=\"图片 1\", descr=\"示例图\")"),
        "{text}"
    );
    assert!(text.contains("第 5 段: 有批注的段落"), "{text}");
    assert!(
        text.contains("  批注 1 [张三, 2026-01-02T03:04:05Z]: 这里需要补充"),
        "{text}"
    );
    assert!(
        text.contains(
            "第 6 段: 前文〔修订·插入 李四 2026-01-03T00:00:00Z：新增文字〕〔修订·删除 王五 2026-01-04T00:00:00Z：旧文字〕"
        ),
        "{text}"
    );
}

const XLSX_WORKBOOK: &str = r#"<workbook><sheets>
  <sheet name="汇总" sheetId="1" r:id="rId1"/>
  <sheet name="隐藏页" sheetId="2" state="hidden" r:id="rId2"/>
  <sheet name="很隐藏" sheetId="3" state="veryHidden" r:id="rId3"/>
</sheets></workbook>"#;

const XLSX_RELS: &str = r#"<Relationships>
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet3.xml"/>
</Relationships>"#;

const XLSX_SHARED_STRINGS: &str = r#"<sst>
  <si><t>季度</t></si>
  <si><r><t>收</t></r><r><t>入</t></r></si>
</sst>"#;

const XLSX_SHEET1: &str = r#"<worksheet>
  <cols><col min="3" max="3" hidden="1"/></cols>
  <sheetData>
    <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1"><v>42</v></c></row>
    <row r="2" hidden="1"><c r="A2" t="inlineStr"><is><t>内联</t></is></c><c r="B2" t="b"><v>1</v></c><c r="C2" t="e"><v>#DIV/0!</v></c></row>
    <row r="3"><c r="A3"><f>SUM(C1:C2)</f><v>42</v></c><c r="B3"><f t="shared" ref="B3:B4" si="0">A3*2</f><v>84</v></c></row>
    <row r="4"><c r="B4"><f t="shared" si="0"/><v>168</v></c></row>
    <row r="5"><c r="C5"><f t="shared" ref="C5:D5" si="1">A5*2</f><v>10</v></c><c r="D5"><f t="shared" si="1"/><v>20</v></c></row>
  </sheetData>
  <mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells>
</worksheet>"#;

const XLSX_SHEET2: &str = r#"<worksheet><sheetData/></worksheet>"#;

const XLSX_SHEET3: &str = r#"<worksheet><sheetData>
  <row r="1"><c r="A1"><v>9</v></c></row>
</sheetData></worksheet>"#;

#[test]
fn xlsx_renders_sheets_cells_formulas_and_hidden_state() {
    let bytes = zip(&[
        ("xl/workbook.xml", XLSX_WORKBOOK),
        ("xl/_rels/workbook.xml.rels", XLSX_RELS),
        ("xl/sharedStrings.xml", XLSX_SHARED_STRINGS),
        ("xl/worksheets/sheet1.xml", XLSX_SHEET1),
        ("xl/worksheets/sheet2.xml", XLSX_SHEET2),
        ("xl/worksheets/sheet3.xml", XLSX_SHEET3),
    ]);
    let text = parse_office(OfficeFormat::Xlsx, &bytes).expect("parse xlsx");

    assert!(text.starts_with("Sheet 1: 汇总\n"), "{text}");
    assert!(text.contains("Sheet 2: 隐藏页 (hidden)\n"), "{text}");
    assert!(text.contains("Sheet 3: 很隐藏 (veryHidden)\n"), "{text}");
    assert!(text.contains("汇总!A1: 季度"), "{text}");
    assert!(text.contains("汇总!B1: 收入"), "{text}");
    assert!(text.contains("汇总!C1: 42"), "{text}");
    assert!(text.contains("汇总!A2: 内联"), "{text}");
    assert!(text.contains("汇总!B2: TRUE"), "{text}");
    assert!(text.contains("汇总!C2: #DIV/0!"), "{text}");
    assert!(text.contains("汇总!A3: =SUM(C1:C2) => 42"), "{text}");
    assert!(text.contains("汇总!B3: =A3*2 => 84"), "{text}");
    assert!(text.contains("汇总!B4: =A4*2 => 168"), "{text}");
    assert!(text.contains("汇总!D5: =B5*2 => 20"), "{text}");
    assert!(text.contains("隐藏行: 2"), "{text}");
    assert!(text.contains("隐藏列: C"), "{text}");
    assert!(text.contains("合并单元格: A1:B1"), "{text}");
    assert!(text.contains("（空工作表）"), "{text}");
    assert!(text.contains("很隐藏!A1: 9"), "{text}");
}

const XLSX_SHARED_FORMULA_WORKBOOK: &str = r#"<workbook><sheets>
  <sheet name="Qtr" sheetId="1" r:id="rId1"/>
</sheets></workbook>"#;

const XLSX_SHARED_FORMULA_RELS: &str = r#"<Relationships>
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;

const XLSX_SHARED_FORMULA_SHEET: &str = r#"<worksheet><sheetData>
  <row r="2">
    <c r="A2" t="inlineStr"><is><t>Q1</t></is></c>
    <c r="B2"><f t="shared" ref="B2:B3" si="0">IF(A2="Q1",10,0)</f><v>10</v></c>
    <c r="C2"><f>IF(A2="Q1",10,0)</f><v>10</v></c>
    <c r="D2"><f t="shared" ref="D2:D3" si="1">$E$2+E2</f><v>20</v></c>
    <c r="E2"><v>10</v></c>
    <c r="F2"><f t="shared" ref="F2:F3" si="2">E2*2</f><v>20</v></c>
    <c r="G2"><f t="shared" ref="G2:G3" si="3">IF(A2="say ""R1""",10,0)</f><v>0</v></c>
    <c r="H2"><f t="shared" ref="H2:H3" si="4">A1048576+A2</f><v>10</v></c>
    <c r="I2"><f t="shared" ref="I2:I3" si="5">SUM(Table1[Q1],A2)</f><v>20</v></c>
  </row>
  <row r="3">
    <c r="A3" t="inlineStr"><is><t>Q1</t></is></c>
    <c r="B3"><f t="shared" si="0"/><v>10</v></c>
    <c r="C3"><f>IF(A3="Q1",10,0)</f><v>10</v></c>
    <c r="D3"><f t="shared" si="1"/><v>20</v></c>
    <c r="E3"><v>10</v></c>
    <c r="F3"><f t="shared" si="2"/><v>20</v></c>
    <c r="G3"><f t="shared" si="3"/><v>0</v></c>
    <c r="H3"><f t="shared" si="4"/><v>10</v></c>
    <c r="I3"><f t="shared" si="5"/><v>20</v></c>
    <c r="J3"><f t="shared" si="99"/><v>7</v></c>
  </row>
</sheetData></worksheet>"#;

fn xlsx_formula(text: &str, cell: &str) -> String {
    xlsx_formula_on_sheet(text, "Qtr", cell)
}

fn xlsx_formula_on_sheet(text: &str, sheet: &str, cell: &str) -> String {
    let prefix = format!("{sheet}!{cell}: ");
    text.lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .and_then(|line| line.split_once(" => ").map(|(formula, _)| formula))
        .unwrap_or_else(|| panic!("missing formula for {sheet}!{cell}: {text}"))
        .to_string()
}

#[test]
fn xlsx_shared_formulas_shift_references_but_preserve_literals() {
    let bytes = zip(&[
        ("xl/workbook.xml", XLSX_SHARED_FORMULA_WORKBOOK),
        ("xl/_rels/workbook.xml.rels", XLSX_SHARED_FORMULA_RELS),
        ("xl/worksheets/sheet1.xml", XLSX_SHARED_FORMULA_SHEET),
    ]);
    let before = bytes.clone();
    let text = parse_office(OfficeFormat::Xlsx, &bytes).expect("parse xlsx");

    assert_eq!(bytes, before);
    assert_eq!(xlsx_formula(&text, "B3"), xlsx_formula(&text, "C3"));
    assert_eq!(xlsx_formula(&text, "B3"), r#"=IF(A3="Q1",10,0)"#);
    assert_eq!(xlsx_formula(&text, "D3"), "=$E$2+E3");
    assert_eq!(xlsx_formula(&text, "F3"), "=E3*2");
    assert_eq!(xlsx_formula(&text, "G3"), r#"=IF(A3="say ""R1""",10,0)"#);
    assert_eq!(xlsx_formula(&text, "H3"), "=A1048576+A2");
    assert_eq!(xlsx_formula(&text, "I3"), "=SUM(Table1[Q1],A3)");
    assert!(text.contains("Qtr!J3: （共享公式无法还原） => 7"), "{text}");
}

#[test]
fn xlsx_shared_formula_stops_at_structured_reference_boundary() {
    for (formula, expected) in [
        (
            r#"SUM(Sales[[#Headers],[Col]],A2)&"]]""#,
            r#"SUM(Sales[[#Headers],[Col]],A3)&"]]""#,
        ),
        ("SUM(Sales[[Item'[Code]],A2)", "SUM(Sales[[Item'[Code]],A3)"),
        ("[Book.xlsx]Sheet1!A2", "[Book.xlsx]Sheet1!A3"),
        (
            "SUM(Table1[[#Headers],[Q1]]A1]],A2)",
            "SUM(Table1[[#Headers],[Q1]]A1]],A3)",
        ),
    ] {
        assert_eq!(
            super::xlsx::translate_formula(formula, 1, 0).as_deref(),
            Some(expected)
        );
    }
    assert_eq!(
        super::xlsx::translate_formula("SUM(A1:ABC_Name)", 1, 1).as_deref(),
        Some("SUM(B2:ABC_Name)")
    );
}

const XLSX_SHARED_FORMULA_EDGE_SHEET: &str = r#"<worksheet><sheetData>
  <row r="2">
    <c r="A2"><f t="shared" ref="A2:B2" si="10">SUM(A:A)</f><v>1</v></c>
    <c r="B2"><f t="shared" si="10"/><v>1</v></c>
    <c r="C2"><f t="shared" ref="C2:D2" si="11">SUM($A:$A,A:$B,$C:C,D:$D)</f><v>1</v></c>
    <c r="D2"><f t="shared" si="11"/><v>1</v></c>
    <c r="E2"><f t="shared" ref="E2:E3" si="12">SUM(1:1,$2:2,3:$3,$4:$4)</f><v>1</v></c>
    <c r="G2"><f t="shared" ref="G2:G3" si="13">Qtr1!A2</f><v>1</v></c>
    <c r="H2"><f t="shared" ref="H2:H3" si="14">销售A1+A2</f><v>1</v></c>
    <c r="I2"><f t="shared" ref="I2:I3" si="15">SUM(Table1[Q1]]A1],A2)</f><v>1</v></c>
    <c r="K2"><f t="shared" ref="K2:K3" si="18">SUM(Q1:Q2!A2)</f><v>1</v></c>
    <c r="L2"><f t="shared" ref="L2:L3" si="19">SUM(Table1[[#Headers],[Q1]],A2)</f><v>1</v></c>
    <c r="M2"><f t="shared" ref="M2:M3" si="20">SUM(Table1[[#Headers],[Q1]]A1]],A2)</f><v>1</v></c>
    <c r="N2"><f t="shared" ref="N2:O3" si="21">SUM(Q:Q!A2)</f><v>1</v></c>
    <c r="P2"><f t="shared" ref="P2:Q3" si="22">SUM(Q:AB!A2)</f><v>1</v></c>
    <c r="R2"><f t="shared" ref="R2:S3" si="23">SUM(\A1+A2)</f><v>1</v></c>
    <c r="XFC2"><f t="shared" ref="XFC2:XFD2" si="16">SUM(XFD:XFD)</f><v>1</v></c>
    <c r="XFD2"><f t="shared" si="16"/><v>1</v></c>
  </row>
  <row r="3">
    <c r="B3"><v>1</v></c>
    <c r="D3"><v>1</v></c>
    <c r="E3"><f t="shared" si="12"/><v>1</v></c>
    <c r="G3"><f t="shared" si="13"/><v>1</v></c>
    <c r="H3"><f t="shared" si="14"/><v>1</v></c>
    <c r="I3"><f t="shared" si="15"/><v>1</v></c>
    <c r="K3"><f t="shared" si="18"/><v>1</v></c>
    <c r="L3"><f t="shared" si="19"/><v>1</v></c>
    <c r="M3"><f t="shared" si="20"/><v>1</v></c>
    <c r="O3"><f t="shared" si="21"/><v>1</v></c>
    <c r="Q3"><f t="shared" si="22"/><v>1</v></c>
    <c r="S3"><f t="shared" si="23"/><v>1</v></c>
  </row>
  <row r="1048575">
    <c r="J1048575"><f t="shared" ref="J1048575:J1048576" si="17">SUM(1048576:1048576)</f><v>1</v></c>
  </row>
  <row r="1048576">
    <c r="J1048576"><f t="shared" si="17"/><v>1</v></c>
  </row>
</sheetData></worksheet>"#;

#[test]
fn xlsx_shared_formulas_shift_whole_rows_and_columns_safely() {
    let bytes = zip(&[
        ("xl/workbook.xml", XLSX_SHARED_FORMULA_WORKBOOK),
        ("xl/_rels/workbook.xml.rels", XLSX_SHARED_FORMULA_RELS),
        ("xl/worksheets/sheet1.xml", XLSX_SHARED_FORMULA_EDGE_SHEET),
    ]);
    let text = parse_office(OfficeFormat::Xlsx, &bytes).expect("parse xlsx");

    assert_eq!(xlsx_formula(&text, "B2"), "=SUM(B:B)");
    assert_eq!(xlsx_formula(&text, "D2"), "=SUM($A:$A,B:$B,$C:D,E:$D)");
    assert_eq!(xlsx_formula(&text, "E3"), "=SUM(2:2,$2:3,4:$3,$4:$4)");
    assert_eq!(xlsx_formula(&text, "G3"), "=Qtr1!A3");
    assert_eq!(xlsx_formula(&text, "H3"), "=销售A1+A3");
    assert_eq!(xlsx_formula(&text, "I3"), "=SUM(Table1[Q1]]A1],A3)");
    assert_eq!(xlsx_formula(&text, "K3"), "=SUM(Q1:Q2!A3)");
    assert_eq!(
        xlsx_formula(&text, "L3"),
        "=SUM(Table1[[#Headers],[Q1]],A3)"
    );
    assert_eq!(
        xlsx_formula(&text, "M3"),
        "=SUM(Table1[[#Headers],[Q1]]A1]],A3)"
    );
    assert_eq!(xlsx_formula(&text, "O3"), "=SUM(Q:Q!B3)");
    assert_eq!(xlsx_formula(&text, "Q3"), "=SUM(Q:AB!B3)");
    assert_eq!(xlsx_formula(&text, "S3"), "=SUM(\\A1+B3)");
    assert_eq!(xlsx_formula(&text, "XFD2"), "=SUM(XFD:XFD)");
    assert_eq!(xlsx_formula(&text, "J1048576"), "=SUM(1048576:1048576)");
}

const PPTX_PRESENTATION: &str = r#"<presentation><sldIdLst>
  <sldId id="256" r:id="rId1"/>
  <sldId id="257" r:id="rId2"/>
</sldIdLst></presentation>"#;

const PPTX_PRESENTATION_RELS: &str = r#"<Relationships>
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
</Relationships>"#;

const PPTX_SLIDE1: &str = r#"<sld>
  <cSld name="第一张">
    <spTree>
      <sp>
        <nvSpPr><cNvPr id="2" name="标题 1"/><cNvSpPr/><nvPr><ph type="title"/></nvPr></nvSpPr>
        <txBody><bodyPr/><lstStyle/><p><r><t>季度汇报</t></r></p></txBody>
      </sp>
      <sp>
        <nvSpPr><cNvPr id="3" name="文本框 1"/><cNvSpPr/><nvPr/></nvSpPr>
        <txBody><bodyPr/><lstStyle/><p><r><t>第一段</t></r></p><p><r><t>第二段</t></r></p></txBody>
      </sp>
      <pic>
        <nvPicPr><cNvPr id="4" name="图片 1"/><cNvPicPr/><nvPr/></nvPicPr>
        <blipFill><blip r:embed="rId3"/><stretch/></blipFill>
        <spPr/>
      </pic>
      <graphicFrame>
        <nvGraphicFramePr><cNvPr id="5" name="图表 1"/><cNvGraphicFramePr/><nvPr/></nvGraphicFramePr>
        <graphic><graphicData><chart r:id="rId4"/></graphicData></graphic>
      </graphicFrame>
    </spTree>
  </cSld>
</sld>"#;

const PPTX_SLIDE1_RELS: &str = r#"<Relationships>
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>
  <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="../charts/chart1.xml"/>
</Relationships>"#;

const PPTX_LAYOUT1: &str = r#"<sldLayout><cSld name="标题幻灯片"><spTree/></cSld></sldLayout>"#;

const PPTX_NOTES1: &str = r#"<notes>
  <cSld><spTree><sp><nvSpPr><cNvPr id="1" name="备注"/></nvSpPr>
    <txBody><p><r><t>演讲者备注</t></r></p></txBody>
  </sp></spTree></cSld>
</notes>"#;

const PPTX_CHART1: &str = r#"<chartSpace>
  <chart>
    <plotArea>
      <barChart>
        <ser>
          <tx><strRef><strCache><pt idx="0"><v>销售额</v></pt></strCache></strRef></tx>
          <cat><strRef><strCache><pt idx="0"><v>一季度</v></pt><pt idx="1"><v>二季度</v></pt></strCache></strRef></cat>
          <val><numRef><numCache><pt idx="0"><v>10</v></pt><pt idx="1"><v>20</v></pt></numCache></numRef></val>
        </ser>
      </barChart>
    </plotArea>
  </chart>
</chartSpace>"#;

const PPTX_SLIDE2: &str = r#"<sld>
  <cSld name="第二张"><spTree>
    <sp><nvSpPr><cNvPr id="2" name="正文 1"/><nvPr><ph type="body"/></nvPr></nvSpPr>
      <txBody><p><r><t>第二页</t></r></p></txBody></sp>
  </spTree></cSld>
</sld>"#;

#[test]
fn pptx_renders_slide_order_placeholders_notes_charts_and_layout() {
    let bytes = zip(&[
        ("ppt/presentation.xml", PPTX_PRESENTATION),
        ("ppt/_rels/presentation.xml.rels", PPTX_PRESENTATION_RELS),
        ("ppt/slides/slide1.xml", PPTX_SLIDE1),
        ("ppt/slides/_rels/slide1.xml.rels", PPTX_SLIDE1_RELS),
        ("ppt/slideLayouts/slideLayout1.xml", PPTX_LAYOUT1),
        ("ppt/notesSlides/notesSlide1.xml", PPTX_NOTES1),
        ("ppt/charts/chart1.xml", PPTX_CHART1),
        ("ppt/slides/slide2.xml", PPTX_SLIDE2),
    ]);
    let text = parse_office(OfficeFormat::Pptx, &bytes).expect("parse pptx");

    assert!(text.starts_with("Slide 1\n"), "{text}");
    assert!(text.contains("布局: 标题幻灯片"), "{text}");
    assert!(text.contains("[占位符 title] 标题 1: 季度汇报"), "{text}");
    assert!(text.contains("[形状] 文本框 1: 第一段 / 第二段"), "{text}");
    assert!(
        text.contains("[图片] ppt/media/image1.png (图片 1)"),
        "{text}"
    );
    assert!(text.contains("[图表] barChart"), "{text}");
    assert!(
        text.contains("  系列 销售额: 一季度=10, 二季度=20"),
        "{text}"
    );
    assert!(text.contains("备注: 演讲者备注"), "{text}");
    assert!(text.contains("Slide 2\n"), "{text}");
    assert!(text.contains("[占位符 body] 正文 1: 第二页"), "{text}");
}

#[test]
fn office_format_detection_is_case_insensitive() {
    assert_eq!(
        OfficeFormat::from_path(Path::new("a.DOCX")),
        Some(OfficeFormat::Docx)
    );
    assert_eq!(
        OfficeFormat::from_path(Path::new("b.xlsx")),
        Some(OfficeFormat::Xlsx)
    );
    assert_eq!(
        OfficeFormat::from_path(Path::new("c.PPTX")),
        Some(OfficeFormat::Pptx)
    );
    assert_eq!(OfficeFormat::from_path(Path::new("d.txt")), None);
    assert_eq!(OfficeFormat::from_path(Path::new("docx")), None);
}

#[test]
fn office_errors_distinguish_legacy_binary_and_non_zip() {
    let legacy = parse_office(OfficeFormat::Docx, &[0xD0, 0xCF, 0x11, 0xE0, 0, 0]).unwrap_err();
    assert!(matches!(legacy, OfficeReadError::LegacyBinaryOrEncrypted));
    assert!(legacy.to_string().contains("旧版二进制格式"));
    assert_eq!(legacy.code(), "office_legacy_or_encrypted");

    let not_office = parse_office(OfficeFormat::Xlsx, b"plain text").unwrap_err();
    assert!(matches!(not_office, OfficeReadError::NotOffice(_)));
    assert!(not_office.to_string().contains("不是有效的 Office 文档"));
    assert_eq!(not_office.code(), "invalid_office_document");

    let missing = parse_office(OfficeFormat::Pptx, &zip(&[("a.txt", "x")])).unwrap_err();
    assert!(matches!(missing, OfficeReadError::MissingPart(_)));

    let mut truncated = zip(&[("word/document.xml", DOCX_DOCUMENT)]);
    truncated.truncate(20);
    let corrupt = parse_office(OfficeFormat::Docx, &truncated).unwrap_err();
    assert!(
        matches!(corrupt, OfficeReadError::Corrupt(_)),
        "{corrupt:?}"
    );
}

#[test]
fn office_content_type_must_match_the_format() {
    let wrong = zip(&[
        ("word/document.xml", DOCX_DOCUMENT),
        (
            "[Content_Types].xml",
            r#"<Types><Override PartName="/word/document.xml" ContentType="text/plain"/></Types>"#,
        ),
    ]);
    let error = parse_office(OfficeFormat::Docx, &wrong).unwrap_err();
    assert!(
        matches!(error, OfficeReadError::MissingPart(_)),
        "{error:?}"
    );
}

#[test]
fn office_fragments_advance_on_utf8_boundaries() {
    use crate::read::JsOptionalNumber::{Number, Undefined};
    let text = "汉".repeat(100);
    let mut from = 0;
    let mut recovered = String::new();
    loop {
        let range = (from > 0).then_some(from..text.len());
        let page =
            page_office_text(&text, 120, false, Number(1.0), Undefined, range).expect("page");
        assert!(page.len() <= 120);
        let (body, note) = page.split_once("\n\n[继续：").unwrap_or((&page, ""));
        recovered.push_str(body);
        if note.is_empty() {
            break;
        }
        let next: usize = note
            .split("byteStart=")
            .nth(1)
            .expect("byteStart")
            .split(',')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(next > from);
        from = next;
    }
    assert_eq!(recovered, text);
}

#[test]
fn office_pages_advance_through_utf8_lines() {
    use crate::read::JsOptionalNumber::{Number, Undefined};
    let text = (1..=20)
        .map(|n| format!("第{n}段：{}", "汉".repeat(8)))
        .collect::<Vec<_>>()
        .join("\n");
    let mut offset = 1;
    let mut recovered = Vec::new();
    loop {
        let page = page_office_text(
            &text,
            120,
            false,
            Number(offset as f64),
            Undefined,
            None,
            false,
        )
        .expect("page");
        let (body, note) = page.split_once("\n\n[内容已截断").unwrap_or((&page, ""));
        recovered.extend(body.lines().map(str::to_string));
        if note.is_empty() {
            break;
        }
        let number = note
            .split("offset=")
            .nth(1)
            .expect("offset")
            .trim_end_matches(']');
        let next: usize = number.parse().expect("integer");
        assert!(next > offset);
        offset = next;
    }
    assert_eq!(recovered.join("\n"), text);
}
