//! 排查用：抓取 seller-tree 原始响应，查 cid=99999999 节点的真实 descriptionCategoryId。
//!
//! 用法：DATA_DIR="$PWD/data" cargo run --bin inspect-seller-tree-cid

use serde_json::Value;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        use ai_tool_core::browser_driver::{BrowserDriverFactory, BrowserDriverKind};

        let mut cfg = ai_tool_core::config::browser_driver_config();
        cfg.kind = BrowserDriverKind::EgoLite;
        let driver = BrowserDriverFactory::launch(BrowserDriverKind::EgoLite, &cfg).await?;

        let opts =
            ai_tool_core::application::ozon_catalog::SyncOptions::from_runtime("seller_cookie");
        // 打开卖家后台「添加商品」页（seller-ui 应用上下文）
        driver.open(&opts.seller_url, "").await?;

        let script = ai_tool_core::enrichment_probes::FETCH_SELLER_TREE_JS
            .replace("__COMPANY_ID__", &opts.company_id);
        let resp = driver.evaluate(&script).await?;

        if !resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            println!("抓取失败: {:?}", resp.get("err"));
            return Ok(());
        }
        let body = resp.get("body").and_then(|v| v.as_str()).unwrap_or("");
        let tree: Value = serde_json::from_str(body)?;

        // 递归找所有名为「Кино, музыка, видеоигры, софт」的节点，打印其原始 cid
        fn walk(node: &Value, path: &str, out: &mut Vec<(String, String, String)>) {
            let name = node
                .get("descriptionCategoryName")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let cid = node
                .get("descriptionCategoryId")
                .map(|v| v.to_string())
                .unwrap_or_default();
            let tid = node
                .get("descriptionTypeId")
                .map(|v| v.to_string())
                .unwrap_or_default();
            let here = format!("{path} > {name} (cid={cid}, tid={tid})");
            if name.contains("Кино") || name.contains("музыка") || cid == "99999999" {
                out.push((name.to_string(), cid, here.clone()));
            }
            if let Some(nodes) = node.get("nodes").and_then(|v| v.as_object()) {
                for child in nodes.values() {
                    walk(child, &here, out);
                }
            }
        }

        let mut found = Vec::new();
        if let Some(result) = tree.get("result").and_then(|v| v.as_object()) {
            for node in result.values() {
                walk(node, "", &mut found);
            }
        }

        println!("=== 匹配节点 ===");
        for (name, cid, path) in &found {
            println!("name={name} cid={cid}\n  path={path}");
        }
        if found.is_empty() {
            println!("未找到，打印顶层节点样例:");
            if let Some(result) = tree.get("result").and_then(|v| v.as_object()) {
                for (k, v) in result.iter().take(5) {
                    println!(
                        "  key={k} node={}",
                        serde_json::to_string(v)
                            .unwrap_or_default()
                            .chars()
                            .take(200)
                            .collect::<String>()
                    );
                }
            }
        }

        let _ = driver.kill().await;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}
