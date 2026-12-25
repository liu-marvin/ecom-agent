//! `pdd_source_collector.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// 上传跳转后的结果页 URL（真实形态，值本身 percent-encoded）。
const RESULT_URL: &str =
    "https://pifa.pinduoduo.com/search?imgUrl=https%3A%2F%2Fimg.pddugc.com%2Fa.jpg";

/// 首页（图搜入口）必须**不**被当成结果页 —— 本次修复的核心回归点。
/// 历史 bug：把首页当结果页 → 首页推荐位被当图搜结果 → 每个 SKU 都访问同一批商品页。
#[test]
fn test_entry_page_is_not_result_page() {
    assert!(is_pdd_entry_page("https://pifa.pinduoduo.com/"));
    assert!(is_pdd_entry_page("https://pifa.pinduoduo.com"));
    assert!(
        !is_pdd_image_search_result_page("https://pifa.pinduoduo.com/"),
        "首页不是图搜结果页"
    );
    assert!(!is_pdd_image_search_result_page(
        "https://pifa.pinduoduo.com"
    ));
    assert!(!is_pdd_entry_page(RESULT_URL), "结果页不是入口页");
}

/// 结果页判定：`/search?imgUrl=` 与 `/search` 两种形态都要认。
#[test]
fn test_image_search_result_page() {
    assert!(is_pdd_image_search_result_page(RESULT_URL));
    assert!(is_pdd_image_search_result_page(
        "https://pifa.pinduoduo.com/search?imgurl=abc"
    ));
    assert!(is_pdd_image_search_result_page(
        "https://pifa.pinduoduo.com/search/"
    ));
    // 商品详情页 / 登录页都不是结果页
    assert!(!is_pdd_image_search_result_page(
        "https://pifa.pinduoduo.com/goods/detail/?gid=123456"
    ));
    assert!(!is_pdd_image_search_result_page(
        "https://mms.pinduoduo.com/login/sso?x=1"
    ));
    assert!(!is_pdd_image_search_result_page(""));
}

/// 商品链接判定：详情页认，首页/搜索页/店铺页不认。
#[test]
fn test_is_pdd_goods_url() {
    assert!(is_pdd_goods_url(
        "https://pifa.pinduoduo.com/goods/detail/?gid=753572700340"
    ));
    assert!(is_pdd_goods_url(
        "https://pifa.pinduoduo.com/goods.html?goods_id=123456"
    ));
    assert!(is_pdd_goods_url("/goods/detail/?gid=123456"));
    assert!(!is_pdd_goods_url("https://pifa.pinduoduo.com/"));
    assert!(!is_pdd_goods_url("https://mms.pinduoduo.com/login/sso"));
    assert!(!is_pdd_goods_url(""));
}

/// goodsId 提取：现行 `?gid=`、旧形态 `goods_id=`、path 兜底。
#[test]
fn test_pdd_goods_id() {
    assert_eq!(
        pdd_goods_id("https://pifa.pinduoduo.com/goods/detail/?gid=753572700340"),
        "753572700340"
    );
    assert_eq!(
        pdd_goods_id("https://pifa.pinduoduo.com/goods.html?goods_id=458592806"),
        "458592806"
    );
    assert_eq!(pdd_goods_id("/goods/detail/1234567890"), "1234567890");
    assert_eq!(pdd_goods_id("https://pifa.pinduoduo.com/"), "");
}

/// 去重契约：不同形态指向同一商品时，`build_pdd_detail_url` 必须收敛到同一 URL，
/// 否则「每个商品页只访问一次」的保证会漏（gid 相同但字符串不同）。
#[test]
fn test_detail_url_dedup_converges() {
    let a = build_pdd_detail_url("https://pifa.pinduoduo.com/goods/detail/?gid=123456");
    let b = build_pdd_detail_url("https://pifa.pinduoduo.com/goods.html?goods_id=123456");
    let c = build_pdd_detail_url("/goods/detail/?gid=123456");
    assert_eq!(a, b, "旧形态必须重拼成现行 ?gid= 形态");
    assert_eq!(a, c, "相对路径必须补全为同一绝对 URL");
    assert_eq!(a, "https://pifa.pinduoduo.com/goods/detail/?gid=123456");

    // 采集侧去重由 normalize_detail_targets 承担
    let hrefs = vec![a.clone(), b.clone(), c.clone()];
    let targets = normalize_detail_targets(&hrefs);
    assert_eq!(targets, vec![a], "同一商品只允许出现一次，且形态已收敛");
}

/// 窗口级致命错误识别：命中后应终止本轮循环，避免死窗口上空转。
#[test]
fn test_is_fatal_window_error() {
    assert!(is_fatal_window_error(
        "Electron 方法执行失败: Object has been destroyed"
    ));
    assert!(is_fatal_window_error("拼多多货源窗口未打开"));
    assert!(!is_fatal_window_error("导航超时"));
    assert!(!is_fatal_window_error("net::ERR_CONNECTION_RESET"));
}

/// 页面稳定判定：仅当上轮快照存在、商品数相同且正文长度变化不超过阈值时稳定。
#[test]
fn test_page_body_stable() {
    // 首次探测（无快照）→ 不稳定
    assert!(!page_body_stable(None, None, 5, 1000, 50));
    // 商品数变化 → 不稳定
    assert!(!page_body_stable(Some(5), Some(1000), 6, 1000, 50));
    // 正文长度变化超阈值 → 不稳定
    assert!(!page_body_stable(Some(5), Some(1000), 5, 1100, 50));
    // 数量相同、长度变化在阈值内 → 稳定
    assert!(page_body_stable(Some(5), Some(1000), 5, 1040, 50));
    assert!(page_body_stable(Some(5), Some(1000), 5, 960, 50));
}

/// 超时分诊：已到结果页 → 渲染超时；未取到 URL → 探测失败；否则 → 未跳转。
#[test]
fn test_classify_wait_timeout() {
    let timeout_msg = |o: PddWaitOutcome| match o {
        PddWaitOutcome::Failed(m) => m,
        _ => String::from("<not-failed>"),
    };
    assert!(timeout_msg(classify_wait_timeout(true, "")).contains("渲染超时"));
    assert!(timeout_msg(classify_wait_timeout(false, "")).contains("未取到页面 URL"));
    let m = timeout_msg(classify_wait_timeout(false, "https://pifa.pinduoduo.com/"));
    assert!(m.contains("未跳转到结果页"));
}

/// 回归（核心）：图搜结果页判定必须只看 URL 形态，绝不可采信「首页 + 有商品卡片」现场。
///
/// 历史 bug：把首页推荐位（游客态下也有商品卡片）当成图搜结果，导致无论搜什么都
/// 跳到同一个商品详情页。本测试锁死——只要没跳到 `/search?imgUrl=`，再多的商品卡片
/// 也不算图搜结果。
#[test]
fn test_accept_probe_as_result_only_navigated_page() {
    // 首页（游客态、带 13 个推荐位商品卡片）：不可采信
    let mut home = ImageSearchProbe::default();
    home.url = "https://pifa.pinduoduo.com/".to_string();
    home.count = 13;
    home.first_href = "https://pifa.pinduoduo.com/goods/detail/?gid=988456488285".to_string();
    home.guest = true;
    assert!(
        !accept_probe_as_result(&home),
        "首页（即使有商品卡片/游客态）绝不可当图搜结果页"
    );

    // 真正跳转到的结果页：可采信
    let mut result = ImageSearchProbe::default();
    result.url =
        "https://pifa.pinduoduo.com/search?imgUrl=https%3A%2F%2Fimg.pddugc.com%2Fa.jpg".to_string();
    result.count = 5;
    assert!(accept_probe_as_result(&result));
}

/// 回归：裸 `/search`（无 imgUrl）不可采信为图搜结果。
///
/// 图搜入口改到 `/search` 页上传后，初始 `/search` 页也带推荐位商品卡片；
/// 若仍把裸 `/search` 当结果页，会把初始推荐位误判为图搜结果（同「首页推荐位」坑）。
/// 只有 URL 带 `imgUrl=` 才代表图搜真正生效。
#[test]
fn test_accept_probe_rejects_bare_search_page() {
    let mut bare = ImageSearchProbe::default();
    bare.url = "https://pifa.pinduoduo.com/search".to_string();
    bare.count = 13;
    bare.first_href = "https://pifa.pinduoduo.com/goods/detail/?gid=988456488285".to_string();
    assert!(
        !accept_probe_as_result(&bare),
        "裸 /search（初始推荐页）绝不可当图搜结果页"
    );

    // 带 imgUrl 的 /search 才是图搜生效后的结果页
    let mut done = ImageSearchProbe::default();
    done.url = "https://pifa.pinduoduo.com/search?imgUrl=abc".to_string();
    done.count = 5;
    assert!(accept_probe_as_result(&done));
}

/// 回归：风控兜底页（「操作太过频繁 / 该商品已售罄」）的页面状态必须能被
/// Rust 侧读出，且「站点标题 + price=0」的空壳不得被判为有效货源。
/// 历史 bug：探针没有页面状态字段，classify_image_search 的 Ok(sp) 直接判 Found，
/// 空壳入库、采购价 0 把利润率算虚高。
#[test]
fn test_parse_pdd_detail_state() {
    assert_eq!(
        parse_pdd_detail_state(&serde_json::json!({})),
        PddDetailState::Ok
    );
    assert_eq!(
        parse_pdd_detail_state(&serde_json::json!({ "page_state": "ok" })),
        PddDetailState::Ok
    );
    assert_eq!(
        parse_pdd_detail_state(&serde_json::json!({
            "page_state": "rate-limited",
            "page_hint": "操作太过频繁，请稍后再试！"
        })),
        PddDetailState::RateLimited("操作太过频繁，请稍后再试！".to_string())
    );
    assert_eq!(
        parse_pdd_detail_state(&serde_json::json!({
            "page_state": "sold-out",
            "page_hint": "该商品已售罄"
        })),
        PddDetailState::SoldOut("该商品已售罄".to_string())
    );
    // 未知状态按正常处理，避免探针加新状态就让整条链路误判为风控
    assert_eq!(
        parse_pdd_detail_state(&serde_json::json!({ "page_state": "future-state" })),
        PddDetailState::Ok
    );
}

#[test]
fn test_is_valid_pdd_source_rejects_empty_shell() {
    let shell = SourceProduct::from_detail_json(&serde_json::json!({
        "spec": "拼多多批发 - 拼多多官方采购批发平台，多多批发",
        "price_text": "",
        "image": "https://pifa.pinduoduo.com/assets/empty-box.png",
        "link": "https://pifa.pinduoduo.com/goods/detail/?gid=123456"
    }));
    assert!(
        !is_valid_pdd_source(&shell),
        "站点标题 + price=0 的空壳必须拒绝，实际 price={} spec={}",
        shell.price,
        shell.spec
    );

    let good = SourceProduct::from_detail_json(&serde_json::json!({
        "spec": "纯银手镯 999",
        "price_text": "¥25.8",
        "image": "https://img.pddpic.com/goods.jpg",
        "link": "https://pifa.pinduoduo.com/goods/detail/?gid=123456"
    }));
    assert!(
        is_valid_pdd_source(&good),
        "有价格有标题的正常货源不得误杀，实际 price={} spec={}",
        good.price,
        good.spec
    );
}

/// 冷却窗口计算：纯函数，便于无时钟依赖地覆盖边界。
#[test]
fn test_pdd_cooldown_remaining() {
    assert_eq!(pdd_cooldown_remaining(1_000, 0), Duration::ZERO);
    assert_eq!(pdd_cooldown_remaining(1_000, 1_000), Duration::ZERO);
    assert_eq!(pdd_cooldown_remaining(2_000, 1_000), Duration::ZERO);
    assert_eq!(pdd_cooldown_remaining(1_000, 6_000), Duration::from_secs(5));
}

/// 图搜前的页面自检必须能读到风控标志，否则会在限流页上白等 12s 水合窗口。
#[test]
fn test_parse_pdd_page_state_risk_flag() {
    let s = parse_pdd_page_state(&serde_json::json!({
        "host": "pifa.pinduoduo.com",
        "title": "拼多多批发 - 拼多多官方采购批发平台，多多批发",
        "bodyLen": 136,
        "bodyHead": "操作太过频繁，请稍后再试！ 该商品已售罄 去首页逛逛",
        "inputs": 1,
        "riskLimited": true,
        "riskText": "操作太过频繁，请稍后再试！"
    }));
    assert!(s.is_rate_limited(), "riskLimited=true 应判为风控页");
    assert!(
        s.brief().contains("风控"),
        "日志摘要应带风控标记: {}",
        s.brief()
    );

    let clean = parse_pdd_page_state(&serde_json::json!({
        "host": "pifa.pinduoduo.com",
        "bodyLen": 900,
        "inputs": 1
    }));
    assert!(!clean.is_rate_limited(), "正常页不得误判为风控");
}

/// 滑块拼图验证页：详情探针必须回报 captcha，让采集循环停下来等人工过验证。
/// 旧枚举只有 Ok / RateLimited / SoldOut，captcha 会被当成正常页继续跑剩余候选。
#[test]
fn test_parse_pdd_detail_state_captcha() {
    assert_eq!(
        parse_pdd_detail_state(&serde_json::json!({
            "page_state": "captcha",
            "page_hint": "请向右滑块完成拼图"
        })),
        PddDetailState::Captcha("请向右滑块完成拼图".to_string())
    );
    assert!(
        !PddDetailFailure::Captcha("请向右滑块完成拼图".to_string()).is_rate_limited(),
        "captcha 不是频控，不应走冷却分支"
    );
    assert!(
        PddDetailFailure::Captcha("请向右滑块完成拼图".to_string()).needs_human(),
        "captcha 必须标记为需人工处理"
    );
}

/// 页面自检要能读出验证浮层标志，供「等待人工过验证」轮询复用。
#[test]
fn test_parse_pdd_page_state_captcha_flag() {
    let s = parse_pdd_page_state(&serde_json::json!({
        "host": "pifa.pinduoduo.com",
        "bodyLen": 80,
        "inputs": 1,
        "captchaPresent": true,
        "captchaText": "请向右滑块完成拼图"
    }));
    assert!(s.is_captcha(), "captchaPresent=true 应判为验证页");
    assert!(
        s.brief().contains("验证"),
        "日志摘要应带验证标记: {}",
        s.brief()
    );

    let clean = parse_pdd_page_state(&serde_json::json!({
        "host": "pifa.pinduoduo.com",
        "bodyLen": 900,
        "inputs": 1
    }));
    assert!(!clean.is_captcha(), "正常页不得误判为验证");
    assert!(!clean.is_rate_limited(), "captcha 页不得同时被判成频控");
}

/// 详情页节流必须是随机抖动，不能是固定 3.000s（等间隔本身就是机器人特征）。
#[test]
fn test_pdd_throttle_delay_is_jittered() {
    let lo = Duration::from_secs(3);
    let hi = Duration::from_secs(7);
    assert_eq!(pdd_throttle_delay(0), lo);
    assert_eq!(pdd_throttle_delay(3_999), Duration::from_millis(6_999));
    for seed in [1u64, 777, 1_500, 2_998, 3_000, 9_999] {
        let d = pdd_throttle_delay(seed);
        assert!(
            d >= lo && d < hi,
            "seed={} 落在 [3s, 7s) 之外: {:?}",
            seed,
            d
        );
    }
    assert_ne!(
        pdd_throttle_delay(0),
        pdd_throttle_delay(1_500),
        "不同种子应产出不同间隔"
    );
}

/// 连续 SKU 之间要周期性长停顿：只在第 8、16、24… 个之后插入 20~40s。
#[test]
fn test_pdd_burst_rest_only_every_n_skus() {
    assert_eq!(pdd_burst_rest_for(0, 0), None, "第 0 个不存在");
    assert_eq!(pdd_burst_rest_for(1, 0), None, "首个 SKU 前不休息");
    assert_eq!(pdd_burst_rest_for(7, 0), None);
    assert_eq!(pdd_burst_rest_for(8, 0), Some(Duration::from_secs(20)));
    assert_eq!(
        pdd_burst_rest_for(16, 19_999),
        Some(Duration::from_millis(39_999))
    );
    // 抖动必须真的变，否则又是一条固定节奏
    assert_ne!(pdd_burst_rest_for(8, 0), pdd_burst_rest_for(8, 12_345));
}

/// 连续命中风控时冷却指数退避，封顶 180s；单次命中仍是 45s。
#[test]
fn test_pdd_cooldown_backoff() {
    assert_eq!(pdd_cooldown_for_streak(0), Duration::from_secs(45));
    assert_eq!(pdd_cooldown_for_streak(1), Duration::from_secs(90));
    assert_eq!(pdd_cooldown_for_streak(2), Duration::from_secs(180));
    assert_eq!(pdd_cooldown_for_streak(9), Duration::from_secs(180));
}

/// 「已在搜索页就跳过整页导航」依赖路径判定：/search 及其子路径算，首页与详情页不算。
#[test]
fn test_page_state_is_search_page() {
    let mk = |url: &str| {
        parse_pdd_page_state(&serde_json::json!({
            "url": url,
            "host": "pifa.pinduoduo.com",
            "bodyLen": 900,
            "inputs": 1
        }))
    };
    assert!(mk("https://pifa.pinduoduo.com/search").is_search_page());
    assert!(mk("https://pifa.pinduoduo.com/search?imgUrl=https%3A%2F%2Fx").is_search_page());
    assert!(
        !mk("https://pifa.pinduoduo.com/").is_search_page(),
        "首页不是搜索页"
    );
    assert!(
        !mk("https://pifa.pinduoduo.com/goods/detail/?gid=123456").is_search_page(),
        "详情页不是搜索页"
    );
}

/// 人工登录轮询分诊：取消优先，已登录立即放行，超时放弃，其余继续等。
#[test]
fn test_classify_login_wait() {
    assert_eq!(
        classify_login_wait(false, false, 0, 180_000),
        LoginWaitDecision::Wait
    );
    assert_eq!(
        classify_login_wait(false, true, 10, 180_000),
        LoginWaitDecision::Proceed,
        "登录成功应立即放行，不必等满上限"
    );
    assert_eq!(
        classify_login_wait(true, true, 0, 180_000),
        LoginWaitDecision::GiveUp,
        "cancel 优先于已登录"
    );
    assert_eq!(
        classify_login_wait(false, false, 180_000, 180_000),
        LoginWaitDecision::GiveUp
    );
    assert_eq!(
        classify_login_wait(false, false, 2_000, 0),
        LoginWaitDecision::GiveUp,
        "冷却期把等待上限压成 0 时必须立即放弃，不能空转"
    );
}

/// 登录成功判据必须排除登录页 / 游客 / 非拼多多域，Unknown 不得算完成。
#[test]
fn test_is_login_recovered() {
    let ok = serde_json::json!({
        "host": "pifa.pinduoduo.com", "url": "https://pifa.pinduoduo.com/search",
        "onLoginPage": false, "guest": false, "loggedIn": true, "userMarker": true
    });
    assert!(is_login_recovered(&ok));

    let on_login = serde_json::json!({
        "host": "mms.pinduoduo.com", "url": "https://mms.pinduoduo.com/login/sso",
        "onLoginPage": true, "guest": false, "loggedIn": false, "userMarker": true
    });
    assert!(!is_login_recovered(&on_login), "仍在登录页不算完成");

    let guest = serde_json::json!({
        "host": "pifa.pinduoduo.com", "url": "https://pifa.pinduoduo.com/search",
        "onLoginPage": false, "guest": true, "loggedIn": false, "userMarker": false
    });
    assert!(!is_login_recovered(&guest));

    let unknown = serde_json::json!({
        "host": "pifa.pinduoduo.com", "url": "https://pifa.pinduoduo.com/search",
        "onLoginPage": false, "guest": false, "loggedIn": false, "userMarker": false
    });
    assert!(
        !is_login_recovered(&unknown),
        "Unknown 必须继续等，不能放行发图搜"
    );

    let other_host = serde_json::json!({
        "host": "example.com", "url": "https://example.com/",
        "onLoginPage": false, "guest": false, "loggedIn": true, "userMarker": true
    });
    assert!(!is_login_recovered(&other_host), "非拼多多域不算完成");

    // 站点改版后只剩用户标记、loggedIn 未置位时也应能判定完成。
    let marker_only = serde_json::json!({
        "host": "pifa.pinduoduo.com", "url": "https://pifa.pinduoduo.com/",
        "onLoginPage": false, "guest": false, "loggedIn": false, "userMarker": true
    });
    assert!(is_login_recovered(&marker_only));
}

/// 登录引导落点：只接受拼多多域内 https，伪链接/空值/明文 http 一律回批发站首页。
#[test]
fn test_pick_login_url() {
    assert_eq!(
        pick_login_url("https://mms.pinduoduo.com/login/sso"),
        "https://mms.pinduoduo.com/login/sso"
    );
    assert_eq!(pick_login_url("javascript:void(0)"), PDD_ENTRY_URL);
    assert_eq!(pick_login_url(""), PDD_ENTRY_URL);
    assert_eq!(
        pick_login_url("http://pifa.pinduoduo.com/login"),
        PDD_ENTRY_URL
    );
}

/// 空结果页必须被 page_state 识别（reuse_search_page 据此拒绝复用）。
#[test]
fn test_page_state_empty_result_flag() {
    let state = parse_pdd_page_state(&serde_json::json!({
        "url": "https://pifa.pinduoduo.com/search",
        "host": "pifa.pinduoduo.com",
        "bodyLen": 120,
        "inputs": 1,
        "noResult": true,
        "noResultText": "没有找到相关"
    }));
    assert!(state.is_empty_result());
    assert!(
        state.is_search_page(),
        "空结果页仍是 /search，靠 no_result 拒绝复用"
    );
    assert!(state.brief().contains("空结果="));

    let normal = parse_pdd_page_state(&serde_json::json!({
        "url": "https://pifa.pinduoduo.com/search",
        "host": "pifa.pinduoduo.com",
        "bodyLen": 900,
        "inputs": 1
    }));
    assert!(!normal.is_empty_result(), "正常搜索页不得被误判为空结果");
}

/// 2026-11-12 回归：正文只有 200~400 字符的空壳 /search（SPA 未水合完成）
/// 不得被判成游客态。旧逻辑据此阻断图搜并挂 180s 人工登录等待，整条拼多多
/// 通道一次图搜都不发。
#[test]
fn test_login_probe_short_body_is_unknown_not_guest() {
    let short = serde_json::json!({
        "host": "pifa.pinduoduo.com",
        "onLoginPage": false,
        "loggedIn": false,
        "guest": true,
        "guestReason": "登录/注册",
        "bodyLen": 204
    });
    assert_eq!(
        classify_login_probe(&short),
        PddLoginState::Unknown,
        "空壳页应按 Unknown 放行，不能误杀整条通道"
    );

    // 正文完整时的明确游客证据仍然要判 Guest，不能把登录检查整体关掉。
    let full = serde_json::json!({
        "host": "pifa.pinduoduo.com",
        "onLoginPage": false,
        "loggedIn": false,
        "guest": true,
        "guestReason": "游客身份",
        "bodyLen": 3200
    });
    assert_eq!(classify_login_probe(&full), PddLoginState::Guest);

    // 登录页不受正文长度保护：登录瞬态必须显式判 Guest。
    let on_login = serde_json::json!({
        "host": "mms.pinduoduo.com",
        "onLoginPage": true,
        "loggedIn": false,
        "guest": false,
        "bodyLen": 100
    });
    assert_eq!(classify_login_probe(&on_login), PddLoginState::Guest);

    // 明确已登录照常放行，短正文不影响正常路径。
    let ok = serde_json::json!({
        "host": "pifa.pinduoduo.com",
        "loggedIn": true,
        "guest": false,
        "bodyLen": 204
    });
    assert_eq!(classify_login_probe(&ok), PddLoginState::LoggedIn);
}

/// 2026-11-12 回归：无关键词 /search 空态是图搜上传的正确起点，可复用；
/// 只有带 imgUrl= 的上一轮图搜空结果页才必须重新导航。
#[test]
fn test_can_reuse_empty_search_page() {
    let mut s = PddPageState {
        url: "https://pifa.pinduoduo.com/search".into(),
        host: "pifa.pinduoduo.com".into(),
        body_len: 204,
        inputs: 3,
        no_result: true,
        no_result_text: "没有找到相关".into(),
        ..Default::default()
    };
    assert!(
        can_reuse_search_page(&s),
        "无关键词空搜索页必须可复用，否则强制导航会被同 URL 跳过变成空操作"
    );

    s.url = "https://pifa.pinduoduo.com/search?imgUrl=https%3A%2F%2Fimg.pddugc.com%2Fa.jpg".into();
    assert!(
        !can_reuse_search_page(&s),
        "上一轮图搜残留的空结果页不可复用"
    );

    s.url = "https://pifa.pinduoduo.com/search".into();
    s.captcha_present = true;
    assert!(!can_reuse_search_page(&s), "挂着验证浮层时不可复用");
}

// —— O3：PDD 通道三态 + captcha 熔断的行为契约（纯函数级，不依赖真实 Electron）——

/// G1/G2/G3：三态迁移。无 smoke 不得 enabled；smoke+pass 才 enabled；smoke+fail 回 disabled。
#[test]
fn test_channel_state_transitions() {
    // disabled / enabled 起始即便传 pass 也不能绕过 smoke 直达 enabled。
    assert_eq!(
        advance_channel_state(PDD_CH_DISABLED, Some(true)),
        PDD_CH_DISABLED,
        "无 smoke 不得 enabled"
    );
    assert_eq!(
        advance_channel_state(PDD_CH_ENABLED, Some(true)),
        PDD_CH_ENABLED,
        "已 enabled 不应被 pass 改写为其它态"
    );
    // 只有 smoke + pass 才能到 enabled。
    assert_eq!(
        advance_channel_state(PDD_CH_SMOKE, Some(true)),
        PDD_CH_ENABLED,
        "smoke + outcome=pass 才 enabled"
    );
    // smoke 未出结果（None）维持 smoke。
    assert_eq!(advance_channel_state(PDD_CH_SMOKE, None), PDD_CH_SMOKE);
    // smoke + fail 回 disabled。
    assert_eq!(
        advance_channel_state(PDD_CH_SMOKE, Some(false)),
        PDD_CH_DISABLED,
        "smoke + outcome=fail 回 disabled"
    );
    // 三态字面量映射。
    assert_eq!(channel_state_str(PDD_CH_DISABLED), "disabled");
    assert_eq!(channel_state_str(PDD_CH_SMOKE), "smoke");
    assert_eq!(channel_state_str(PDD_CH_ENABLED), "enabled");
}

/// G2：命中 captcha 后通道禁用（任意前置状态都落到 disabled，且入口短路）。
#[test]
fn test_captcha_disables_channel() {
    for prev in [PDD_CH_ENABLED, PDD_CH_SMOKE, PDD_CH_DISABLED] {
        assert_eq!(
            channel_transition(prev, PddChannelEvent::Captcha),
            PDD_CH_DISABLED,
            "命中 captcha 必须通道级停用"
        );
        assert!(
            !channel_allows_request(true, prev),
            "进程级 disabled 布尔一旦置位，入口必须短路"
        );
    }
    assert!(!channel_allows_request(false, PDD_CH_DISABLED));
}

/// G1：人工复位后进入 smoke 而非直接 enabled。
#[test]
fn test_human_reset_enters_smoke_not_enabled() {
    for prev in [PDD_CH_ENABLED, PDD_CH_SMOKE, PDD_CH_DISABLED] {
        let next = channel_transition(prev, PddChannelEvent::HumanReset);
        assert_eq!(next, PDD_CH_SMOKE, "人工复位进入 smoke");
        assert_ne!(next, PDD_CH_ENABLED, "人工复位绝不直接 enabled");
        // 复位后未冒烟（None）不得 enabled。
        assert_ne!(advance_channel_state(next, None), PDD_CH_ENABLED);
    }
}

/// G3：disabled 时入口不发请求（纯判定函数断言，不依赖真实 Electron）。
#[test]
fn test_disabled_channel_short_circuits() {
    assert!(
        !channel_allows_request(true, PDD_CH_DISABLED),
        "disabled 时入口必须短路（零业务请求 / 不导航 / 不上传）"
    );
    assert!(
        !channel_allows_request(true, PDD_CH_SMOKE),
        "disabled 布尔优先"
    );
    assert!(
        !channel_allows_request(false, PDD_CH_DISABLED),
        "三态为 disabled 也必须短路"
    );
    assert!(
        channel_allows_request(false, PDD_CH_SMOKE),
        "smoke 冒烟期允许发起请求"
    );
    assert!(
        channel_allows_request(false, PDD_CH_ENABLED),
        "enabled 正常放行"
    );
}

/// G1/G2 串联：reset→smoke→pass→enabled 是唯一 enabled 路径；fail 回 disabled。
#[test]
fn test_reset_smoke_pass_is_only_path_to_enabled() {
    let mut s = channel_transition(PDD_CH_DISABLED, PddChannelEvent::HumanReset);
    assert_eq!(s, PDD_CH_SMOKE);
    // 未成功冒烟前，None / 非 smoke 起始都到不了 enabled。
    assert_ne!(advance_channel_state(s, None), PDD_CH_ENABLED);
    assert_ne!(
        advance_channel_state(PDD_CH_DISABLED, Some(true)),
        PDD_CH_ENABLED
    );
    // 成功冒烟才 enabled。
    s = advance_channel_state(s, Some(true));
    assert_eq!(s, PDD_CH_ENABLED);
    // 失败冒烟回 disabled。
    assert_eq!(
        channel_transition(PDD_CH_SMOKE, PddChannelEvent::SmokeFail),
        PDD_CH_DISABLED
    );
}
