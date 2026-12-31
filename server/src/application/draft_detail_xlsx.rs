//! 草稿箱「采集明细 xlsx」导出：逐 SKU 列出划线价、黑标价、实际售价、
//! 变体维度、长宽高与重量（原币种 RUB，不折算）。
//!
//! 与 Ozon 官方上传模板分离：官方模板列固定，追加自定义列会破坏上传校验；
//! 本文件作为独立附件下载，供人工核价与选品分析使用。
//!
//! 数据来源优先 `collected_products.ozon_variants`（探针原始变体 JSON，字段最全），
//! 缺失时回退 `listing_draft_skus`（草稿编辑后的 SKU 子表）。

use std::io::{Cursor, Write};

use serde_json::{json, Value};
use zip::write::{FileOptions, ZipWriter};

use crate::application::ozon_template_xlsx::{col_letter, xml_escape, CellValue};
use crate::persistence::blocking;
use crate::persistence::repositories::listing_draft_repository::{
    ListingDraftRepository, RusqliteListingDraftRepository as DraftRepo,
};

const HEADERS: &[&str] = &[
    "草稿ID",
    "商品ID",
    "商品标题",
    "SKU",
    "变体名",
    "变体维度",
    "划线价(RUB)",
    "黑标价(RUB)",
    "实际售价(RUB)",
    "长(mm)",
    "宽(mm)",
    "高(mm)",
    "重量(g)",
];

/// 导出入口：按草稿 id 列表生成采集明细 xlsx 字节流。
pub async fn export_draft_detail_xlsx(ids: &[i64]) -> Result<Vec<u8>, String> {
    if ids.is_empty() {
        return Err("未指定要导出的草稿 id".to_string());
    }
    let drafts = DraftRepo::get_by_ids(ids)
        .await
        .map_err(|e| format!("读取草稿失败: {}", e))?;
    if drafts.is_empty() {
        return Err("未找到对应的草稿（id 可能无效或已被删除）".to_string());
    }
    let mut rows = vec![header_row()];
    for draft in &drafts {
        let draft_id = draft.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let product_id = draft
            .get("product_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let title = draft
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let variants = load_variants(draft_id, product_id).await;
        for v in &variants {
            rows.push(variant_row(draft_id, product_id, &title, v));
        }
    }
    build_detail_xlsx(&rows)
}

/// 优先读采集侧原始变体 JSON；无采集变体时回退草稿 SKU 子表。
async fn load_variants(draft_id: i64, product_id: i64) -> Vec<Value> {
    if product_id > 0 {
        let rows = blocking::query_vals(
            "SELECT ozon_variants FROM collected_products WHERE id=?".to_string(),
            vec![json!(product_id)],
        )
        .await
        .unwrap_or_default();
        if let Some(raw) = rows.first().and_then(|r| r.get("ozon_variants")) {
            let arr = parse_json_array(raw);
            if !arr.is_empty() {
                return arr;
            }
        }
    }
    let rows = blocking::query_vals(
        "SELECT * FROM listing_draft_skus WHERE draft_id=? ORDER BY sort_order ASC, id ASC"
            .to_string(),
        vec![json!(draft_id)],
    )
    .await
    .unwrap_or_default();
    rows.into_iter()
        .map(|v| {
            let mut obj = v;
            // 草稿子表列名与探针 camelCase 对齐，便于统一读取。
            if let Some(m) = obj.as_object_mut() {
                for (from, to) in [
                    ("offer_id", "sku"),
                    ("sku_name", "name"),
                    ("old_price", "originalPrice"),
                    ("weight_g", "weightG"),
                    ("length_mm", "lengthMm"),
                    ("width_mm", "widthMm"),
                    ("height_mm", "heightMm"),
                ] {
                    if let Some(val) = m.remove(from) {
                        m.entry(to).or_insert(val);
                    }
                }
            }
            obj
        })
        .collect()
}

fn parse_json_array(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::String(s) => serde_json::from_str::<Vec<Value>>(s).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn header_row() -> Vec<CellValue> {
    HEADERS
        .iter()
        .map(|h| CellValue::Text((*h).to_string()))
        .collect()
}

fn variant_row(draft_id: i64, product_id: i64, title: &str, v: &Value) -> Vec<CellValue> {
    let num = |keys: &[&str]| -> CellValue {
        for key in keys {
            if let Some(n) = v.get(*key).and_then(|x| x.as_f64()).filter(|x| *x > 0.0) {
                return CellValue::Number(fmt_num(n));
            }
        }
        CellValue::Empty
    };
    let text = |keys: &[&str]| -> CellValue {
        for key in keys {
            if let Some(s) = v
                .get(*key)
                .and_then(|x| x.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                return CellValue::Text(s.trim().to_string());
            }
        }
        CellValue::Empty
    };
    vec![
        CellValue::Number(draft_id.to_string()),
        CellValue::Number(product_id.to_string()),
        CellValue::Text(title.to_string()),
        text(&["sku", "sku_id", "offer_id"]),
        text(&["name", "sku_name"]),
        CellValue::Text(aspect_text(v.get("aspectValues"))),
        num(&["originalPrice", "old_price"]),
        num(&["blackPrice", "price"]),
        num(&["cardPrice", "greenPrice"]),
        num(&["lengthMm", "length_mm"]),
        num(&["widthMm", "width_mm"]),
        num(&["heightMm", "height_mm"]),
        num(&["weightG", "weight_g"]),
    ]
}

/// 把变体维度对象拼成「维度: 值; ...」，保留原始俄文维度名。
fn aspect_text(v: Option<&Value>) -> String {
    let Some(map) = v.and_then(|x| x.as_object()) else {
        return String::new();
    };
    let mut parts: Vec<String> = map
        .iter()
        .filter(|(_, val)| !val.is_null() && !val.to_string().trim().is_empty())
        .map(|(k, val)| {
            let s = match val {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            format!("{}: {}", k, s)
        })
        .collect();
    parts.sort();
    parts.join("; ")
}

fn fmt_num(v: f64) -> String {
    let s = format!("{:.2}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 纯函数：把数据行（含表头）打包成最小合法 xlsx，便于单测直接校验 zip 内容。
fn build_detail_xlsx(rows: &[Vec<CellValue>]) -> Result<Vec<u8>, String> {
    let mut sheet = String::from(concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        "<sheetData>",
    ));
    for (ri, row) in rows.iter().enumerate() {
        let r = (ri + 1) as u32;
        sheet.push_str(&format!("<row r=\"{}\">", r));
        for (ci, cell) in row.iter().enumerate() {
            let coord = format!("{}{}", col_letter((ci + 1) as u32), r);
            match cell {
                CellValue::Empty => {}
                CellValue::Number(n) => {
                    sheet.push_str(&format!("<c r=\"{}\"><v>{}</v></c>", coord, xml_escape(n)))
                }
                CellValue::Text(t) => sheet.push_str(&format!(
                    "<c r=\"{}\" t=\"inlineStr\"><is><t>{}</t></is></c>",
                    coord,
                    xml_escape(t)
                )),
            }
        }
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData></worksheet>");

    let mut out = Vec::new();
    {
        let mut zip = ZipWriter::new(Cursor::new(&mut out));
        let opts = FileOptions::default();
        let entries = [
            (
                "[Content_Types].xml",
                concat!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
                    "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
                    "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
                    "<Default Extension=\"xml\" ContentType=\"application/xml\"/>",
                    "<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>",
                    "<Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>",
                    "</Types>",
                ),
            ),
            (
                "_rels/.rels",
                concat!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
                    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
                    "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>",
                    "</Relationships>",
                ),
            ),
            (
                "xl/workbook.xml",
                concat!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
                    "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">",
                    "<sheets><sheet name=\"采集明细\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                concat!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
                    "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
                    "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/>",
                    "</Relationships>",
                ),
            ),
            ("xl/worksheets/sheet1.xml", sheet.as_str()),
        ];
        for (name, content) in entries {
            zip.start_file(name, opts)
                .map_err(|e| format!("写入 xlsx 条目 {} 失败: {}", name, e))?;
            zip.write_all(content.as_bytes())
                .map_err(|e| format!("写入 xlsx 内容 {} 失败: {}", name, e))?;
        }
        zip.finish().map_err(|e| format!("收尾 xlsx 失败: {}", e))?;
    }
    Ok(out)
}

// 以下单测在受控输入上验证 xlsx 结构与字段映射，expect 仅用于断言测试夹具。
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use zip::read::ZipArchive;

    #[test]
    fn test_variant_row_all_fields() {
        let v = json!({
            "sku": "1835498627", "name": "2 шт LED",
            "aspectValues": { "Цвет": "Белый", "Размер": "12 см" },
            "originalPrice": 2990, "blackPrice": 1990, "cardPrice": 1790,
            "lengthMm": 120, "widthMm": 150, "heightMm": 110, "weightG": 320
        });
        let row = variant_row(7, 42, "LED Eyes", &v);
        assert_eq!(row.len(), HEADERS.len());
        assert_eq!(row[3], CellValue::Text("1835498627".into()));
        assert_eq!(row[5], CellValue::Text("Размер: 12 см; Цвет: Белый".into()));
        assert_eq!(row[6], CellValue::Number("2990".into()));
        assert_eq!(row[7], CellValue::Number("1990".into()));
        assert_eq!(row[8], CellValue::Number("1790".into()));
        assert_eq!(row[9], CellValue::Number("120".into()));
        assert_eq!(row[12], CellValue::Number("320".into()));
    }

    #[test]
    fn test_build_detail_xlsx_is_valid_zip() {
        let bytes =
            build_detail_xlsx(&[header_row(), variant_row(1, 2, "T", &json!({"sku": "9"}))])
                .expect("应生成合法 xlsx");
        let mut archive = ZipArchive::new(Cursor::new(bytes)).expect("应为合法 zip");
        let mut xml = String::new();
        archive
            .by_name("xl/worksheets/sheet1.xml")
            .expect("应包含 sheet1")
            .read_to_string(&mut xml)
            .expect("应可读 sheet1");
        assert!(xml.contains("划线价(RUB)"));
        assert!(xml.contains("实际售价(RUB)"));
        assert!(xml.contains("r=\"D2\""));
    }
}
