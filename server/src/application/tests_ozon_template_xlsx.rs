//! `ozon_template_xlsx` 单测：核心是「产物必须仍是原模板」的保真性断言。
use super::*;
use std::io::Read;
use zip::read::ZipArchive;

/// 按 zip 目录顺序读出全部 (条目名, 原始字节)。
fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).expect("应为合法 xlsx(zip)");
    let mut result = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).expect("条目应可读");
        let name = file.name().to_string();
        let mut data = Vec::new();
        file.read_to_end(&mut data).expect("条目应可解压");
        result.push((name, data));
    }
    result
}

fn sheet_xml(bytes: &[u8]) -> String {
    let (_, data) = entries(bytes)
        .into_iter()
        .find(|(n, _)| n == SHEET_ENTRY)
        .expect("应含主表 sheet1.xml");
    String::from_utf8(data).expect("主表应为 UTF-8")
}

fn sample_rows() -> Vec<Vec<CellValue>> {
    let headers = parse_sheet1_headers(TEMPLATE_XLSX).expect("解析模板表头应成功");
    let mut row = vec![CellValue::Empty; headers.len()];
    row[0] = CellValue::Number("1".to_string());
    row[1] = CellValue::Text("OF-001".to_string());
    row[2] = CellValue::Text("A&B <测试> \"引号\"".to_string());
    row[3] = CellValue::Number("80".to_string());
    row[16] = CellValue::Text("MyBrand".to_string());
    vec![row]
}

#[test]
fn col_letter_covers_a_through_ak() {
    assert_eq!(col_letter(1), "A");
    assert_eq!(col_letter(4), "D");
    assert_eq!(col_letter(17), "Q");
    assert_eq!(col_letter(26), "Z");
    assert_eq!(col_letter(27), "AA");
    assert_eq!(col_letter(37), "AK");
}

#[test]
fn xml_escape_handles_special_chars() {
    assert_eq!(
        xml_escape("A&B <x> \"q\" 'p'"),
        "A&amp;B &lt;x&gt; &quot;q&quot; &apos;p&apos;"
    );
    assert_eq!(xml_escape("a\u{1}b\u{7}c"), "abc");
    assert_eq!(xml_escape("换行\n保留"), "换行\n保留");
}

#[test]
fn template_has_expected_shape() {
    let names: Vec<String> = entries(TEMPLATE_XLSX).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names.len(), 19, "模板应含 19 个 zip 条目");
    assert!(names.iter().any(|n| n == "xl/worksheets/sheet1.xml"));
    assert!(names.iter().any(|n| n == "xl/sharedStrings.xml"));
    let xml = sheet_xml(TEMPLATE_XLSX);
    assert!(xml.contains("<dataValidations"), "模板应含下拉校验");
    assert!(xml.contains("<mergeCells"), "模板应含合并单元格");
    assert!(xml.contains("<row r=\"5\""), "第 5 行是首条数据占位行");
}

#[test]
fn parse_cell_styles_keeps_price_and_sku_formats() {
    let xml = sheet_xml(TEMPLATE_XLSX);
    let body_start = xml.find("<sheetData>").expect("有 sheetData") + "<sheetData>".len();
    let body_end = xml.find("</sheetData>").expect("有 sheetData 结束");
    let row5 = extract_row(&xml[body_start..body_end], 5).expect("第 5 行存在");
    let styles = parse_cell_styles(row5);
    assert_eq!(styles.len(), 37, "占位行应有 37 列");
    assert_eq!(styles[3], "5", "D 列（最高价格）用模板的 s=5");
    assert_eq!(styles[4], "5", "E 列（划线价）用模板的 s=5");
    assert_eq!(styles[6], "7", "G 列（SKU）用模板的 s=7");
    assert_eq!(styles[16], "4", "Q 列（品牌）用模板的 s=4");
}

#[test]
fn inject_preserves_every_other_entry_byte_for_byte() {
    let out = inject_into_template(TEMPLATE_XLSX, &sample_rows()).expect("注入应成功");
    let original = entries(TEMPLATE_XLSX);
    let generated = entries(&out);
    assert_eq!(original.len(), generated.len(), "条目数不能变");
    for ((orig_name, orig_data), (new_name, new_data)) in original.iter().zip(generated.iter()) {
        assert_eq!(orig_name, new_name, "条目顺序与名称不能变");
        if orig_name != SHEET_ENTRY {
            assert_eq!(orig_data, new_data, "{} 必须原样保留", orig_name);
        }
    }
}

#[test]
fn inject_keeps_header_rows_and_validation_rules() {
    let out = inject_into_template(TEMPLATE_XLSX, &sample_rows()).expect("注入应成功");
    let xml = sheet_xml(&out);
    let orig_xml = sheet_xml(TEMPLATE_XLSX);
    // 表头 1-4 行原文逐字保留。
    for r in 1..=4 {
        let row = extract_row(&orig_xml, r).expect("模板表头行存在");
        assert!(xml.contains(row), "第 {} 行表头必须原样保留", r);
    }
    // sheetData 之后的校验/合并/筛选全部保留。
    for marker in ["<autoFilter", "<mergeCells", "<dataValidations"] {
        assert!(
            orig_xml.contains(marker) && xml.contains(marker),
            "{} 应保留",
            marker
        );
    }
    // 旧的空占位行（row 100）被清掉，只剩 4 行表头 + 1 行数据。
    assert!(!xml.contains("<row r=\"100\""), "旧占位行应被替换");
    assert!(xml.contains("<row r=\"5\""), "新数据行在 row 5");
    assert!(!xml.contains("<row r=\"6\""), "只导出 1 条时不应有 row 6");
}

#[test]
fn inject_writes_numbers_inline_strings_and_escaping() {
    let out = inject_into_template(TEMPLATE_XLSX, &sample_rows()).expect("注入应成功");
    let xml = sheet_xml(&out);
    // 数值列写 <v>，且复用模板价格样式 s="5"。
    assert!(xml.contains("<c r=\"D5\" s=\"5\"><v>80</v></c>"));
    assert!(xml.contains("<c r=\"A5\" s=\"4\"><v>1</v></c>"));
    // 文本列走 inlineStr，无需改 sharedStrings.xml。
    assert!(xml.contains(
        "<c r=\"B5\" s=\"4\" t=\"inlineStr\"><is><t xml:space=\"preserve\">OF-001</t></is></c>"
    ));
    assert!(xml.contains(
        "<c r=\"Q5\" s=\"4\" t=\"inlineStr\"><is><t xml:space=\"preserve\">MyBrand</t></is></c>"
    ));
    // XML 特殊字符已转义，不能出现裸 & 或未转义尖括号。
    assert!(xml.contains("A&amp;B &lt;测试&gt; &quot;引号&quot;"));
    assert!(!xml.contains("A&B <测试>"));
    // 空列保持模板样式、不带内容。
    assert!(xml.contains("<c r=\"F5\" s=\"4\"></c>"));
}

#[test]
fn inject_supports_more_rows_than_template_placeholders() {
    let headers = parse_sheet1_headers(TEMPLATE_XLSX).expect("解析模板表头应成功");
    let row: Vec<CellValue> = (0..headers.len())
        .map(|i| {
            if i == 1 {
                CellValue::Text("X".to_string())
            } else {
                CellValue::Empty
            }
        })
        .collect();
    let rows = vec![row; 120];
    let out = inject_into_template(TEMPLATE_XLSX, &rows).expect("注入应成功");
    let xml = sheet_xml(&out);
    assert!(xml.contains("<row r=\"5\""));
    assert!(xml.contains("<row r=\"124\""), "第 120 条应落在 row 124");
    assert!(xml.contains("<dataValidations"), "大批量时校验规则仍在");
}
