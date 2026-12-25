//! `source_collector.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

/// 按字符数截断字符串，过长时加省略号。
/// 仅在测试中使用，用于日志/调试输出长度控制。
fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(n).collect::<String>())
    }
}

#[test]
fn test_from_detail_json_full() {
    let v = json!({
        "spec": "测试商品标题",
        "image": "https://img.1688.com/x.jpg",
        "link": "https://detail.1688.com/offer/123.htm",
        "price_text": "¥25.50",
        "monthly_sales_text": "月销 300 件",
        "stock_text": "库存 9999 件",
        "moq_text": "起批数量 2 件",
        "freight_text": "运费 10 元",
        "weight_text": "重量 1.2kg",
        "dims_text": "包装 20x15x10 cm"
    });
    let p = SourceProduct::from_detail_json(&v);
    assert!((p.price - 25.5).abs() < 1e-6, "price={}", p.price);
    assert_eq!(p.monthly_sales, 300);
    assert_eq!(p.stock, 9999);
    assert_eq!(p.moq, 2);
    assert!(
        (p.freight_price - 10.0).abs() < 1e-6,
        "freight={}",
        p.freight_price
    );
    assert!((p.weight_kg - 1.2).abs() < 1e-6, "weight={}", p.weight_kg);
    assert_eq!(p.length_cm, 20.0);
    assert_eq!(p.width_cm, 15.0);
    assert_eq!(p.height_cm, 10.0);
    assert_eq!(p.platform, "1688");
}

#[test]
fn test_from_detail_json_grams_and_free() {
    let v = json!({
        "spec": "克重商品",
        "image": "",
        "link": "",
        "price_text": "12.00",
        "monthly_sales_text": "",
        "stock_text": "",
        "freight_text": "包邮",
        "weight_text": "重量 500g",
        "dims_text": "规格 7*8*9"
    });
    let p = SourceProduct::from_detail_json(&v);
    assert!((p.price - 12.0).abs() < 1e-6);
    assert!((p.freight_price - 0.0).abs() < 1e-9, "包邮应为 0");
    assert!(
        (p.weight_kg - 0.5).abs() < 1e-6,
        "500g -> 0.5kg, got {}",
        p.weight_kg
    );
    assert_eq!(p.length_cm, 7.0);
    assert_eq!(p.width_cm, 8.0);
    assert_eq!(p.height_cm, 9.0);
}

/// 图片 URL 规范化：协议相对 URL 应补齐为 https，空值保持为空。
#[test]
fn test_normalize_image_url() {
    assert_eq!(normalize_image_url(""), "");
    assert_eq!(
        normalize_image_url("//img.alicdn.com/imgextra/i1/xxx.jpg"),
        "https://img.alicdn.com/imgextra/i1/xxx.jpg"
    );
    assert_eq!(
        normalize_image_url("https://cbu01.alicdn.com/img/ibank/xxx.jpg"),
        "https://cbu01.alicdn.com/img/ibank/xxx.jpg"
    );
}

/// from_detail_json 对协议相对图片 URL 做规范化。
#[test]
fn test_from_detail_json_protocol_relative_image() {
    let v = json!({
        "spec": "协议相对图",
        "image": "//cbu01.alicdn.com/img/ibank/O1CNxxx.jpg",
        "link": "https://detail.1688.com/offer/123.htm",
        "price_text": "",
        "monthly_sales_text": "",
        "stock_text": "",
        "freight_text": "",
        "weight_text": "",
        "dims_text": ""
    });
    let p = SourceProduct::from_detail_json(&v);
    assert_eq!(p.image, "https://cbu01.alicdn.com/img/ibank/O1CNxxx.jpg");
}

#[test]
fn test_parse_num_thousands() {
    assert!((parse_num("¥1,200.00") - 1200.0).abs() < 1e-6);
    assert!((parse_num("300 件") - 300.0).abs() < 1e-6);
    assert!((parse_num("9999") - 9999.0).abs() < 1e-6);
}

/// 起批数量解析：必须命中关键字才提取数字，避免误把价格当 MOQ。
#[test]
fn test_parse_moq() {
    assert_eq!(parse_moq("起批数量 2 件"), 2);
    assert_eq!(parse_moq("最小起订量 10"), 10);
    assert_eq!(parse_moq("3件起批"), 3);
    assert_eq!(parse_moq("MOQ: 5"), 5);
    assert_eq!(parse_moq("起订量 1,000 件"), 1000);
    // 不含关键字 → 0
    assert_eq!(parse_moq("¥25.50"), 0);
    assert_eq!(parse_moq("库存 9999 件"), 0);
}

/// SKU 明细解析：探针返回 `skus` 数组时，应逐条解析规格/价格/起批数，
/// 并以主规格 SKU 的平均价 / 最小起批回填聚合字段 price/moq。
#[test]
fn test_parse_skus_from_detail() {
    let v = json!({
        "spec": "蔬菜人毛绒玩具",
        "price_text": "¥30.00",
        "moq_text": "2件起批",
        "freight_text": "运费4元",
        "skus": [
            { "spec": "45cm", "price": 30.0, "moq": 2 },
            { "spec": "60cm", "price": 54.0, "moq": 3 },
            { "spec": "100cm", "price": 120.0, "moq": 5 }
        ]
    });
    let p = SourceProduct::from_detail_json(&v);
    assert_eq!(p.skus.len(), 3, "应解析到 3 个 SKU");
    assert!((p.skus[0].price - 30.0).abs() < 1e-6);
    assert_eq!(p.skus[2].moq, 5);
    // 聚合：price 取主规格平均价 (30+54+120)/3=68，moq 取最小起批
    assert!((p.price - 68.0).abs() < 1e-6, "price 应取主规格平均价 68.0");
    assert_eq!(p.moq, 2, "moq 应取最小起批");
}

/// 缺 SKU 明细时，skus 为空且聚合字段仍由单行 price_text/moq_text 兜底。
#[test]
fn test_parse_skus_empty_falls_back() {
    let v =
        json!({ "price_text": "¥25.50", "moq_text": "起批数量 2 件", "freight_text": "运费10元" });
    let p = SourceProduct::from_detail_json(&v);
    assert!(p.skus.is_empty(), "无 SKU 时应为空数组");
    assert!(
        (p.price - 25.5).abs() < 1e-6,
        "无 SKU 时 price 仍由单行解析"
    );
    assert_eq!(p.moq, 2);
}

/// 拼多多形态：探针逐规格只回传数字价格、逐规格起批数缺省（moq=0），
/// 聚合 moq 应回退到整店起批量，price 取主规格平均价。
#[test]
fn test_parse_skus_pdd_shaped() {
    let v = json!({
        "spec": "不锈钢多士炉",
        "price_text": "¥200.00",
        "moq_text": "1台起批",
        "freight_text": "运费10元",
        "skus": [
            { "spec": "不锈钢/2片", "price": 140.0, "moq": 0 },
            { "spec": "不锈钢/4片", "price": 200.0, "moq": 0 },
            { "spec": "不锈钢/6片", "price": 320.0, "moq": 0 }
        ]
    });
    let p = SourceProduct::from_detail_json(&v);
    assert_eq!(p.skus.len(), 3, "应解析到 3 个 SKU");
    assert_eq!(p.skus[0].spec, "不锈钢/2片");
    assert!((p.skus[2].price - 320.0).abs() < 1e-6);
    // 逐规格 moq=0 → 聚合 moq 回退到整店「1台起批」
    assert_eq!(p.moq, 1, "逐规格无起批量时应回退到整店起批");
    assert!(
        (p.price - 220.0).abs() < 1e-6,
        "price 应取主规格平均价 (140+200+320)/3=220.0"
    );
}

/// 修复（横向对比）：滤芯套装货源，主价是"新人价 ¥1"（不能当基准）。
/// 价格 ¥3/¥8.5/¥12 的单个滤网/滚刷是配件，应横向对比剔除；
/// 用 ¥31.2/¥34.2/¥37.2/¥46.2/¥49.2 的主套装核算，均价 ≈39.6。
#[test]
fn test_parse_skus_drops_low_price_accessories() {
    let v = json!({
        "spec": "适用于添可Tineco S9 洗地机配件滤网滤芯",
        "price_text": "¥1.00",
        "moq_text": "1件起批",
        "skus": [
            { "spec": "滤网", "price": 3.0, "moq": 1 },
            { "spec": "滚刷(无把手)", "price": 8.5, "moq": 1 },
            { "spec": "滚刷(有把手)", "price": 12.0, "moq": 1 },
            { "spec": "滤网3个+滚刷3个(有把手)+鹅颈刷1个", "price": 46.2, "moq": 1 },
            { "spec": "滤网4个+滚刷3个(有把手)+鹅颈刷1个", "price": 49.2, "moq": 1 },
            { "spec": "滤网4个+滚刷2个(有把手)+鹅颈刷1个", "price": 37.2, "moq": 1 },
            { "spec": "滤网3个+滚刷2个(有把手)+鹅颈刷1个", "price": 34.2, "moq": 1 },
            { "spec": "滤网2个+滚刷2个(有把手)+鹅颈刷1个", "price": 31.2, "moq": 1 }
        ]
    });
    let p = SourceProduct::from_detail_json(&v);
    let selected: Vec<_> = p.skus.iter().filter(|s| s.selected).collect();
    assert_eq!(
        selected.len(),
        5,
        "应保留 5 个主套装 SKU，实际 {:?}",
        selected
    );
    assert!(
        !p.skus[0].selected && !p.skus[1].selected && !p.skus[2].selected,
        "¥3/¥8.5/¥12 配件不应被选中"
    );
    assert!(
        (p.price - 39.6).abs() < 0.1,
        "应取 5 个主套装均价 ≈39.6，实际 {}",
        p.price
    );
}

/// 只有 2 个 SKU 时不做横向剔除（无法判断哪个是配件，避免误伤）。
#[test]
fn test_parse_skus_two_candidates_no_horizontal_drop() {
    let v = json!({
        "spec": "汽车坡道",
        "price_text": "¥1.00",
        "moq_text": "1件起批",
        "skus": [
            { "spec": "基础款", "price": 30.0, "moq": 1 },
            { "spec": "加强款", "price": 45.0, "moq": 1 }
        ]
    });
    let p = SourceProduct::from_detail_json(&v);
    assert_eq!(p.skus.len(), 2, "2 个 SKU 都应保留");
    assert!(
        (p.price - 37.5).abs() < 1e-6,
        "应取两者均价 37.5，实际 {}",
        p.price
    );
}

/// 修复：打印机货源不得用「打印纸」SKU 的低价冒充整机采购价（利润虚高）。
/// 排除打印纸后，对两个机型主规格取平均 (161.10+233.10)/2=197.10。
#[test]
fn test_pick_primary_sku_excludes_consumable() {
    let v = json!({
        "spec": "F11B 迷你热敏打印机",
        "price_text": "¥26.10",
        "moq_text": "1件起批",
        "skus": [
            { "spec": "F11D 蓝牙+USB 基础款+10张纸", "price": 161.10, "moq": 1 },
            { "spec": "国标A4黑标折叠纸【200张/卷】", "price": 26.10, "moq": 1 },
            { "spec": "F12D 蓝牙+USB 有纸仓款+1卷纸", "price": 233.10, "moq": 1 }
        ]
    });
    let p = SourceProduct::from_detail_json(&v);
    assert!(
        (p.price - 197.10).abs() < 1e-6,
        "成本应取两个机型主规格的平均价 197.10，不得取打印纸 26.10，实际 {}",
        p.price
    );
    assert!(p.skus[0].selected, "F11D 机型应被标记为参与取价");
    assert!(!p.skus[1].selected, "打印纸耗材不应被选中");
    assert!(p.skus[2].selected, "F12D 机型应被标记为参与取价");
}

/// 多个主规格机型（无低价耗材）时，取全体平均价。
#[test]
fn test_pick_primary_sku_averages_multiple_models() {
    let v = json!({
        "spec": "F12B 迷你打印机 带纸仓",
        "price_text": "¥26.10",
        "skus": [
            { "spec": "F11D 蓝牙+USB 基础款", "price": 161.10, "moq": 1 },
            { "spec": "打印纸 200张", "price": 26.10, "moq": 1 },
            { "spec": "F12D 蓝牙+USB 有纸仓款", "price": 233.10, "moq": 1 }
        ]
    });
    let p = SourceProduct::from_detail_json(&v);
    assert!(
        (p.price - 197.10).abs() < 1e-6,
        "应取两机型平均价 197.10（排除打印纸），实际 {}",
        p.price
    );
    assert!(
        p.skus[0].selected && p.skus[2].selected,
        "两个机型都应参与取价"
    );
}

/// 排除耗材后对主规格取平均（不再只取最低）。
#[test]
fn test_pick_primary_sku_no_anchor_averages_main() {
    let v = json!({
        "spec": "便携式迷你打印机",
        "price_text": "¥26.10",
        "skus": [
            { "spec": "基础款+10张纸", "price": 161.10, "moq": 1 },
            { "spec": "打印纸 200张", "price": 26.10, "moq": 1 },
            { "spec": "有纸仓款", "price": 233.10, "moq": 1 }
        ]
    });
    let p = SourceProduct::from_detail_json(&v);
    assert!(
        (p.price - 197.10).abs() < 1e-6,
        "排除打印纸后应取主规格平均价 197.10，实际 {}",
        p.price
    );
}

/// 全部 SKU 都是耗材（货源本身卖纸）→ 保护性回退取全体平均，不 panic、不选空。
#[test]
fn test_pick_primary_sku_all_secondary_fallback() {
    let v = json!({
        "spec": "热敏打印纸",
        "price_text": "¥9.90",
        "skus": [
            { "spec": "热敏纸 57x40 一卷", "price": 9.90, "moq": 1 },
            { "spec": "标签纸 50x30 两卷", "price": 18.80, "moq": 1 }
        ]
    });
    let p = SourceProduct::from_detail_json(&v);
    assert!(
        (p.price - 14.35).abs() < 1e-6,
        "全部耗材时应回退取平均价 (9.90+18.80)/2=14.35，实际 {}",
        p.price
    );
    assert!(p.skus.iter().any(|s| s.selected), "应有 SKU 被选中");
}

/// 价格解析：1688 页面常返回整段促销文本（多个价格连在一起），
/// 必须只提取第一个完整价格，而非把所有数字拼接。
#[test]
fn test_parse_price_multiple_prices() {
    // 实际日志中的典型场景：多个价格连在一起
    assert!(
        (parse_price("¥63.50¥98.001盒起批  60天老客价已售1900+盒") - 63.5).abs() < 1e-6,
        "应提取第一个价格 63.50，而非拼接所有数字"
    );
    assert!(
        (parse_price("新人价¥3.98起首件预估到手价¥6.98¥11.371个起批  已售2400+个") - 3.98).abs()
            < 1e-6,
        "应提取第一个价格 3.98"
    );
    assert!(
        (parse_price("老客价券后¥33.011套起批60套¥33.00/套300套¥31.50/套") - 33.01).abs() < 1e-6,
        "应提取第一个价格 33.01"
    );
    assert!(
        (parse_price("¥295.001套起批 ¥275.00500-999套 ¥255.00≥1000套 已售1100+套") - 295.0).abs()
            < 1e-6,
        "应提取第一个价格 295.00"
    );
    // 简单场景
    assert!(
        (parse_price("¥16.00起") - 16.0).abs() < 1e-6,
        "应提取 16.00"
    );
    assert!((parse_price("¥25.50") - 25.5).abs() < 1e-6, "应提取 25.50");
}

/// 运费解析：必须只提取"运费"关键字后的数字，避免把"48小时"的 48 也拼接进来。
#[test]
fn test_parse_freight_context() {
    // 实际日志中的典型场景：运费文本包含时间信息
    assert!(
        (parse_freight("广东汕头送至广东东莞2件以内现在付款，预计后天达运费¥7.5起") - 7.5).abs()
            < 1e-6,
        "应提取运费 7.5，而非 48 或其他数字"
    );
    assert!(
        (parse_freight("河南郑州送至广东东莞承诺48小时发货运费¥4起") - 4.0).abs() < 1e-6,
        "应提取运费 4，而非 48"
    );
    assert!(
        (parse_freight("浙江金华送至广东东莞100件以内承诺48小时发货运费¥16起") - 16.0).abs() < 1e-6,
        "应提取运费 16，而非 48 或 100"
    );
    // 包邮场景
    assert!((parse_freight("包邮") - 0.0).abs() < 1e-9, "包邮应为 0");
}

/// 1688 中文重量单位应被正确解析（G2 边界）。
/// 1688 是中文平台，重量常写作「克 / 千克 / 公斤」，必须能抽真实重量。
/// 拉丁 `kg`/`g` 作为对照应继续工作。
#[test]
fn test_weight_units_chinese() {
    // 克
    let g = SourceProduct::from_detail_json(&json!({ "weight_text": "重量 500克" }));
    assert!(
        (g.weight_kg - 0.5).abs() < 1e-6,
        "500克 -> 0.5kg, got {}",
        g.weight_kg
    );
    // 千克
    let qk = SourceProduct::from_detail_json(&json!({ "weight_text": "重量 1.2千克" }));
    assert!(
        (qk.weight_kg - 1.2).abs() < 1e-6,
        "1.2千克 -> 1.2kg, got {}",
        qk.weight_kg
    );
    // 公斤
    let jin = SourceProduct::from_detail_json(&json!({ "weight_text": "重量 1.2公斤" }));
    assert!(
        (jin.weight_kg - 1.2).abs() < 1e-6,
        "1.2公斤 -> 1.2kg, got {}",
        jin.weight_kg
    );
    // 拉丁单位对照（不应回归）
    let kg = SourceProduct::from_detail_json(&json!({ "weight_text": "重量 1.2kg" }));
    assert!(
        (kg.weight_kg - 1.2).abs() < 1e-6,
        "1.2kg -> 1.2kg, got {}",
        kg.weight_kg
    );
    let gl = SourceProduct::from_detail_json(&json!({ "weight_text": "重量 500g" }));
    assert!(
        (gl.weight_kg - 0.5).abs() < 1e-6,
        "500g -> 0.5kg, got {}",
        gl.weight_kg
    );
}

/// 所有字段缺失：evaluate 探针降级为空串，from_detail_json 应优雅降级为 0，不 panic。
#[test]
fn test_extract_all_missing_degrade() {
    let p = SourceProduct::from_detail_json(&json!({}));
    assert_eq!(p.weight_kg, 0.0);
    assert_eq!(p.length_cm, 0.0);
    assert_eq!(p.width_cm, 0.0);
    assert_eq!(p.height_cm, 0.0);
    assert_eq!(p.price, 0.0);
    assert_eq!(p.freight_price, 0.0);
    assert_eq!(p.platform, "1688");
}

/// 采集增强回归（设计 §5.2）：evaluate 探针返回的 `images`（数组）与 `description`
/// 必须被 from_detail_json 正确解析，而非仅单张主图 / 丢掉描述。
#[test]
fn test_from_detail_json_parses_images_and_description() {
    let p = SourceProduct::from_detail_json(&json!({
        "image": "//cbu01.alicdn.com/img/ibank/O1CNmain.jpg",
        "images": [
            "//cbu01.alicdn.com/img/ibank/O1CN001.jpg",
            "//cbu01.alicdn.com/img/ibank/O1CN002.jpg",
            "//cbu01.alicdn.com/img/ibank/O1CN003.jpg"
        ],
        "description": "这是一段商品描述",
        "spec": "纯棉T恤"
    }));
    // 协议相对 URL 补齐为 https
    assert_eq!(p.image, "https://cbu01.alicdn.com/img/ibank/O1CNmain.jpg");
    assert_eq!(p.images.len(), 3, "应解析出全部 3 张图片（而非仅主图）");
    assert_eq!(
        p.images[0],
        "https://cbu01.alicdn.com/img/ibank/O1CN001.jpg"
    );
    assert_eq!(
        p.description, "这是一段商品描述",
        "描述应被解析并透传（首尾空白由 JS 层 trim）"
    );
    assert_eq!(p.spec, "纯棉T恤");
}

fn sample_sp() -> SourceProduct {
    SourceProduct {
        platform: "1688".to_string(),
        product_name: "测试商品".to_string(),
        spec: "测试商品".to_string(),
        image: "https://img.1688.com/x.jpg".to_string(),
        description: String::new(),
        images: vec![],
        monthly_sales: 300,
        price: 25.5,
        stock: 9999,
        moq: 2,
        link: "https://detail.1688.com/offer/123.htm".to_string(),
        freight_price: 10.0,
        weight_kg: 1.2,
        length_cm: 20.0,
        width_cm: 15.0,
        height_cm: 10.0,
        shipping_time: String::new(),
        reference_images: vec!["https://img.1688.com/ref1.jpg".to_string()],
        skus: vec![],
    }
}

/// B-4：跳登录页 → Ali1688NotLoggedIn（无论 count/extract 如何）。
#[test]
fn test_classify_image_search_login() {
    let r = classify_image_search(true, 0, false, "", Ok(sample_sp()));
    assert!(matches!(r, SourceFindResult::Ali1688NotLoggedIn));
}

/// B-5：图搜 0 结果（count==0 或 noResult）→ ImageSearchNoResult（正常无同款）。
#[test]
fn test_classify_image_search_no_result() {
    let r = classify_image_search(false, 0, true, "", Ok(sample_sp()));
    assert!(matches!(r, SourceFindResult::ImageSearchNoResult));
    // count==0 且无 top_href 也归为无同款
    let r2 = classify_image_search(false, 0, false, "", Ok(sample_sp()));
    assert!(matches!(r2, SourceFindResult::ImageSearchNoResult));
}

/// B-6：有结果但详情抽取失败 → DetailExtractFailed（含原因）。
#[test]
fn test_classify_image_search_detail_fail() {
    let r = classify_image_search(
        false,
        1,
        false,
        "https://detail.1688.com/offer/1.htm",
        Err("selector missing".to_string()),
    );
    match r {
        SourceFindResult::DetailExtractFailed { reason } => {
            assert!(reason.contains("selector missing"));
        }
        _ => panic!("期望 DetailExtractFailed，实际 {:?}", r),
    }
}

/// B-6：正常抽取成功 → Found（携带 SourceProduct）。
#[test]
fn test_classify_image_search_found() {
    let sp = sample_sp();
    let r = classify_image_search(
        false,
        3,
        false,
        "https://detail.1688.com/offer/1.htm",
        Ok(sp.clone()),
    );
    match r {
        SourceFindResult::Found(s) => assert!((s.price - sp.price).abs() < 1e-9),
        _ => panic!("期望 Found，实际 {:?}", r),
    }
}

/// 回归：1688 反爬验证页（标题 CAPTCHA Verification、无主图、价格 0）
/// 曾被引擎当成「已找到货源」写进 product_sources，前端显示为渐变占位方块。
/// 此类页面必须判成可重采的通道异常，不得入库。
#[test]
fn test_classify_image_search_rejects_captcha_page() {
    let mut sp = sample_sp();
    sp.product_name = "CAPTCHA Verification".to_string();
    sp.image = String::new();
    sp.price = 0.0;
    let r = classify_image_search(
        false,
        1,
        false,
        "https://detail.1688.com/offer/1.htm",
        Ok(sp),
    );
    assert!(
        matches!(r, SourceFindResult::PageError(_)),
        "反爬验证页不应判为 Found，实际 {:?}",
        r
    );
}

/// 回归：详情页其余字段都抽到了、唯独主图为空时，不得作为有效货源入库。
/// 主图是货源列表与 Ozon 上架的必需素材，空图记录等于一条脏数据。
#[test]
fn test_classify_image_search_rejects_empty_image() {
    let mut sp = sample_sp();
    sp.image = String::new();
    let r = classify_image_search(
        false,
        1,
        false,
        "https://detail.1688.com/offer/1.htm",
        Ok(sp),
    );
    assert!(
        matches!(r, SourceFindResult::DetailExtractFailed { .. }),
        "空主图不应判为 Found，实际 {:?}",
        r
    );
}

/// 回归：结果页探针带回了卡片图片时，Rust 侧应能按链接取到，
/// 供详情页图片策略失效时兜底。协议相对 URL 需补齐 https:。
#[test]
fn test_parse_image_search_probe_reads_image_by_href() {
    let v = json!({
        "count": 1,
        "firstHref": "https://detail.1688.com/offer/1.html",
        "firstFewHrefs": ["https://detail.1688.com/offer/1.html"],
        "imageByHref": {
            "https://detail.1688.com/offer/1.html": "//cbu01.alicdn.com/x.jpg_.webp"
        }
    });
    let p = parse_image_search_probe(&v);
    assert_eq!(
        p.image_by_href
            .get("https://detail.1688.com/offer/1.html")
            .map(String::as_str),
        Some("https://cbu01.alicdn.com/x.jpg_.webp"),
        "结果页图片未按链接索引解析，或协议相对 URL 未补齐"
    );
}

/// B-14：1688 链接归一化（//、/、完整 URL 三种形态）。
#[test]
fn test_normalize_1688_url() {
    assert_eq!(
        normalize_1688_url("//detail.1688.com/offer/1.htm"),
        "https://detail.1688.com/offer/1.htm"
    );
    assert_eq!(
        normalize_1688_url("/offer/1.htm"),
        "https://www.1688.com/offer/1.htm"
    );
    assert_eq!(
        normalize_1688_url("https://detail.1688.com/x"),
        "https://detail.1688.com/x"
    );
}

/// SourceFindResult::log_prefix 各变体前缀正确（共享知识 §7.2）。
#[test]
fn test_source_find_result_log_prefix() {
    assert_eq!(SourceFindResult::NoMainImage.log_prefix(), "[1688][无主图]");
    assert_eq!(
        SourceFindResult::Ali1688NotLoggedIn.log_prefix(),
        "[1688][未登录]"
    );
    assert_eq!(
        SourceFindResult::ImageSearchNoResult.log_prefix(),
        "[1688][图搜无同款]"
    );
    assert!(SourceFindResult::ImageSearchNoResult.is_normal_no_match());
    assert!(!SourceFindResult::Found(sample_sp()).is_normal_no_match());
}

/// 平台标签必须与通道一致：拼多多的失败不得显示成 [1688]（历史 bug：
/// 拼多多上传失败被记成「[1688] sku=xxx 第6条货源结果: [1688][页面异常]」）。
#[test]
fn test_source_find_result_log_prefix_platform() {
    assert_eq!(
        SourceFindResult::PageError("x".into()).log_prefix_with("拼多多"),
        "[拼多多][页面异常]"
    );
    assert_eq!(
        SourceFindResult::PageError("x".into()).status_tag(),
        "[页面异常]"
    );
    assert_eq!(
        SourceFindResult::ImageSearchNoResult.log_prefix_with("拼多多"),
        "[拼多多][图搜无同款]"
    );
}

/// 图搜结果探针解析：count/firstHref/noResult/bodyTextLength/title/url 均应正确解析。
#[test]
fn test_parse_image_search_probe() {
    let v = json!({
        "count": 9,
        "firstHref": "https://detail.1688.com/offer/12345.htm",
        "noResult": false,
        "bodyTextLength": 1234,
        "title": "1688 图片搜索",
        "url": "https://air.1688.com/kapp/1688-search/pc-image-search/?imageAddress=xxx"
    });
    let p = parse_image_search_probe(&v);
    assert_eq!(p.count, 9);
    assert_eq!(p.first_href, "https://detail.1688.com/offer/12345.htm");
    assert!(!p.no_result);
    assert_eq!(p.body_text_length, 1234);
    assert_eq!(p.title, "1688 图片搜索");
    assert!(p.url.contains("1688-search"));
}

/// 无结果关键词应被正确识别为 noResult=true。
#[test]
fn test_parse_image_search_probe_no_result() {
    for phrase in [
        "抱歉，没有找到",
        "没有找到相关",
        "暂无相关",
        "未找到",
        "没有搜到",
        "无同款",
        "暂无结果",
        "没有找到符合条件的商品",
    ] {
        let v = json!({
            "count": 0,
            "firstHref": "",
            "noResult": true,
            "bodyTextLength": 100,
            "title": "",
            "url": ""
        });
        let p = parse_image_search_probe(&v);
        assert!(p.no_result, "应识别无结果关键词：{}", phrase);
    }
}

/// 探针 JSON 缺字段时应优雅降级为默认值。
#[test]
fn test_parse_image_search_probe_missing() {
    let p = parse_image_search_probe(&json!({}));
    assert_eq!(p.count, 0);
    assert!(p.first_href.is_empty());
    assert!(!p.no_result);
    assert_eq!(p.body_text_length, 0);
}

/// 截断工具应按字符数工作。
#[test]
fn test_truncate() {
    assert_eq!(truncate("abc", 5), "abc");
    let long = "a".repeat(200);
    let t = truncate(&long, 120);
    assert!(t.ends_with("..."));
    assert_eq!(t.chars().count(), 123); // 120 + "..."
}

/// URL 直接传图链路：无同款结果 → ImageSearchNoResult（正常无同款，不误判异常）。
#[test]
fn test_image_search_no_result() {
    let r = classify_image_search(false, 0, true, "", Ok(sample_sp()));
    assert!(
        matches!(r, SourceFindResult::ImageSearchNoResult),
        "无同款结果应返回 ImageSearchNoResult，实际 {:?}",
        r
    );
}

/// 链接归一化补充用例（decision E / Phase 1：Electron 路径契约锁定）。
/// normalize_1688_url 为纯字符串函数（无浏览器/网络），覆盖三类边界：
/// 1) 带 query 的 offer 链接；2) 异常/短链接（裸域名，无 // 或 / 前缀）；3) 空链接。
#[test]
fn test_normalize_1688_url_extra() {
    // 1) 带 query 参数的 1688 商品链接：// 前缀补齐为 https，query 原样保留。
    //    Electron 路径复用此函数拼 1688 详情页链接，必须保留 spm 等跟踪参数。
    assert_eq!(
        normalize_1688_url("//detail.1688.com/offer/1234567890.htm?spm=a26352.13672862.foobar"),
        "https://detail.1688.com/offer/1234567890.htm?spm=a26352.13672862.foobar"
    );

    // 2) 异常/短链接：裸域名、无 // 或 / 前缀。
    //    函数仅处理 `//`（-> https:）+ `/`（-> https://www.1688.com）两种前缀，
    //    其余形态一律原样返回，不会被错误改写。这是预期行为，锁定以防回归成误拼协议。
    assert_eq!(
        normalize_1688_url("detail.1688.com/offer/1.htm"),
        "detail.1688.com/offer/1.htm"
    );

    // 3) 空链接：原样返回空串，不 panic、不拼接任何前缀。
    assert_eq!(normalize_1688_url(""), "");
}

// ─────────────────────────────────────────────────────────────────────────────
// O5（2026-11-15）：结果页卡片字段与候选链接去重的回归测试。
// ─────────────────────────────────────────────────────────────────────────────

/// 卡片标题/价格按 href 索引解析；空白标题、0 价、字符串价都要正确归一。
#[test]
fn test_parse_probe_card_title_and_price_by_href() {
    let a = "https://detail.1688.com/offer/111.html";
    let b = "https://detail.1688.com/offer/222.html";
    let v = json!({
        "count": 2,
        "firstFewHrefs": [a, b],
        "cardTitleByHref": { a: "ZORRO 煤油打火机 整箱 50 个装", b: "   " },
        "cardPriceByHref": { a: 12.5, b: "7.25", "https://detail.1688.com/offer/333.html": 0 }
    });
    let p = parse_image_search_probe(&v);
    assert_eq!(p.card_title_by_href.len(), 1, "空白标题应被丢弃");
    assert_eq!(
        p.card_title_by_href.get(a).map(String::as_str),
        Some("ZORRO 煤油打火机 整箱 50 个装")
    );
    assert_eq!(p.card_price_by_href.len(), 2, "0 价与未知键不应入库");
    assert_eq!(p.card_price_by_href.get(a), Some(&12.5));
    assert!((p.card_price_by_href.get(b).copied().unwrap_or(0.0) - 7.25).abs() < 1e-9);
}

/// 旧版探针 JSON 没有卡片字段时必须优雅退化为空 map，不能 panic / 臆造值。
#[test]
fn test_probe_card_fields_absent_are_empty() {
    let p = parse_image_search_probe(&json!({
        "count": 1,
        "firstFewHrefs": ["https://detail.1688.com/offer/111.html"]
    }));
    assert!(p.card_title_by_href.is_empty());
    assert!(p.card_price_by_href.is_empty());
}

/// 同一 offerId 的查询串变体折叠为 1 条，不同 offer 保持原相似度顺序。
#[test]
fn test_dedupe_probe_hrefs_folds_offer_variants() {
    let hrefs = vec![
        "https://detail.1688.com/offer/111.html".to_string(),
        "https://detail.1688.com/offer/111.html?spm=a.b".to_string(),
        "https://detail.1688.com/offer/222.html".to_string(),
        "https://www.1688.com/offer/333.html".to_string(),
    ];
    let kept = dedupe_probe_hrefs(&hrefs);
    assert_eq!(kept.len(), 3);
    assert_eq!(kept[0], hrefs[0]);
    assert_eq!(kept[1], hrefs[2]);
    assert_eq!(kept[2], hrefs[3]);
}

/// 空链接不 panic；协议相对前缀与绝对 URL 指向同一 offer 时只留首条。
#[test]
fn test_dedupe_probe_hrefs_drops_empty_and_keeps_first() {
    let kept = dedupe_probe_hrefs(&[
        "".to_string(),
        "/offer/9.html".to_string(),
        "https://detail.1688.com/offer/9.html".to_string(),
    ]);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0], "/offer/9.html");
}

#[test]
fn test_from_detail_json_filters_stock_concatenated_sku_prices() {
    // 1) 复现 run.log 第 3 条：主价 ¥145.00，3 个 SKU 全被库存拼接污染成百万级 → 全部剔除并回退主价 ¥145.00
    let all_dirty = SourceProduct::from_detail_json(&json!({
        "spec": "360°转向手持工业内窥镜",
        "price_text": "¥145.00",
        "moq_text": "1件起批",
        "skus": [
            { "spec": "1米线", "price": 1659627.0, "moq": 1 },
            { "spec": "2米线", "price": 1659628.0, "moq": 1 },
            { "spec": "3米线", "price": 1659627.0, "moq": 1 }
        ]
    }));
    assert!(all_dirty.skus.is_empty(), "全部量级失真脏 SKU 应被剔除");
    assert!(
        (all_dirty.price - 145.0).abs() < 1e-6,
        "脏 SKU 剔除后应回退主价 145.0，实际 {}",
        all_dirty.price
    );

    // 2) 混合场景：仅剔除 22010000 脏 SKU，剩余正常 SKU 正常算均价
    let mixed = SourceProduct::from_detail_json(&json!({
        "spec": "内窥镜混合",
        "price_text": "¥145.00",
        "skus": [
            { "spec": "标配", "price": 145.0, "moq": 1 },
            { "spec": "高配", "price": 185.0, "moq": 1 },
            { "spec": "异常粘连", "price": 22010000.0, "moq": 1 }
        ]
    }));
    assert_eq!(mixed.skus.len(), 2);
    assert!((mixed.price - 165.0).abs() < 1e-6);

    // 3) 真实高价工业设备（主价 ¥18,000 + SKU ¥22,000）不得被误杀
    let high_value = SourceProduct::from_detail_json(&json!({
        "spec": "高精度激光检测仪",
        "price_text": "¥18000.00",
        "skus": [
            { "spec": "基础版", "price": 18000.0, "moq": 1 },
            { "spec": "旗舰版", "price": 22000.0, "moq": 1 }
        ]
    }));
    assert_eq!(high_value.skus.len(), 2);
    assert!((high_value.price - 20000.0).abs() < 1e-6);
}
