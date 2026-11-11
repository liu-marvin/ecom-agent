//! composer-api 的 HTTP 层：构建端点 URL、构造浏览器请求头、发起带 cookie jar 的请求。
//!
//! 承载 `fetch_composer_json` / `build_composer_api_url` / `composer_request_headers`。
//! 均为行为不变的搬移。

use reqwest::cookie::Jar;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, USER_AGENT};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::{COMPOSER_API_TIMEOUT_SECS, EnrichmentOrchestrator};

impl EnrichmentOrchestrator {
    /// 根据 Ozon 商品页 URL 构建 composer-api JSON 端点 URL。
    /// 内部 url 参数需要 form_urlencoded，否则内层 `?at=...&sh=...` 会破坏外层 query。
    pub(crate) fn build_composer_api_url(ozon_url: &str) -> String {
        let encoded: String = url::form_urlencoded::byte_serialize(ozon_url.as_bytes()).collect();
        format!(
            "https://www.ozon.ru/api/composer-api.bx/page/json/v2?url={}",
            encoded
        )
    }

    /// 请求 composer-api，带超时、cookie jar 和完整浏览器请求头。
    ///
    /// 修复点：
    /// 1) Ozon 会先返回 307 设置 `__Secure-ETC` 等反爬 cookie；让 `reqwest` 维护一个
    ///    Cookie Jar 并在重定向时自动回带，否则会陷入 307 死循环；
    /// 2) 把用户配置的 `ozon.session_cookie` 种进 Jar，作为身份凭证；
    /// 3) 调用前先对【首页】做一次「热身」GET，再对商品页热身一次，让反爬 cookie 在
    ///    Jar 中落位，随后复用同一个 Jar 请求 API；若 API 被 antibot 403，则不再内部重试，
    ///    直接报错，交由 try_api_detail / try_api_reviews 的循环 break 走 DOM 回退。
    /// 4) `Referer` 使用真实商品页 URL（而非首页），更接近浏览器 fetch 行为；
    /// 5) 不再手动设置 `Accept-Encoding`：reqwest 0.12 在启用 gzip/deflate 特性后会
    ///    自动协商并解压，手动设置反而会让响应体保持压缩字节（表现为二进制乱码）。
    pub(crate) async fn fetch_composer_json(
        url: &str,
        cookie: &str,
        referer: &str,
    ) -> anyhow::Result<Value> {
        log::info!("composer API request: ---->{}", url);

        if cookie.trim().is_empty() {
            anyhow::bail!("composer API skipped: ozon.session_cookie is empty");
        }

        // 初始化 Cookie Jar，并把用户配置的 Ozon Cookie 种到 ozon.ru 域下。
        let jar = Arc::new(Jar::default());
        let seed_url = reqwest::Url::parse("https://www.ozon.ru/")?;
        let mut seeded = 0usize;
        for part in cookie.split(';') {
            let part = part.trim();
            if part.is_empty() || !part.contains('=') {
                continue;
            }
            jar.add_cookie_str(part, &seed_url);
            seeded += 1;
        }
        log::info!(
            "composer API seeded {} cookie(s) from ozon.session_cookie",
            seeded
        );

        // ★ 2026-11-11 默认全链路直连：Cargo.toml 已编译期关闭 reqwest 的
        // system-proxy（不再读 macOS scutil），但 hyper-util 的 from_system() 仍会
        // 无条件读 HTTP_PROXY/HTTPS_PROXY/ALL_PROXY；这些变量由进程入口
        // egress::enforce_direct_egress() 清除。此处再显式 no_proxy() 双保险。
        // 代理出口 IP 曾被 Ozon 反爬整类拦截（首页热身即 403 / antibot），故直连住宅 IP。
        // 仅当显式设置 OZON_PROXY_URL / ozon.proxy_url（默认关闭的回滚开关）时才走代理。
        let mut client_builder = crate::egress::direct_builder()
            .cookie_provider(jar.clone())
            .redirect(reqwest::redirect::Policy::limited(10))
            .timeout(Duration::from_secs(COMPOSER_API_TIMEOUT_SECS));
        match crate::config::proxy_url() {
            Some(p) => {
                client_builder = client_builder.proxy(
                    reqwest::Proxy::all(&p).map_err(|e| anyhow::anyhow!("代理地址非法: {}", e))?,
                );
            }
            None => {
                client_builder = client_builder.no_proxy();
            }
        }
        let client = client_builder.build()?;

        // 热身：先对【首页】GET 建立反爬 cookie 上下文（同一 Jar 复用）。
        // Ozon 对首页更宽松，通常 307 种下 `__Secure-ETC` / `abt_data` / `__rr`，
        // 而这些 `.ozon.ru` cookie 会被后续 API 调用自动复用。直接热身商品页反而常被
        // 403 antibot 直接拦截（此前的问题）。即使热身返回非 2xx 也不影响后续——只关心 Set-Cookie。
        let warm_headers = Self::composer_request_headers("");
        match client
            .get("https://www.ozon.ru/")
            .headers(warm_headers.clone())
            .send()
            .await
        {
            Ok(w) => log::debug!("composer warm-up(home) status: ---->{}", w.status()),
            Err(e) => log::warn!(
                "composer warm-up(home) request failed (non-fatal), continuing: {}",
                e
            ),
        }
        // 再热身商品页（种下商品级上下文；能 200 更好，403 也不影响）。
        match client.get(referer).headers(warm_headers).send().await {
            Ok(w) => log::debug!("composer warm-up(product) status: ---->{}", w.status()),
            Err(e) => log::warn!(
                "composer warm-up(product) request failed (non-fatal), continuing: {}",
                e
            ),
        }

        let headers = Self::composer_request_headers(referer);
        log::info!("composer API headers: ---->{:?}", headers);

        // 首跳：发起 API 请求。
        let resp = client.get(url).headers(headers.clone()).send().await?;
        let status = resp.status();
        log::info!("composer API status: ---->{}", status);

        if let Some(ct) = resp.headers().get(reqwest::header::CONTENT_TYPE) {
            log::info!(
                "composer API content-type: {:?}",
                ct.to_str().unwrap_or("<invalid>")
            );
        }
        if let Some(loc) = resp.headers().get(reqwest::header::LOCATION) {
            log::warn!(
                "composer API redirect location: {:?}",
                loc.to_str().unwrap_or("<invalid>")
            );
        }

        if status.is_redirection() {
            anyhow::bail!("composer API returned redirect {}", status);
        }
        if !status.is_success() {
            // 启用 gzip/deflate 后 reqwest 会自动解压，这里 text() 拿到的是可读文本。
            let is_antibot = resp.headers().get("ozon-antibot").is_some();
            let body_text = resp.text().await.unwrap_or_default();
            let preview: String = body_text.chars().take(512).collect();
            if is_antibot {
                // antibot 拦截：纯服务端客户端带失效 cookie 几乎必败，函数内重试无意义，
                // 直接报错，交由 try_api_detail / try_api_reviews 的循环 break 走 DOM 回退。
                log::warn!(
                    "composer API antibot blocked ({}): ozon.session_cookie likely stale/expired, refresh from a logged-in browser. body: {}",
                    status, preview
                );
                anyhow::bail!("composer API antibot blocked: {}", status);
            }
            log::warn!("composer API error body preview: {}", preview);
            anyhow::bail!("composer API returned {}: {}", status, preview);
        }
        let json: Value = resp.json().await?;
        Ok(json)
    }

    /// 构造 composer-api 所需的浏览器请求头。
    /// 注意：不设置 `Accept-Encoding`，交由 reqwest 在启用 gzip/deflate 特性后自动协商并解压。
    pub(crate) fn composer_request_headers(referer: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(
            reqwest::header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("ru-RU,ru;q=0.9,en-US;q=0.8,en;q=0.7"),
        );
        headers.insert(
            USER_AGENT,
            HeaderValue::from_static(
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36",
            ),
        );
        headers.insert(
            HeaderName::from_static("sec-ch-ua"),
            HeaderValue::from_static(
                r#""Not;A=Brand";v="8", "Chromium";v="150", "Google Chrome";v="150""#,
            ),
        );
        headers.insert(
            HeaderName::from_static("sec-ch-ua-mobile"),
            HeaderValue::from_static("?0"),
        );
        headers.insert(
            HeaderName::from_static("sec-ch-ua-platform"),
            HeaderValue::from_static("\"macOS\""),
        );
        headers.insert(
            HeaderName::from_static("sec-fetch-site"),
            HeaderValue::from_static("same-origin"),
        );
        headers.insert(
            HeaderName::from_static("sec-fetch-mode"),
            HeaderValue::from_static("cors"),
        );
        headers.insert(
            HeaderName::from_static("sec-fetch-dest"),
            HeaderValue::from_static("empty"),
        );
        headers.insert(
            HeaderName::from_static("origin"),
            HeaderValue::from_static("https://www.ozon.ru"),
        );
        // Referer：商品页用真实 URL；空串（热身）回退到首页。
        let referer_val = if referer.trim().is_empty() {
            "https://www.ozon.ru/"
        } else {
            referer
        };
        if let Ok(v) = HeaderValue::from_str(referer_val) {
            headers.insert(reqwest::header::REFERER, v);
        }
        headers
    }
}
