//! `characteristics_map.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

fn chars() -> Value {
    json!({
        "material": "棉花",
        "raw": {
            "原产国": "中国",
            "一个包装中的数量": "2",
            "保证": "14 天",
            "货号": "311341528",
            "颜色": "白色",
            "性别": "女童",
            "类型": "帽子",
            "尺寸，毫米": "144 x 98.5 x 14.5",
            "季卡": "冬季",
            "品牌": "GP"
        }
    })
}

#[test]
fn test_expand_exact_and_numeric() {
    let (f, _all) = expand(&chars(), None);
    assert_eq!(f.get("country_of_origin").unwrap(), "中国");
    assert_eq!(f.get("warranty_period").unwrap(), "14 天");
    assert_eq!(f.get("seller_code").unwrap(), "311341528");
    assert_eq!(f.get("brand").unwrap(), "GP");
    assert_eq!(f.get("group_name").unwrap(), "帽子");
    // 数字字段提取为数字，不是字符串
    assert_eq!(f.get("items_per_package").unwrap(), &json!(2.0));
}

#[test]
fn test_expand_dimensions_triple() {
    let (f, _) = expand(&chars(), None);
    let d = f.get("package_dimensions").unwrap();
    assert_eq!(d.get("length_mm").unwrap(), &json!(144.0));
    assert_eq!(d.get("width_mm").unwrap(), &json!(98.5));
    assert_eq!(d.get("height_mm").unwrap(), &json!(14.5));
}

#[test]
fn test_expand_single_dimension() {
    let c = json!({ "raw": { "长度，毫米": "170", "宽度，毫米": "14" } });
    let (f, _) = expand(&c, None);
    let d = f.get("package_dimensions").unwrap();
    assert_eq!(d.get("length_mm").unwrap(), &json!(170.0));
    assert_eq!(d.get("width_mm").unwrap(), &json!(14.0));
}

#[test]
fn test_expand_keeps_all_for_display() {
    let (_, all) = expand(&chars(), None);
    // 10 个 raw 键 + 1 个顶层 material
    assert_eq!(all.len(), 11);
    assert!(all.iter().any(|x| x.get("name").unwrap() == "季卡"));
}

#[test]
fn test_expand_does_not_override_existing() {
    let mut existing = Map::new();
    existing.insert("country_of_origin".to_string(), json!("俄罗斯"));
    let (f, _) = expand(&chars(), Some(&existing));
    assert!(
        f.get("country_of_origin").is_none(),
        "已存在的字段不应被映射覆盖"
    );
}

#[test]
fn test_merge_into_product_lifts_fields() {
    let mut p = json!({
        "id": 1,
        "characteristics": json!(chars()).to_string(),
        "country_of_origin": ""
    });
    merge_into_product(&mut p);
    // 原本是空串 -> 被填充
    assert_eq!(p.get("country_of_origin").unwrap(), "中国");
    assert_eq!(p.get("material").unwrap(), "棉花");
    assert!(p.get("characteristics_all").unwrap().is_array());
}

#[test]
fn test_merge_into_product_respects_existing_value() {
    let mut p = json!({
        "characteristics": json!(chars()).to_string(),
        "brand": "用户手填品牌"
    });
    merge_into_product(&mut p);
    assert_eq!(p.get("brand").unwrap(), "用户手填品牌");
}

/// 真实回归：`collected_products.id=640` 的 characteristics 原样字符串。
/// 这条数据在映射上线前只显示得出「材料」，其余 16 项全部躺在库里没进表单。
#[test]
fn test_merge_real_db_sample_640() {
    let raw = r#"{"material":"棉花","raw":{"一个包装中的数量":"1","俄罗斯尺码":"38, 40","保证":"1 个月","制造商尺码":"38-40","原产国":"俄罗斯","商品标志":"该商品需要进行证明其原产地的标记。卖家保证会进行标记。","季卡":"冬季","帽子的特点":"双","帽子类型":"头盔","性别":"女童","照顾好事情":"建议在30°C以下的水温下使用温和的洗涤剂进行柔性洗涤。只能在水平位置进行干燥。","类型":"帽子","系列":"2026年秋季至冬季","绘图":"暂无图片","货号":"311341528","颜色":"白色","风格":"便服"}}"#;
    let mut p = json!({ "id": 640, "characteristics": raw });
    merge_into_product(&mut p);

    assert_eq!(p.get("country_of_origin").unwrap(), "俄罗斯");
    assert_eq!(p.get("seller_code").unwrap(), "311341528");
    assert_eq!(p.get("warranty_period").unwrap(), "1 个月");
    assert_eq!(p.get("items_per_package").unwrap(), &json!(1.0));
    assert_eq!(p.get("group_name").unwrap(), "帽子");
    assert_eq!(p.get("material").unwrap(), "棉花");
    assert_eq!(p.get("color").unwrap(), "白色");
    assert_eq!(p.get("gender").unwrap(), "女童");
    assert_eq!(p.get("season").unwrap(), "冬季");
    assert_eq!(p.get("size_ru").unwrap(), "38, 40");
    assert_eq!(p.get("size_manufacturer").unwrap(), "38-40");

    // 全量列表：17 个 raw 键 + 顶层 material
    let all = p.get("characteristics_all").unwrap().as_array().unwrap();
    assert_eq!(all.len(), 18);
    // 未映射的属性不能丢，供人工参考
    assert!(all.iter().any(|x| x.get("name").unwrap() == "帽子类型"));
    assert!(all.iter().any(|x| x.get("name").unwrap() == "照顾好事情"));
}

#[test]
fn test_first_number_and_triple() {
    assert_eq!(first_number("1 对"), Some(1.0));
    assert_eq!(first_number("30"), Some(30.0));
    assert_eq!(first_number("暂无"), None);
    assert_eq!(parse_triple("50x14"), None);
    assert_eq!(parse_triple("144 x 98.5 x 14.5"), Some([144.0, 98.5, 14.5]));
}

/// 数组格式 characteristics（pdp_field_service 手动深度采集写入）必须能映射进草稿，
/// 否则编辑页「属性参数」面板全空（实测 sku 3409767196）。
#[test]
fn test_merge_into_product_array_format() {
    let mut p = json!({
        "characteristics": [
            {"name": "类型", "value": "前照灯"},
            {"name": "保证", "value": "12 个月"},
            {"name": "原产国", "value": "中国"},
            {"name": "一个商品中的件数", "value": "2"},
            {"name": "材料", "value": "ABS塑料"}
        ]
    });
    merge_into_product(&mut p);
    assert_eq!(
        p.get("warranty_period").and_then(|v| v.as_str()),
        Some("12 个月"),
        "保证→保修期"
    );
    assert_eq!(
        p.get("country_of_origin").and_then(|v| v.as_str()),
        Some("中国"),
        "原产国"
    );
    assert_eq!(
        p.get("group_name").and_then(|v| v.as_str()),
        Some("前照灯"),
        "类型→分组名称"
    );
    assert_eq!(p.get("material").and_then(|v| v.as_str()), Some("ABS塑料"));
    // NUMERIC_MAP 走数字解析，写入的是数字 2
    assert_eq!(
        p.get("items_per_package").and_then(|v| v.as_f64()),
        Some(2.0),
        "单包数量"
    );
}

/// 俄文键（JSON-LD additionalProperty，extract_ozon_detail.js 采集）必须能映射进草稿。
/// 实测数组格式 characteristics 含俄文键时映射全空（sku 4997777697）。
#[test]
fn test_merge_into_product_russian_keys() {
    let mut p = json!({
        "characteristics": [
            {"name": "Гарантия", "value": "3 месяца"},
            {"name": "Страна-изготовитель", "value": "Китай"},
            {"name": "Тип", "value": "Насос"},
            {"name": "Материал", "value": "Пластик"},
            {"name": "Бренд", "value": "Bosch"},
            {"name": "Артикул", "value": "12345"}
        ]
    });
    merge_into_product(&mut p);
    assert_eq!(
        p.get("warranty_period").and_then(|v| v.as_str()),
        Some("3 месяца"),
        "Гарантия→保修期"
    );
    assert_eq!(
        p.get("country_of_origin").and_then(|v| v.as_str()),
        Some("Китай"),
        "Страна→原产国"
    );
    assert_eq!(
        p.get("group_name").and_then(|v| v.as_str()),
        Some("Насос"),
        "Тип→分组"
    );
    assert_eq!(p.get("material").and_then(|v| v.as_str()), Some("Пластик"));
    assert_eq!(p.get("brand").and_then(|v| v.as_str()), Some("Bosch"));
    assert_eq!(p.get("seller_code").and_then(|v| v.as_str()), Some("12345"));
}
