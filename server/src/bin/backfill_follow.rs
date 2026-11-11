//! 存量回填 CLI：为「跟卖数据缺失」的已采集商品重跑深度采集（deep_collect）。
//!
//! 背景（2026-11-08）：列表页卡片没有跟卖信息，首采入库时
//! `follow_seller_count` / `follow_lowest_price` 恒为 0；而核价天花板是
//! 「采集价与跟卖最低价的平均」（profit::market_ceiling_rub），跟卖缺失会让
//! 天花板退化为采集价单极，定价系统性偏高。本工具对存量缺跟卖的商品逐个
//! 打开详情页补采，并在成功后自动按平均天花板重算定价。
//!
//! 用法（DATA_DIR 指向 app.db 所在目录）：
//!   DATA_DIR="$HOME/Library/Application Support/AI选品工具" \
//!     cargo run --release --bin backfill-follow -- --limit 50
//!   ... --ids 645,646   按商品 id 定点重跑
//!   ... --offers --limit 50  只补「跟卖报价分布」（P25 核价数据源），
//!                           即使已有跟卖最低价也会重跑
//!
//! 需要本机已配置 Electron 应用路径（config.browser.electron_app_path）。

use ai_tool_core::application::pdp_field_service;
use ai_tool_core::persistence::blocking;
use serde_json::{json, Value};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();

    let args: Vec<String> = std::env::args().collect();
    let mut limit: i64 = 50;
    let mut ids: Vec<i64> = Vec::new();
    let mut offers_only = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--offers" => {
                offers_only = true;
                i += 1;
            }
            "--limit" => {
                if let Some(v) = args.get(i + 1) {
                    limit = v.parse().unwrap_or(50);
                }
                i += 2;
            }
            "--ids" => {
                if let Some(v) = args.get(i + 1) {
                    ids = v
                        .split(',')
                        .filter_map(|s| s.trim().parse::<i64>().ok())
                        .collect();
                }
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }

    // --offers：补「跟卖报价分布」。老行只有跟卖最低价、没有 200+ 条分布，
    // 不能用 follow_lowest_price 是否有值来判断，必须看 follow_offers_json。
    let missing = if offers_only {
        "COALESCE(follow_offers_json, '[]') IN ('', '[]')"
    } else {
        "COALESCE(follow_lowest_price, 0) <= 0"
    };
    let targets: Vec<i64> = if !ids.is_empty() {
        ids
    } else {
        let sql = format!(
            "SELECT id FROM collected_products \
             WHERE ozon_url <> '' AND {} \
             ORDER BY id DESC LIMIT ?",
            missing
        );
        let rows = blocking::query_vals(sql, vec![json!(limit)]).await?;
        rows.iter()
            .filter_map(|r| r.get("id").and_then(|x| x.as_i64()))
            .collect()
    };

    if targets.is_empty() {
        println!("没有需要回填的商品（所有记录均已有跟卖最低价）");
        return Ok(());
    }
    println!("待回填商品 {} 个: {:?}", targets.len(), targets);

    let result: Value = pdp_field_service::deep_collect(targets).await?;
    println!("回填完成: {}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
