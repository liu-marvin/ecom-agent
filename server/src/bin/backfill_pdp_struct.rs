//! 存量回填 CLI：对已采集的 Ozon 商品重跑 PDP 结构化补全（品牌 / 图集 / 特性 / 条码 / 尺寸）。
//!
//! 用法（工作目录须为 `server/`，与 `app.db` 同级）：
//!   cargo run --release --bin backfill-pdp-struct -- --limit 50
//!   cargo run --release --bin backfill-pdp-struct -- --limit 200 --all
//!   cargo run --release --bin backfill-pdp-struct -- --ids 594,609,622
//!
//! 参数：
//!   --limit N   最多处理 N 个商品（默认 30）
//!   --all       不筛选，按 id 倒序全量重跑（默认只补「特性/图集明显不完整」的）
//!   --ids LIST  按商品 id 定点重跑（逗号分隔，忽略 --all/缺字段筛选）
//!   --dump      只对第一个商品跑一次探针并打印原始 JSON（排查 Ozon widget 改版）
//!   --category URL --count N  打开类目页随机抽 N 个商品跑探针（不落库，验证字段覆盖）
//!   --reviews SKU[,SKU]       验证「不跳页采评论」通道（回传采集前后 URL，判断是否导航）
//!
//! 需要本机已配置 Electron 应用路径（config.browser.electron_app_path）；
//! 逐个商品导航并节流，避免触发 Ozon 限流。
use ai_tool_core::application::enrichment_orchestrator::{pdp_backfill, reviews_dump};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();

    let args: Vec<String> = std::env::args().collect();
    let mut limit = 30usize;
    let mut only_missing = true;
    let mut dump = false;
    let mut ids: Vec<i64> = Vec::new();
    let mut category = String::new();
    let mut count = 5usize;
    let mut skus: Vec<String> = Vec::new();
    let mut reviews: Vec<String> = Vec::new();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--limit" => {
                if let Some(v) = args.get(i + 1) {
                    limit = v.parse().unwrap_or(30);
                }
                i += 2;
            }
            "--all" => {
                only_missing = false;
                i += 1;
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
            "--dump" => {
                dump = true;
                i += 1;
            }
            "--category" => {
                if let Some(v) = args.get(i + 1) {
                    category = v.clone();
                }
                i += 2;
            }
            "--count" => {
                if let Some(v) = args.get(i + 1) {
                    count = v.parse().unwrap_or(5);
                }
                i += 2;
            }
            "--reviews" => {
                if let Some(v) = args.get(i + 1) {
                    reviews = v
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                i += 2;
            }
            "--sku" => {
                if let Some(v) = args.get(i + 1) {
                    skus = v
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                i += 2;
            }
            other => {
                eprintln!("[回填] 未知参数: {}", other);
                std::process::exit(2);
            }
        }
    }

    if !reviews.is_empty() {
        println!("[评论探针] 验证不跳页通道：{:?}", reviews);
        let out = reviews_dump::dump_reviews(&reviews).await?;
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    if !skus.is_empty() {
        println!("[探针] 按 SKU 直连 {} 个商品：{:?}", skus.len(), skus);
        let out = pdp_backfill::dump_skus(&skus).await?;
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    if !category.is_empty() {
        println!("[抽测] 类目页随机抽 {} 个商品：{}", count, category);
        let out = pdp_backfill::dump_category(&category, count).await?;
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    if !ids.is_empty() {
        limit = limit.max(ids.len());
    }

    if dump {
        let out = pdp_backfill::dump(limit, only_missing, &ids).await?;
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    println!(
        "[回填] 开始：limit={}, only_missing={}, ids={:?}（工作目录应为 server/，DB=./data/app.db）",
        limit, only_missing, ids
    );
    let summary = pdp_backfill::run(limit, only_missing, &ids).await?;
    println!("[回填] 完成：{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}
