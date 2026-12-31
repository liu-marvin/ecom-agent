//! 把草稿数据行注入 **Ozon 官方批量上传模板原文件**，产出可直接下载的 xlsx。
//!
//! 为什么不走 xlsx 读写库：umya-spreadsheet 1.2.7 对这个模板有两处硬伤——
//! 1. `workbook.xml` 用非自闭合的 `<sheet ...></sheet>`，而它的解析器只处理自闭合
//!    `<sheet .../>`（`reader/xlsx/workbook.rs` 的 `Event::Empty` 分支），因此读出 0 张表；
//! 2. 即使强行归一化让它读到 10 张表，`read` 采用惰性加载、不载入单元格，写回后
//!    表头 / configs / info / validation 等全部变空——等于毁掉模板。
//!
//! 因此这里直接对 xlsx（zip 包）内的 `xl/worksheets/sheet1.xml` 做**局部替换**：
//! 只重建 `<sheetData>` 中 `r >= 5` 的数据行，其余 9 张表、样式表、共享字符串、
//! 以及 `</sheetData>` 之后的 autoFilter / mergeCells / dataValidations 全部按原始字节保留。
//! 下载产物 = 用户给的原模板 + 填好的数据行。
use std::io::{Cursor, Read, Write};

use zip::read::ZipArchive;
use zip::write::{FileOptions, ZipWriter};

/// 随包内嵌的 Ozon 官方批量上传模板（用户提供的 家居用品_11.11.2026.xlsx）。
/// 用 `include_bytes!` 编译进二进制，打包后的桌面 App 无需外部文件即可导出。
pub const TEMPLATE_XLSX: &[u8] = include_bytes!("../../resources/ozon_upload_template.xlsx");

/// 当前生效的模板字节：优先读取用户在设置页配置的自定义模板（data 目录下），
/// 文件不存在/读取失败时静默回退到随包内嵌的默认模板，保证导出不中断。
pub fn current_template_bytes() -> Vec<u8> {
    let path = crate::config::xlsx_template_path();
    if path.is_empty() {
        return TEMPLATE_XLSX.to_vec();
    }
    let full = crate::db::data_dir().join(&path);
    match std::fs::read(&full) {
        Ok(bytes) if !bytes.is_empty() => {
            log::info!("[导出] 使用自定义模板: {:?}", full);
            bytes
        }
        Ok(_) => TEMPLATE_XLSX.to_vec(),
        Err(e) => {
            log::warn!("[导出] 自定义模板 {:?} 读取失败({})，回退默认模板", full, e);
            TEMPLATE_XLSX.to_vec()
        }
    }
}

/// 「模板」主表在 zip 中的路径（workbook.xml 里「模板」对应 rId1 → sheet1.xml）。
const SHEET_ENTRY: &str = "xl/worksheets/sheet1.xml";
/// 模板前 4 行是分组标题 / 列头 / 必填标记 / 填写说明，首条数据落在 row 5。
const FIRST_DATA_ROW: u32 = 5;

/// 单元格值。数值列必须写成 `<v>`（写成文本 Excel/Ozon 不认作数字，价格与尺寸校验会失败）；
/// 文本列用 inlineStr，这样无需改动 sharedStrings.xml 即可复用模板原有共享字符串。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellValue {
    Empty,
    Number(String),
    Text(String),
}

/// 把 `rows`（每行按列 1..37 顺序给出单元格）注入模板，返回完整 xlsx 字节流。
pub fn inject_into_template(template: &[u8], rows: &[Vec<CellValue>]) -> Result<Vec<u8>, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(template)).map_err(|e| format!("打开模板 xlsx 失败: {}", e))?;
    let mut out: Vec<u8> = Vec::new();
    {
        let mut writer = ZipWriter::new(Cursor::new(&mut out));
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("读取模板第 {} 个条目失败: {}", i, e))?;
            let name = entry.name().to_string();
            let method = entry.compression();
            let mut data = Vec::new();
            entry
                .read_to_end(&mut data)
                .map_err(|e| format!("解压 {} 失败: {}", name, e))?;
            writer
                .start_file(
                    name.clone(),
                    FileOptions::default().compression_method(method),
                )
                .map_err(|e| format!("写入 {} 失败: {}", name, e))?;
            let payload = patched_entry(&name, data, rows)?;
            writer
                .write_all(&payload)
                .map_err(|e| format!("写入 {} 内容失败: {}", name, e))?;
        }
        writer
            .finish()
            .map_err(|e| format!("收尾 xlsx 失败: {}", e))?;
    }
    Ok(out)
}

/// 只有主表被改写，其余条目（含其它 sheet / styles / sharedStrings）原样返回。
fn patched_entry(name: &str, data: Vec<u8>, rows: &[Vec<CellValue>]) -> Result<Vec<u8>, String> {
    if name != SHEET_ENTRY {
        return Ok(data);
    }
    let xml = String::from_utf8(data).map_err(|e| format!("模板主表非 UTF-8: {}", e))?;
    Ok(inject_rows_into_sheet_xml(&xml, rows)?.into_bytes())
}

/// 保留 `<sheetData>` 里的前 4 行表头原文，丢弃 r>=5 的空占位行，换成草稿数据行。
/// `<sheetData>` 之外的所有元素（校验规则、合并单元格、筛选器）一字不动。
fn inject_rows_into_sheet_xml(xml: &str, rows: &[Vec<CellValue>]) -> Result<String, String> {
    let open_tag = "<sheetData>";
    let close_tag = "</sheetData>";
    let body_start = xml
        .find(open_tag)
        .ok_or_else(|| "模板主表缺少 <sheetData>".to_string())?
        + open_tag.len();
    let body_end = xml
        .find(close_tag)
        .ok_or_else(|| "模板主表缺少 </sheetData>".to_string())?;
    let body = &xml[body_start..body_end];

    let first_data_offset = body
        .find(&format!("<row r=\"{}\"", FIRST_DATA_ROW))
        .ok_or_else(|| "模板主表缺少第 5 行占位行".to_string())?;
    let placeholder = extract_row(body, FIRST_DATA_ROW)
        .ok_or_else(|| "模板主表第 5 行占位行不完整".to_string())?;
    let styles = parse_cell_styles(placeholder);

    let max_col = styles.len() as u32;
    let mut rebuilt = String::with_capacity(first_data_offset + rows.len() * 1500);
    rebuilt.push_str(&body[..first_data_offset]);
    for (i, cells) in rows.iter().enumerate() {
        rebuilt.push_str(&build_row_xml(
            FIRST_DATA_ROW + i as u32,
            cells,
            &styles,
            max_col,
        ));
    }
    Ok(format!(
        "{}{}{}",
        &xml[..body_start],
        rebuilt,
        &xml[body_end..]
    ))
}

/// 取出指定行号的非自闭合 `<row ...>...</row>` 原文。
fn extract_row(body: &str, row_num: u32) -> Option<&str> {
    let start = body.find(&format!("<row r=\"{}\"", row_num))?;
    let tag_end = start + body[start..].find('>')? + 1;
    let close = body[tag_end..].find("</row>")?;
    Some(&body[start..tag_end + close + "</row>".len()])
}

/// 按占位行里 `<c>` 的出现顺序（A..AK）提取每列的 `s` 样式索引。
/// 价格列是 `s="5"`、SKU 列是 `s="7"`，复用它们才能保持模板的边框与数字格式。
fn parse_cell_styles(row_xml: &str) -> Vec<String> {
    let mut styles = Vec::new();
    let mut rest = row_xml;
    while let Some(pos) = rest.find("<c ") {
        let Some(off) = rest[pos..].find('>') else {
            break;
        };
        let tag = &rest[pos..pos + off];
        let style = tag
            .find("s=\"")
            .and_then(|p| {
                tag[p + 3..]
                    .find('"')
                    .map(|e| tag[p + 3..p + 3 + e].to_string())
            })
            .unwrap_or_default();
        styles.push(style);
        rest = &rest[pos + off + 1..];
    }
    styles
}

/// 生成一行 `<row>`：列地址、样式与模板占位行一致，值按类型写 `<v>` 或 inlineStr。
/// 按模板实际列数（`max_col`）输出每列，未映射到字段的列留空。
fn build_row_xml(row_num: u32, cells: &[CellValue], styles: &[String], max_col: u32) -> String {
    let mut row = format!("<row r=\"{}\" ht=\"20\" customHeight=\"1\">", row_num);
    for col in 1..=max_col {
        let idx = (col - 1) as usize;
        let style_attr = styles
            .get(idx)
            .filter(|s| !s.is_empty())
            .map(|s| format!(" s=\"{}\"", s))
            .unwrap_or_default();
        let (type_attr, inner) = match cells.get(idx).unwrap_or(&CellValue::Empty) {
            CellValue::Empty => ("", String::new()),
            CellValue::Number(v) => ("", format!("<v>{}</v>", v)),
            CellValue::Text(v) => (
                " t=\"inlineStr\"",
                format!("<is><t xml:space=\"preserve\">{}</t></is>", xml_escape(v)),
            ),
        };
        row.push_str(&format!(
            "<c r=\"{}{}\"{}{}>{}</c>",
            col_letter(col),
            row_num,
            style_attr,
            type_attr,
            inner
        ));
    }
    row.push_str("</row>");
    row
}

/// 1→A, 26→Z, 27→AA, 37→AK。
pub(crate) fn col_letter(mut n: u32) -> String {
    let mut chars = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        chars.push((b'A' + rem as u8) as char);
        n = (n - 1) / 26;
    }
    chars.iter().rev().collect()
}

/// XML 文本转义；顺带丢弃 XML 1.0 不允许的控制字符（商品描述里偶见），
/// 否则会产出 Excel 无法打开的非法 xlsx。
pub(crate) fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\n' | '\r' | '\t') => {}
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
#[path = "tests_ozon_template_xlsx.rs"]
mod tests_ozon_template_xlsx;

/// 从任意 Ozon 官方模板 xlsx 中动态解析「类型*」下拉字典。
///
/// 模板 `validation` 表 T 列（`T1:Tn`）存放合法类型值，单元格为 sharedString（`<c t="s"><v>N</v></c>`），
/// 实际文本在 `xl/sharedStrings.xml` 的第 N 个 `<si>`。解析失败返回空字典，调用方据此提示用户
/// 换用官方模板；绝不回退到写死的类目列表，避免类目错放。
pub fn parse_type_options_from_xlsx(template: &[u8]) -> Vec<String> {
    let mut archive = match ZipArchive::new(Cursor::new(template)) {
        Ok(a) => a,
        Err(_) => return Vec::new(),
    };
    // 1) 读 sharedStrings → 索引到文本的映射。
    let shared: Vec<String> = match archive.by_name("xl/sharedStrings.xml") {
        Ok(mut f) => {
            let mut s = String::new();
            if std::io::Read::read_to_string(&mut f, &mut s).is_err() {
                return Vec::new();
            }
            parse_shared_strings(&s)
        }
        Err(_) => return Vec::new(),
    };
    // 2) 定位 validation 表：优先按 workbook.xml 里名为 "validation" 的 sheet 找对应 xml，
    //    简化兜底为常见 sheet7.xml。
    let validation_entry = find_validation_sheet(&mut archive, template);
    let xml = match archive.by_name(&validation_entry) {
        Ok(mut f) => {
            let mut s = String::new();
            if std::io::Read::read_to_string(&mut f, &mut s).is_err() {
                return Vec::new();
            }
            s
        }
        Err(_) => return Vec::new(),
    };
    // 3) 抽 T 列单元格的 sharedString 索引，按索引取值。
    let mut out = Vec::new();
    for cell in xml.split("<c ").skip(1) {
        // 匹配 <c r="T数字" t="s"><v>N</v>
        if !cell.starts_with("r=\"T") {
            continue;
        }
        if !cell.contains("t=\"s\"") {
            continue;
        }
        let idx = cell
            .split("<v>")
            .nth(1)
            .and_then(|x| x.split("</v>").next())
            .and_then(|x| x.trim().parse::<usize>().ok());
        if let Some(i) = idx {
            if let Some(text) = shared.get(i) {
                let t = text.trim();
                // 跳过表头（首行 T1 通常是字段名）与空值/纯空白。
                if !t.is_empty() && !t.chars().all(|c| c.is_whitespace()) && !is_header_like(t) {
                    out.push(t.to_string());
                }
            }
        }
    }
    out
}

/// 解析 sharedStrings.xml 中所有 `<si>` 的纯文本（拼接其中所有 `<t>`）。
pub(crate) fn parse_shared_strings(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    for si in xml.split("<si>").skip(1) {
        let body = si.split("</si>").next().unwrap_or("");
        let mut text = String::new();
        for seg in body.split("<t") {
            // seg 形如 `>文本</t>`（或 ` xml:space="preserve">文本</t>`）：
            // 先去掉闭合标签，再取第一个 `>` 之后的正文，避免把 `</t` 尾巴带进来。
            let no_close = seg.split("</t>").next().unwrap_or("");
            if let Some(val) = no_close.split('>').nth(1) {
                text.push_str(val);
            }
        }
        out.push(text);
    }
    out
}

/// 粗略判断是否为表头（非字典值）：字段名一般含 * 或是「类型」这类短标签。
fn is_header_like(s: &str) -> bool {
    matches!(s, "类型" | "类型*" | "商品类型" | "Type" | "type") || s.ends_with('*')
}

/// 在 workbook.xml 中查名为 "validation" 的 sheet 编号，返回其在 zip 中的路径。
fn find_validation_sheet<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    template: &[u8],
) -> String {
    let _ = template;
    // 多数 Ozon 模板 validation 位于第 7 张表；先尝试按 workbook 解析，失败回落 sheet7。
    let mut wb_xml = String::new();
    if let Ok(mut f) = archive.by_name("xl/workbook.xml") {
        if std::io::Read::read_to_string(&mut f, &mut wb_xml).is_ok() {
            if let Some(idx) = sheet_index_by_name(&wb_xml, "validation") {
                return format!("xl/worksheets/sheet{}.xml", idx);
            }
        }
    }
    "xl/worksheets/sheet7.xml".to_string()
}

/// 从 workbook.xml 解析 `<sheet name="..." sheetId="N" .../>` 的序号（按出现顺序，1-based）。
fn sheet_index_by_name(workbook: &str, name: &str) -> Option<usize> {
    let mut idx = 0usize;
    for tag in workbook.split("<sheet ").skip(1) {
        idx += 1;
        let head = tag.split('>').next().unwrap_or("");
        if head.contains(&format!("name=\"{}\"", name)) {
            return Some(idx);
        }
    }
    None
}

/// 把 Excel 列字母（A, Z, AA, AK）转成 1-based 列号。
fn col_letter_to_index(letters: &str) -> Option<usize> {
    let mut n = 0usize;
    for ch in letters.chars() {
        if !ch.is_ascii_uppercase() {
            return None;
        }
        n = n * 26 + (ch as u32 - b'A' as u32 + 1) as usize;
    }
    (n > 0).then_some(n)
}

/// 解析模板「模板」主表第 2 行（列头行），返回按列号（1-based，索引 = 列号 - 1）排列的
/// 列头文本（`None` 表示该列无列头）。供调用方按列头把字段映射到列号，从而适配
/// 不同分类模板的列布局（不同模板「类型*」等列位置不同）。
pub fn parse_sheet1_headers(template: &[u8]) -> Result<Vec<Option<String>>, String> {
    let mut archive = ZipArchive::new(std::io::Cursor::new(template))
        .map_err(|e| format!("打开模板 xlsx 失败: {}", e))?;
    let shared = match archive.by_name("xl/sharedStrings.xml") {
        Ok(mut f) => {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut f, &mut s)
                .map_err(|e| format!("读取共享字符串失败: {}", e))?;
            parse_shared_strings(&s)
        }
        Err(_) => Vec::new(),
    };
    let xml = match archive.by_name(SHEET_ENTRY) {
        Ok(mut f) => {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut f, &mut s)
                .map_err(|e| format!("读取 sheet1 失败: {}", e))?;
            s
        }
        Err(_) => return Err("模板缺少 sheet1".to_string()),
    };

    let open_tag = "<sheetData>";
    let close_tag = "</sheetData>";
    let body_start = xml
        .find(open_tag)
        .ok_or_else(|| "sheet1 缺少 <sheetData>".to_string())?
        + open_tag.len();
    let body_end = xml
        .find(close_tag)
        .ok_or_else(|| "sheet1 缺少 </sheetData>".to_string())?;
    let body = &xml[body_start..body_end];

    let start = body
        .find(r#"<row r="2""#)
        .ok_or_else(|| "sheet1 缺少第 2 行列头行".to_string())?;
    let tag_end = start
        + body[start..]
            .find('>')
            .ok_or_else(|| "第 2 行标签不完整".to_string())?
        + 1;
    let row_end = body[tag_end..]
        .find("</row>")
        .ok_or_else(|| "第 2 行未闭合".to_string())?;
    let row_xml = &body[start..tag_end + row_end + "</row>".len()];

    let mut headers: Vec<Option<String>> = Vec::new();
    for seg in row_xml.split("<c ").skip(1) {
        let col = seg
            .split("r=\"")
            .nth(1)
            .and_then(|x| x.split('"').next())
            .and_then(|x| {
                let letters = x
                    .split(|ch: char| !ch.is_ascii_uppercase())
                    .next()
                    .unwrap_or("");
                col_letter_to_index(letters)
            });
        let text = seg
            .split("t=\"s\"")
            .nth(1)
            .and_then(|x| x.split("<v>").nth(1))
            .and_then(|x| x.split("</v>").next())
            .and_then(|idx| idx.trim().parse::<usize>().ok())
            .and_then(|idx| shared.get(idx).cloned())
            .or_else(|| {
                seg.split("<is><t")
                    .nth(1)
                    .and_then(|seg| seg.split("</t>").next())
                    .and_then(|seg| seg.split('>').nth(1))
                    .map(|s| s.to_string())
            });
        if let Some(col) = col {
            while headers.len() < col - 1 {
                headers.push(None);
            }
            headers.push(Some(text.unwrap_or_default()));
        }
    }
    Ok(headers)
}
