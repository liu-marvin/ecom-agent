//! 调试脚本：dump ERP shadow DOM内容，查看实际格式

use ai_tool_core::browser;
use serde_json::json;
use std::fs;

const DEBUG_ERP_JS: &str = r#"
(() => {
  const result = {
    element_count: 0,
    samples: []
  };
  
  const maoziElements = Array.from(document.querySelectorAll('maozierp-ui'));
  result.element_count = maoziElements.length;
  
  for (let i = 0; i < Math.min(maoziElements.length, 3); i++) {
    const el = maoziElements[i];
    let shadowContent = '';
    let method = '';
    
    if (el.shadowRoot) {
      shadowContent = el.shadowRoot.textContent || '';
      method = 'shadowRoot';
    } else {
      const template = el.querySelector('template[shadowrootmode="open"]');
      if (template) {
        shadowContent = template.textContent || '';
        method = 'template';
      }
    }
    
    if (!shadowContent) {
      shadowContent = el.textContent || '';
      method = 'textContent';
    }
    
    // 提取前2000字符作为样本
    const sample = shadowContent.substring(0, 2000);
    
    // 尝试匹配关键字段
    const matches = {
      category: shadowContent.match(/类目[：:]\s*([^<\n]+)/)?.[1]?.trim() || null,
      rfbs: shadowContent.match(/rFBS[：:]\s*(\d+%)/i)?.[1] || null,
      fbp: shadowContent.match(/FBP[：:]\s*(\d+%)/i)?.[1] || null,
      monthly_sales: shadowContent.match(/月销量[：:]\s*(\d+)/)?.[1] || null,
      sales_amount: shadowContent.match(/月销售额[：:]\s*([^<\n]+)/)?.[1]?.trim() || null,
      turnover: shadowContent.match(/日周转[：:]\s*([^<\n]+)/)?.[1]?.trim() || null,
      ad_spend: shadowContent.match(/广告费[：:]\s*([^<\n]+)/)?.[1]?.trim() || null,
      sku: shadowContent.match(/SKU[：:]\s*(\d+)/i)?.[1] || null,
      weight: shadowContent.match(/重量[：:]\s*([^<\n]+)/)?.[1]?.trim() || null,
      dimensions: shadowContent.match(/长\s*宽\s*高[：:]\s*([^<\n]+)/)?.[1]?.trim() || null
    };
    
    result.samples.push({
      index: i,
      method: method,
      content_length: shadowContent.length,
      sample_text: sample,
      matches: matches
    });
  }
  
  return result;
})()
"#;

#[tokio::main]
async fn main() {
    println!("=== 调试ERP Shadow DOM内容 ===\n");
    
    let mut browser = browser::Browser::launch_without_extension()
        .await
        .expect("启动浏览器失败");
    
    let ozon_html = "/Users/marvin/Downloads/Товары из Китая — OZON.html";
    let ozon_url = format!("file://{}", ozon_html);
    
    let ozon_page = browser
        .open_page_with_domain(&ozon_url, "", ".ozon.ru")
        .await
        .expect("打开Ozon页面失败");
    
    let debug_data = ozon_page
        .evaluate(DEBUG_ERP_JS)
        .await
        .expect("执行调试脚本失败");
    
    let output = serde_json::to_string_pretty(&debug_data).unwrap();
    fs::write("/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/erp_debug.json", &output)
        .expect("写入调试文件失败");
    
    println!("调试数据已保存到: erp_debug.json");
    println!("\n元素数量: {}", debug_data["element_count"].as_i64().unwrap_or(0));
    
    if let Some(samples) = debug_data["samples"].as_array() {
        for sample in samples {
            println!("\n--- 样本 {} ---", sample["index"].as_i64().unwrap_or(0));
            println!("访问方式: {}", sample["method"].as_str().unwrap_or(""));
            println!("内容长度: {}", sample["content_length"].as_i64().unwrap_or(0));
            println!("\n匹配结果:");
            if let Some(matches) = sample["matches"].as_object() {
                for (key, value) in matches {
                    if !value.is_null() {
                        println!("  {}: {}", key, value.as_str().unwrap_or(""));
                    }
                }
            }
            println!("\n前500字符样本:");
            println!("{}", sample["sample_text"].as_str().unwrap_or("").chars().take(500).collect::<String>());
        }
    }
    
    browser.kill();
}
