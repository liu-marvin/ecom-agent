//! 用系统默认浏览器打开外部链接。
//!
//! 打包后的 Tauri 窗口加载 `http://127.0.0.1:8000`（axum 后端托管），Tauri 将该
//! origin 判为远程页面；若 capability 未放行远程 URL，opener / shell 插件的 IPC
//! 会被 ACL 拒绝。本模块提供一条不依赖 Tauri IPC 的路径：
//! 前端同源 `POST /api/open-external` → axum → 系统默认浏览器。
//!
//! 安全约束：只接受显式 `http` / `https`，URL 作为独立 argv 传入，不拼 shell 字符串。

use std::process::Command;
use url::Url;

/// 校验外部链接：必须是带域名的 http(s) 绝对 URL。
///
/// 刻意不补全协议——协议补全由前端 `openExternal` 负责，这里只做白名单，
/// 避免 `javascript:` / `file:` / 自定义 scheme 被拼成可打开的 URL。
pub fn validate_external_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("链接为空".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("链接格式无效: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => return Err(format!("不支持的链接协议: {other}")),
    }
    if parsed.host_str().unwrap_or("").is_empty() {
        return Err("链接缺少域名".to_string());
    }
    Ok(parsed.to_string())
}

/// 调用系统默认浏览器打开链接。`open` / `xdg-open` 均立即返回，不阻塞请求线程。
pub fn open_in_browser(url: &str) -> Result<(), String> {
    let validated = validate_external_url(url)?;

    // explorer.exe 打开成功也可能返回非 0 退出码，只校验能否启动。
    if cfg!(target_os = "windows") {
        return Command::new("explorer.exe")
            .arg(&validated)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("启动浏览器失败: {e}"));
    }

    let status = if cfg!(target_os = "macos") {
        Command::new("open").arg(&validated).status()
    } else {
        Command::new("xdg-open").arg(&validated).status()
    }
    .map_err(|e| format!("启动浏览器失败: {e}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("打开浏览器失败: {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::validate_external_url;

    #[test]
    fn accepts_http_and_https_urls() {
        assert_eq!(
            validate_external_url("https://www.ozon.ru/product/foo-123/").unwrap(),
            "https://www.ozon.ru/product/foo-123/"
        );
        assert!(validate_external_url("http://detail.1688.com/offer/1.html").is_ok());
    }

    #[test]
    fn rejects_non_http_schemes() {
        for raw in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "mailto:a@b.com",
        ] {
            assert!(validate_external_url(raw).is_err(), "应拒绝: {raw}");
        }
    }

    #[test]
    fn rejects_empty_malformed_and_scheme_relative() {
        for raw in [
            "",
            "   ",
            "www.ozon.ru/product/1",
            "//ozon.ru/product/1",
            "not a url",
        ] {
            assert!(validate_external_url(raw).is_err(), "应拒绝: {raw}");
        }
    }
}
