//! `pdp_field_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// 守卫：新增落库字段时必须同时改 SQL 与参数，否则这条会先红。
#[test]
fn test_pdp_update_params_match_sql_placeholders() {
    let p = pdp_update_params(1, &PdpFields::default());
    assert_eq!(
        p.len(),
        count_placeholders(PDP_UPDATE_SQL),
        "PDP 回写参数个数必须等于 SQL 占位符个数"
    );
}

/// 守卫：这两列曾经漏写（原价走 old_price、发货模式走 shipping_mode），
/// 补列时用的是「不覆盖列表页已有值」的语义，别被改成无条件覆盖。
#[test]
fn test_pdp_update_sql_covers_original_price_and_shipping_mode() {
    assert!(
        PDP_UPDATE_SQL.contains("old_price=COALESCE(?, old_price)"),
        "原价必须在列表页未采到时才由 PDP 补位"
    );
    assert!(
        PDP_UPDATE_SQL.contains("shipping_mode=CASE WHEN COALESCE(shipping_mode,'')='' THEN ?"),
        "发货模式必须仅在列表页为空时才补位"
    );
}

/// 守卫：跟卖字段「双轨」必须同时写两套列（2026-11-08 线上问题）。
///
/// 采集箱列表与「按跟卖价」核价读的是 `follow_seller_count` / `follow_lowest_price`，
/// 而 PDP 深采早期只写 `follow_count` / `follow_min_price`。结果是详情页明明采到
/// 「278 个卖家 / 最低 534 ₽」（SKU 3740778074 实测），采集箱仍显示 0 人 / ₽0.00。
/// 谁把这两列删掉，采集箱就会再次「跟卖永远是 0」。
#[test]
fn test_pdp_update_sql_syncs_follow_columns_for_collection_list() {
    assert!(
        PDP_UPDATE_SQL.contains("follow_seller_count=CASE WHEN ?>0 THEN ?"),
        "必须回写采集箱读的 follow_seller_count"
    );
    assert!(
        PDP_UPDATE_SQL.contains("follow_lowest_price=CASE WHEN ?>0 THEN ?"),
        "必须回写采集箱读的 follow_lowest_price"
    );
    assert!(
        PDP_UPDATE_SQL.contains("follow_count=?, follow_min_price=?"),
        "PDP 原有两列保持写入（兼容历史消费者）"
    );
}
