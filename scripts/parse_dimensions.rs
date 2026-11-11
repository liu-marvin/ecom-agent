//! 调用LLM解析1688商品尺寸图片

use ai_tool_core::llm;
use std::fs;

#[tokio::main]
async fn main() {
    let image_url = "https://cbu01.alicdn.com/img/ibank/O1CN019cWBYQ1J2li89nAVA_!!2222193340971-0-cib.jpg";
    
    println!("=== 调用LLM解析商品尺寸图片 ===\n");
    println!("图片URL: {}\n", image_url);
    
    let result = llm::parse_dimensions_from_image(image_url).await;
    
    println!("解析结果:");
    println!("{}", serde_json::to_string_pretty(&result).unwrap());
    
    // 保存到文件
    let output = "/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/dimensions_parsed.json";
    fs::write(output, serde_json::to_string_pretty(&result).unwrap())
        .expect("写入JSON失败");
    
    println!("\n结果已保存到: {}", output);
}
