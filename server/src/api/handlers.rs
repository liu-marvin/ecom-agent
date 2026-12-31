//! HTTP handler 函数（原 `main.rs` 64–304，逐字节平移）。
//!
//! 行为等价：所有 handler 的入参、返回形态、响应 JSON 与 M1 前完全一致。
//! 16 个原「同步 shim」调用点已追加 `.await`（lib.rs 对应 shim 在 M1 改为 async）。
//! 其余已为 async 的调用点（run/stop/source/add_source/pricing/list/batch_list/
//! exchange 等）保持不变。
//!
//! 设计依据：docs/refactor_m1_design.md §1.1 / §3.1。
use crate as core;
use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use reqwest::header::CONTENT_TYPE;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;
use url::Url;

pub async fn health() -> Json<Value> {
    Json(json!({ "ok": true }))
}

/// 查询当前浏览器驱动健康状态（Electron 与 EgoLite）
pub async fn browser_driver_health() -> Json<Value> {
    let driver = core::config::browser_driver_config().kind;
    let electron_ok = core::config::electron_app_path()
        .map(|p| std::path::Path::new(&p).exists())
        .unwrap_or(false);
    let egolite = core::browser_driver::ego_lite::health::check_egolite_health().await;

    Json(json!({
        "driver": driver.as_str(),
        "electron_ok": electron_ok,
        "egolite": egolite,
    }))
}

/// 唤醒等待人工验证的 EgoLite 采集任务
pub async fn browser_driver_ego_resume() -> Json<Value> {
    let state = core::browser_driver::ego_lite::handoff::resume_handoff();
    Json(json!({
        "ok": true,
        "human_action_required": state,
    }))
}

/// 在系统默认浏览器打开外部链接（不依赖 Tauri IPC 的兜底路径）。
///
/// 只做参数转发与错误码映射，URL 校验与打开动作在 application 层。
pub async fn open_external(Json(b): Json<Value>) -> Response {
    let url = b.get("url").and_then(|v| v.as_str()).unwrap_or("");
    match core::open_external_url(url) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(msg) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": msg })),
        )
            .into_response(),
    }
}

pub async fn get_config() -> Json<Value> {
    Json(core::config_get())
}

pub async fn set_config(Json(b): Json<Value>) -> Json<Value> {
    Json(core::config_set(&b))
}

pub async fn tasks_list() -> Json<Value> {
    Json(json!(core::list_tasks().await))
}

pub async fn task_create(Json(b): Json<Value>) -> Json<Value> {
    Json(core::create_task(&b).await)
}

pub async fn task_get(Path(id): Path<i64>) -> Json<Value> {
    let mut task = core::get_task(id)
        .await
        .unwrap_or(json!({ "error": "not found" }));
    // EgoLite 命中滑块/登录时，运行态附带人机交接标记供前端提示条消费。
    let handoff = core::browser_driver::ego_lite::handoff::current_handoff_state();
    if let Some(obj) = task.as_object_mut() {
        obj.insert(
            "human_action_required".to_string(),
            json!({
                "active": handoff.active,
                "reason": handoff.reason,
                "driver": handoff.driver,
            }),
        );
    }
    Json(task)
}

/// `enable_ai=true` 时叠加 AI 相关性信号；不传 body 等价普通采集。
/// 用 `Option<Json<_>>` 是为了兼容旧前端「POST 无请求体」的调用方式。
pub async fn task_run(Path(id): Path<i64>, body: Option<Json<Value>>) -> Json<Value> {
    let enable_ai = body
        .and_then(|Json(b)| b.get("enable_ai").and_then(|v| v.as_bool()))
        .unwrap_or(false);
    Json(core::run_task(id, Some(enable_ai)).await)
}

pub async fn task_stop(Path(id): Path<i64>) -> Json<Value> {
    Json(core::stop_task(id).await)
}

pub async fn task_copy(Path(id): Path<i64>) -> Json<Value> {
    Json(core::copy_task(id).await)
}

pub async fn task_source(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    let product_ids = b
        .get("product_ids")
        .map(|v| v.as_array())
        .flatten()
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect::<Vec<i64>>());
    // 默认两个平台都补：单一平台货源是合法结果，但不应因调用方没传 platform 就只跑 1688。
    let platform = b.get("platform").and_then(|v| v.as_str()).unwrap_or("both");
    Json(core::run_source_collection(id, product_ids, platform).await)
}

pub async fn task_delete(Path(id): Path<i64>) -> Json<Value> {
    core::delete_task(id).await;
    Json(json!({ "ok": true }))
}

pub async fn products_list(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    Json(core::list_products(&q).await)
}

pub async fn products_clear(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    // 未传 task_id 时清空全部商品；传入时仅清空该任务的商品。
    // 注意：不能简单 unwrap_or(0)，否则会把缺省值当成 task_id=0 的条件删除，导致全部数据无法清空。
    let task_id = q.get("task_id").and_then(|s| s.parse::<i64>().ok());
    core::clear_products(task_id).await;
    Json(json!({ "ok": true }))
}

pub async fn products_export(Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let csv = core::export_products(&q).await;
    Response::builder()
        .header("Content-Type", "text/csv; charset=utf-8")
        .header(
            "Content-Disposition",
            "attachment; filename=\"products.csv\"",
        )
        .body(csv)
        .unwrap()
}

/// `GET /api/listing-drafts/type-options`：「类型*」下拉选项，来自当前 Ozon 模板字典。
pub async fn draft_type_options() -> impl IntoResponse {
    let template = core::application::ozon_template_xlsx::current_template_bytes();
    Json(json!({
        "ok": true,
        "options": core::draft_type_options(&template),
    }))
}

// ---------------- 草稿 xlsx 导出：下载目录落盘副本 + 纯函数 helper ----------------
//
// 背景：打包后的 Tauri 2 / macOS WKWebView 不会把 `Content-Disposition: attachment`
// 保存成文件，前端只能改为同源 fetch 读取响应。因此后端在生成 xlsx 后**额外**
// 同步写一份到用户下载目录，并用两个纯 ASCII 响应头告知前端保存位置。
// 落盘是「尽力而为」且带降级链：`$HOME/Downloads` → App Support/exports →
// temp_dir()/ai-product-tool-exports；任一候选目录不可写就记日志并试下一个，
// `X-Exported-Dir` 回传的永远是**实际写成功的那个目录**。HOME 不可用也仍走
// temp_dir 兜底，不静默丢弃。全部失败才只记日志、不返回任何 X-Exported-* 头，
// 导出本身仍返回 200 + xlsx 字节（绝不因落盘失败而失败）。
// 文件名统一（主理人裁决，已统一，勿再拆开）：Content-Disposition 的 filename、
// X-Exported-File、实际落盘文件三者用同一个毫秒级字符串，保证
// 「浏览器下载名 = 前端 toast 提示名 = 实际落盘名」完全一致。
// 即 CD 的附件名不再沿用改造前的秒级格式；attachment 处置方式、Content-Type、
// body 字节、400/500 错误语义均不变。

/// 落盘副本文件名：`drafts_export_YYYYmmdd_HHMMSS_mmm.xlsx`。
/// `stamp` 由调用方传入，保持纯函数、便于单测。
fn draft_xlsx_save_filename(stamp: &str) -> String {
    format!("drafts_export_{}.xlsx", stamp)
}

/// 毫秒级本地时间戳，例如 `20261112_001530_123`。
/// chrono 的 `%3f` 是「不带小数点的 3 位纳秒截断」，恒为 3 位十进制数字，
/// 因此同一秒内连续点击不会互相覆盖。
fn draft_xlsx_save_stamp(now: chrono::DateTime<chrono::Local>) -> String {
    now.format("%Y%m%d_%H%M%S_%3f").to_string()
}

/// 解析下载目录：`$HOME/Downloads`；HOME 缺失或为空时返回 None。
/// 只做字符串拼接，不触碰文件系统，纯函数。
fn draft_xlsx_downloads_dir(home: Option<&std::ffi::OsStr>) -> Option<std::path::PathBuf> {
    let home = home?;
    if home.is_empty() {
        return None;
    }
    Some(std::path::Path::new(home).join("Downloads"))
}

/// 保证 `X-Exported-Dir` 回传的是绝对路径：HOME 本就是绝对路径时原样返回
/// （不调用 canonicalize，避免 macOS 上把 `/Users` 解析成 `/System/Volumes/Data/Users`
/// 干扰用户）；极少数相对 HOME 的情况才基于当前工作目录补全。
fn draft_xlsx_absolute_dir(dir: std::path::PathBuf) -> std::path::PathBuf {
    if dir.is_absolute() {
        return dir;
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(&dir))
        .unwrap_or(dir)
}

/// 落盘候选目录（按优先级，纯函数：`temp` 由调用方传入便于单测）：
/// 1. `$HOME/Downloads`（用户最期望的位置）；
/// 2. macOS TCC 常拦 Downloads，退到 `$HOME/Library/Application Support/AI选品工具/exports`
///    （其它平台用 `$HOME/.ai-product-tool/exports`）；
/// 3. 最后 `std::env::temp_dir()/ai-product-tool-exports`——即使 HOME 完全不可用也有兜底。
///
/// 是否「可写」由真正执行 `std::fs::write` 判定（只 create_dir_all 不足以发现 TCC 拒绝）。
fn draft_xlsx_candidate_dirs(
    home: Option<&std::ffi::OsStr>,
    temp: &std::path::Path,
) -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::with_capacity(3);
    if let Some(h) = home {
        if let Some(downloads) = draft_xlsx_downloads_dir(Some(h)) {
            let home_path = std::path::Path::new(h);
            dirs.push(downloads);
            if cfg!(target_os = "macos") {
                dirs.push(
                    home_path
                        .join("Library")
                        .join("Application Support")
                        .join("AI选品工具")
                        .join("exports"),
                );
            } else {
                dirs.push(home_path.join(".ai-product-tool").join("exports"));
            }
        }
    }
    dirs.push(temp.join("ai-product-tool-exports"));
    dirs
}

/// RFC3986 unreserved 字节集之外的**每一个字节**编码成 `%XX`（大写十六进制）。
/// 输出只含 `A-Za-z0-9-._~%`，必为 ASCII 可见字符，可安全塞进 HeaderValue；
/// 前端用 `decodeURIComponent()` 即可还原中文路径。
fn percent_encode_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
    out
}

/// 目录绝对路径 → HTTP header 安全的 percent-encoding。
/// `to_string_lossy` 保证跨平台可用（Unix 非 UTF-8 路径退化为 U+FFFD，仍是合法 UTF-8）。
fn percent_encode_path(path: &std::path::Path) -> String {
    percent_encode_bytes(path.as_os_str().to_string_lossy().as_bytes())
}

/// `percent_encode_bytes` 的逆运算，供往返单测校验；非法 `%XX` 返回 None。
#[cfg(test)]
fn percent_decode_bytes(s: &str) -> Option<Vec<u8>> {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let bs = s.as_bytes();
    let mut out = Vec::with_capacity(bs.len());
    let mut i = 0;
    while i < bs.len() {
        if bs[i] == b'%' {
            if i + 2 >= bs.len() {
                return None;
            }
            out.push(hex(bs[i + 1])? * 16 + hex(bs[i + 2])?);
            i += 3;
        } else {
            out.push(bs[i]);
            i += 1;
        }
    }
    Some(out)
}

/// 在指定目录写一份副本；失败以 `io::Error` 返回，由调用方降级处理（不冒泡到导出）。
fn write_draft_xlsx_copy(
    dir: &std::path::Path,
    filename: &str,
    bytes: &[u8],
) -> std::io::Result<std::path::PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(filename);
    std::fs::write(&path, bytes)?;
    Ok(path)
}

/// 依次尝试候选目录，返回**第一个真正写成功**的目录；每个失败都记日志后继续降级，
/// 不静默丢弃。`write` 由调用方注入，便于单测模拟「首选目录不可写」而无需改环境变量。
fn first_writable_dir(
    dirs: &[std::path::PathBuf],
    filename: &str,
    bytes: &[u8],
    write: impl Fn(&std::path::Path, &str, &[u8]) -> std::io::Result<std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    for dir in dirs {
        match write(dir, filename, bytes) {
            Ok(_) => return Some(dir.clone()),
            Err(e) => {
                // 写失败可能留下截断的半成品 xlsx，尽力清理，避免用户看到坏文件
                let _ = std::fs::remove_file(dir.join(filename));
                log::warn!(
                    "[drafts-export-xlsx] 写入 {} 失败，尝试下一个候选目录: {}",
                    dir.display(),
                    e
                );
            }
        }
    }
    None
}

/// 落盘成功后回传给前端的信息：`X-Exported-Dir` 的 value 保证是纯 ASCII。
/// `filename` 不在结构里——由 `draft_xlsx_success_response` 用同一个字符串同时
/// 生成 Content-Disposition 与 X-Exported-File，结构上杜绝两者不一致。
struct DraftXlsxSaveInfo {
    dir_encoded: String,
}

/// 尽力而为地把 xlsx 副本写入候选目录链（Downloads → App Support → temp_dir）。
/// 返回 None 表示「全部候选都不可写」：调用方据此不附加任何 X-Exported-* 头，
/// 导出照常 200 + xlsx。X-Exported-Dir 报告的始终是实际写成功的目录。
fn save_draft_xlsx_copy(bytes: &[u8], filename: &str) -> Option<DraftXlsxSaveInfo> {
    let home = std::env::var_os("HOME");
    let dirs = draft_xlsx_candidate_dirs(home.as_deref(), &std::env::temp_dir());
    match home.as_deref() {
        None => log::warn!("[drafts-export-xlsx] HOME 不可用，改用 temp_dir 兜底目录"),
        Some(h) if h.is_empty() => {
            log::warn!("[drafts-export-xlsx] HOME 为空，改用 temp_dir 兜底目录")
        }
        _ => {}
    }
    match first_writable_dir(&dirs, filename, bytes, write_draft_xlsx_copy) {
        Some(dir) => Some(DraftXlsxSaveInfo {
            // 写盘用原路径，回传前统一规范成绝对路径。
            dir_encoded: percent_encode_path(&draft_xlsx_absolute_dir(dir)),
        }),
        None => {
            log::warn!(
                "[drafts-export-xlsx] 全部候选目录均不可写，跳过落盘（不影响导出）：{} 个候选",
                dirs.len()
            );
            None
        }
    }
}

/// 组装成功响应：body / Content-Type / `Content-Disposition: attachment` 的处置方式
/// 与改造前一致；filename 按主理人裁决统一为毫秒级名字（与落盘文件同名），
/// **已统一，勿再拆开**。
/// `filename` 同时用于 `Content-Disposition: filename=` 与 `X-Exported-File`，
/// 二者必然逐字相同；仅在落盘成功时附加 X-Exported-* 头。
fn draft_xlsx_success_response(
    bytes: Vec<u8>,
    filename: &str,
    save: Option<DraftXlsxSaveInfo>,
) -> Response {
    let cd = format!("attachment; filename=\"{}\"", filename);
    let mut builder = Response::builder()
        .header(
            "Content-Type",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        )
        .header("Content-Disposition", cd);
    if let Some(info) = save {
        // 两个 value 都由上面的纯 ASCII helper 生成；这里再防御式校验一次，
        // 任何非法 HeaderValue 都直接跳过附加头，绝不让导出接口 panic。
        match (
            HeaderValue::from_str(filename),
            HeaderValue::from_str(&info.dir_encoded),
        ) {
            (Ok(file), Ok(dir)) => {
                builder = builder
                    .header("X-Exported-File", file)
                    .header("X-Exported-Dir", dir);
            }
            _ => log::warn!("[drafts-export-xlsx] 保存信息头非法，跳过 X-Exported-* 头"),
        }
    }
    builder.body(Body::from(bytes)).unwrap()
}

/// `GET /api/listing-drafts/export-xlsx?ids=1,2,3`：把草稿导出为 Ozon 批量上传 xlsx。
///
/// 单条下载传一个 id，批量下载传多个；成功响应仍是 `application/vnd.openxmlformats-...`
/// 附件下载（浏览器直接访问该 URL 仍可下载），body 为 xlsx 字节。
/// 另外同步落盘一份（Downloads → App Support → temp_dir 降级链），成功时回传
/// `X-Exported-File`（与 Content-Disposition 的 filename 完全一致）/ `X-Exported-Dir`
/// （实际写成功的目录），供 Tauri WebView 内的同源 fetch 向用户展示保存位置。
pub async fn drafts_export_xlsx(Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let ids: Vec<i64> = q
        .get("ids")
        .map(|s| {
            s.split(',')
                .filter_map(|p| p.trim().parse::<i64>().ok())
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "缺少有效的 ids 参数" })),
        )
            .into_response();
    }
    // 「类型*」只允许模板字典内的值；非法值直接拦下，避免生成注定报错的文件。
    let type_override = q.get("type").map(|s| s.trim()).filter(|s| !s.is_empty());
    // 浏览器直连请求（_browser=1）由前端 <a download> 兜底下载，后端不再落盘副本，
    // 避免同机下载目录出现两个重复文件；Tauri 桌面端保持后端落盘。
    let browser = q.get("_browser").map(|s| s == "1").unwrap_or(false);
    let template = core::application::ozon_template_xlsx::current_template_bytes();
    if let Some(t) = type_override {
        if core::resolve_draft_type_value(&template, t).is_none() {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": format!("类型值「{}」不在当前模板的字典里", t)
                })),
            )
                .into_response();
        }
    }
    match core::export_drafts_xlsx(&ids, type_override, &template).await {
        Ok(bytes) => {
            // 同一个毫秒级文件名同时用于 Content-Disposition、X-Exported-File 与
            // 实际落盘文件（已统一，勿再拆开）：既避免同一秒重复点击覆盖，
            // 也保证「浏览器下载名 = 前端 toast 提示名 = 实际落盘名」三者一致。
            let filename = draft_xlsx_save_filename(&draft_xlsx_save_stamp(chrono::Local::now()));
            // 浏览器直连时由前端 <a download> 兜底下载，后端不再落盘副本，
            // 避免同机下载目录出现两个重复文件；Tauri 桌面端保持落盘。
            let save = if browser {
                None
            } else {
                save_draft_xlsx_copy(&bytes, &filename)
            };
            draft_xlsx_success_response(bytes, &filename, save)
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e })),
        )
            .into_response(),
    }
}

/// 草稿箱「采集明细 xlsx」下载：逐 SKU 列出三价、变体维度、长宽高、重量。
/// 与官方模板导出共用落盘/响应头helper，保持 Tauri 与浏览器下载行为一致。
pub async fn drafts_export_detail_xlsx(
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let ids: Vec<i64> = q
        .get("ids")
        .map(|s| {
            s.split(',')
                .filter_map(|p| p.trim().parse::<i64>().ok())
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "缺少有效的 ids 参数" })),
        )
            .into_response();
    }
    let browser = q.get("_browser").map(|s| s == "1").unwrap_or(false);
    match core::export_draft_detail_xlsx(&ids).await {
        Ok(bytes) => {
            let filename = format!(
                "draft_detail_{}.xlsx",
                draft_xlsx_save_stamp(chrono::Local::now())
            );
            let save = if browser {
                None
            } else {
                save_draft_xlsx_copy(&bytes, &filename)
            };
            draft_xlsx_success_response(bytes, &filename, save)
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e })),
        )
            .into_response(),
    }
}

pub async fn product_get(Path(id): Path<i64>) -> Json<Value> {
    match core::get_product(id).await {
        Some(p) => Json(json!({ "ok": true, "product": p })),
        None => Json(json!({ "ok": false, "error": "not found" })),
    }
}

pub async fn product_delete(Path(id): Path<i64>) -> Json<Value> {
    core::delete_product(id).await;
    Json(json!({ "ok": true }))
}

pub async fn sources(Path(id): Path<i64>) -> Json<Value> {
    Json(json!(core::get_sources(id).await))
}

pub async fn select_source(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    let sid = b.get("source_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::select_source(id, sid).await)
}

pub async fn delete_source(Path((id, sid)): Path<(i64, i64)>) -> Json<Value> {
    Json(core::delete_source(id, sid).await)
}

pub async fn clear_sources(Path(id): Path<i64>) -> Json<Value> {
    Json(core::clear_sources(id).await)
}

pub async fn add_source(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    Json(core::add_source(id, &b).await)
}

pub async fn pricing(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    Json(core::update_pricing(id, &b).await)
}

/// POST /api/pricing/suggest —— 按目标净利率反推建议售价（纯函数，无 DB/网络）。
pub async fn suggest_pricing(Json(b): Json<Value>) -> Json<Value> {
    let input: core::profit::SuggestPriceInput = match serde_json::from_value(b) {
        Ok(v) => v,
        Err(e) => return Json(json!({ "ok": false, "error": format!("参数错误: {}", e) })),
    };
    Json(core::profit::suggest_price(&input))
}

pub async fn exchange_rate() -> Json<Value> {
    Json(core::exchange::rate_info())
}

pub async fn exchange_refresh() -> Json<Value> {
    Json(core::exchange::refresh_rate().await)
}

pub async fn product_preflight(
    axum::Extension(ctx): axum::Extension<platform_spi::ExecutionContext>,
    Path(id): Path<i64>,
) -> Json<Value> {
    Json(core::application::listing_service::ListingService::preflight(&ctx,id).await)
}

pub async fn product_list(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    let shop_id = b.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::list_product(id, shop_id, &b).await)
}

pub async fn batch_list(Json(b): Json<Value>) -> Json<Value> {
    let ids: Vec<i64> = b
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    let shop_id = b.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::batch_list(ids, shop_id).await)
}

pub async fn shops_list() -> Json<Value> {
    Json(json!(core::list_shops().await))
}

pub async fn shop_create(Json(b): Json<Value>) -> Json<Value> {
    let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let cid = b.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
    let key = b.get("api_key").and_then(|v| v.as_str()).unwrap_or("");
    Json(core::create_shop(name, cid, key).await)
}

pub async fn shop_update_stock_config(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    let warehouse_id = b
        .get("default_warehouse_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let initial_stock = b
        .get("default_initial_stock")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    Json(core::update_shop_stock_config(id, warehouse_id, initial_stock).await)
}

pub async fn shop_delete(Path(id): Path<i64>) -> Json<Value> {
    match core::delete_shop(id).await {
        Ok(n) if n > 0 => Json(json!({ "ok": true, "deleted": n })),
        Ok(_) => Json(json!({ "ok": false, "error": "店铺不存在或已被删除" })),
        Err(e) => Json(json!({ "ok": false, "error": e })),
    }
}

pub async fn llm_opt(Json(b): Json<Value>) -> Json<Value> {
    let title = b.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let lang = b
        .get("target_lang")
        .and_then(|v| v.as_str())
        .unwrap_or("ru");
    Json(core::llm_optimize_api(title, lang).await)
}

pub async fn app_config_get_handler(Path(key): Path<String>) -> Json<Value> {
    Json(core::app_config_get(&key).await)
}

pub async fn app_config_set_handler(Path(key): Path<String>, Json(b): Json<Value>) -> Json<Value> {
    let is_encrypted = b
        .get("is_encrypted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let value = b.get("value").cloned().unwrap_or(Value::Null);
    Json(core::app_config_set(&key, &value, is_encrypted).await)
}

pub async fn app_config_migrate_handler() -> Json<Value> {
    // 迁移端点必须读 config.json 文件（而非已被 DB 化的 config::load 结果），
    // 避免把 DB 里的值又写回 DB 造成"自我覆盖"。
    let cfg = core::config_read_file();
    Json(core::app_config_migrate(&cfg).await)
}

pub async fn collection_completeness(Path(id): Path<i64>) -> Json<Value> {
    Json(core::collection_completeness(id).await)
}

pub async fn collection_enrich(Path(id): Path<i64>) -> Json<Value> {
    Json(core::collection_enrich(id).await)
}

pub async fn ai_optimize_text(Json(b): Json<Value>) -> Json<Value> {
    let product_id = b.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let field = b.get("field").and_then(|v| v.as_str()).unwrap_or("title");
    let context = b.get("context").cloned().unwrap_or(Value::Null);
    Json(core::ai_optimize_text(product_id, field, &context).await)
}

/// POST `/api/ai/meta/fill` —— AI 一键填充型号名称 / 主题标签 / 分类要点。
///
/// body: `{ product_info: {...}, product_id?: number }`
/// 经 `core::ai_fill_meta` shim 调用 `MetaFillService::fill`。
/// 返回 `{ ok, result: { model_name?, theme_tags, bullets: [{type,text}] } }`。
pub async fn ai_fill_meta(Json(b): Json<Value>) -> Json<Value> {
    let product_info = b.get("product_info").cloned().unwrap_or(Value::Null);
    let product_id = b.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::ai_fill_meta(product_id, &product_info).await)
}

pub async fn ai_edit_image(Json(b): Json<Value>) -> Json<Value> {
    let product_id = b.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::ai_edit_image(product_id, &b).await)
}

/// P4 批量改图：`{ items: [...] }` → 部分成功的逐条结果。
///
/// 始终 200——批量语义下「3 成 2 败」不是一个 HTTP 错误，
/// 调用方按 `results[i].ok` 分支即可。
pub async fn ai_edit_image_batch(Json(b): Json<Value>) -> Json<Value> {
    Json(core::ai_edit_image_batch(&b).await)
}

/// 把 [`core::ai::AiError`] 映射为 `(状态码, 统一错误 JSON)`。
///
/// 关键点：feature flag 关闭时走到这里是 **403 + `{"code":"DISABLED"}`**，
/// 而不是让请求打到模型再回一个语焉不详的 400。
fn ai_error_response(e: core::ai::AiError) -> Response {
    let status = StatusCode::from_u16(e.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(e.to_error_value())).into_response()
}

/// P4 卖点图三段链：`POST /api/ai/selling-point-image`。
///
/// 受 `ai.flags.selling_point_image_enabled` 保护（默认关闭 → 403 DISABLED）。
/// 传 `{"stage":"image","trace_id":"..."}` 只重跑第 ③ 段。
pub async fn ai_selling_point_image(Json(b): Json<Value>) -> Response {
    match core::ai_selling_point_image(&b).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => ai_error_response(e),
    }
}

/// 读取一份卖点图草稿：`GET /api/ai/selling-point-image/:trace_id`。
pub async fn ai_selling_point_image_get(Path(trace_id): Path<String>) -> Response {
    match core::ai_selling_point_image_get(&trace_id).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => ai_error_response(e),
    }
}

/// P4 视觉理解：`POST /api/ai/vision/analyze`，受 `ai.flags.vision_enabled` 保护。
pub async fn ai_analyze_image(Json(b): Json<Value>) -> Response {
    match core::ai_analyze_image(&b).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => ai_error_response(e),
    }
}

pub async fn category_mapping_recommend(Json(b): Json<Value>) -> Json<Value> {
    let source = b
        .get("source_category")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Json(core::category_mapping_recommend(source).await)
}

/// 上下文叶子级推荐：`POST /api/category-mappings/recommend-contextual`。
pub async fn category_mapping_recommend_contextual(Json(b): Json<Value>) -> Json<Value> {
    let product_info = b.get("product_info").cloned().unwrap_or(json!({}));
    let vision_json = b.get("vision_json").cloned().unwrap_or(json!({}));
    Json(core::category_mapping_recommend_contextual(&product_info, &vision_json).await)
}

pub async fn category_mapping_save(Json(b): Json<Value>) -> Json<Value> {
    Json(core::category_mapping_save(&b).await)
}

pub async fn category_mapping_list() -> Json<Value> {
    Json(core::category_mapping_list().await)
}

pub async fn listing_drafts_generate(Json(b): Json<Value>) -> Json<Value> {
    let product_ids: Vec<i64> = b
        .get("product_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    let shop_id = b.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::listing_drafts_generate(product_ids, shop_id).await)
}

pub async fn listing_drafts_list(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    let mut filters = json!({});
    if let Some(sid) = q.get("shop_id").and_then(|s| s.parse::<i64>().ok()) {
        filters["shop_id"] = json!(sid);
    }
    if let Some(status) = q.get("status") {
        filters["status"] = json!(status);
    }
    Json(core::listing_drafts_list(&filters).await)
}

pub async fn listing_draft_get(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_draft_get(id).await)
}

pub async fn listing_draft_update(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    Json(core::listing_draft_update(id, &b).await)
}

pub async fn listing_draft_submit(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_draft_submit(id).await)
}

pub async fn listing_drafts_batch_submit(Json(b): Json<Value>) -> Json<Value> {
    let ids: Vec<i64> = b
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    Json(core::listing_drafts_batch_submit(ids).await)
}

pub async fn listing_draft_retry(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_draft_retry(id).await)
}

pub async fn listing_draft_delete(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_drafts_delete(vec![id]).await)
}

pub async fn listing_drafts_batch_delete(Json(b): Json<Value>) -> Json<Value> {
    let ids: Vec<i64> = b
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    Json(core::listing_drafts_delete(ids).await)
}

pub async fn logistics_providers() -> Json<Value> {
    Json(core::logistics_providers())
}

pub async fn logistics_get() -> Json<Value> {
    Json(core::get_logistics_config())
}

pub async fn logistics_put(Json(b): Json<Value>) -> Json<Value> {
    Json(core::save_logistics_config(&b))
}

/// `POST /api/logistics/sync`：把随包最新物流数据合并进当前配置。
///
/// 合并含文件读写，放阻塞线程池执行，避免占住 async worker。
pub async fn logistics_sync() -> Json<Value> {
    match tokio::task::spawn_blocking(core::sync_logistics_data).await {
        Ok(v) => Json(v),
        Err(e) => Json(json!({ "ok": false, "error": format!("同步任务异常: {}", e) })),
    }
}

pub async fn logistics_price(Json(b): Json<Value>) -> Json<Value> {
    let provider = b
        .get("provider")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let method = b
        .get("method")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let weight = b.get("weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let length = b.get("length").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let width = b.get("width").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let height = b.get("height").and_then(|v| v.as_f64()).unwrap_or(0.0);
    Json(core::logistics_price(
        &provider, &method, weight, length, width, height,
    ))
}

/// 尾程运费试算 handler：接收重量、尺寸、目的地区域，调用 logistics::calculate_tail 返回结果。
pub async fn logistics_tail_price(Json(b): Json<Value>) -> Json<Value> {
    let weight = b.get("weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let length = b.get("length").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let width = b.get("width").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let height = b.get("height").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let region = b
        .get("region")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();
    Json(core::logistics_tail_price(
        weight, length, width, height, &region,
    ))
}

pub async fn commission_rate(Json(b): Json<Value>) -> Json<Value> {
    let cat = b.get("category_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::ozon_commission_rate(cat).await)
}

/// 图片代理：移动端 WebView 无法直接加载 Ozon/1688 等外部 HTTPS/HTTP 图片
/// （iOS ATS 拦截 http、Android 网络/防盗链限制），统一经同源 /api/proxy-image 获取，
/// 由 Rust 后端（拥有完整网络能力与 TLS 栈）服务端拉取后回传，规避上述平台限制。
/// 仅允许 http(s) 协议，避免 file:// 等造成 SSRF；限制体积与超时，防止资源耗尽。
pub async fn proxy_image(Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let url = match q.get("url") {
        Some(u) if !u.is_empty() => u.clone(),
        _ => return (StatusCode::BAD_REQUEST, "missing url").into_response(),
    };
    // 仅放行 http(s)，阻止 file:// / ftp:// 等非常规协议（SSRF 防护）
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return (StatusCode::BAD_REQUEST, "only http(s) allowed").into_response();
    }

    let client = crate::egress::direct_builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| crate::egress::direct_client());

    // 浏览器化请求头，规避 Ozon/1688 基于 Referer/UA 的防盗链拦截
    let origin = Url::parse(&url)
        .ok()
        .and_then(|u| u.host_str().map(|h| format!("{}://{}", u.scheme(), h)))
        .unwrap_or_default();

    let resp = client
        .get(&url)
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
        )
        .header(
            "Accept",
            "image/avif,image/webp,image/apng,image/*,*/*;q=0.8",
        )
        .header("Referer", origin)
        .send()
        .await;

    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            log::warn!("[proxy-image] 上游请求失败: {} -> {}", url, e);
            return (StatusCode::BAD_GATEWAY, "upstream request failed").into_response();
        }
    };

    if !resp.status().is_success() {
        return (
            StatusCode::BAD_GATEWAY,
            format!("upstream status {}", resp.status().as_u16()),
        )
            .into_response();
    }

    // 先按 Content-Length 粗筛，再读取；双重限制，避免超大图片撑爆内存
    // 先提取 Content-Type（resp 随后会被 .bytes() 消费，必须在消费前读取）
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();

    if let Some(len) = resp.content_length() {
        if len > 16 * 1024 * 1024 {
            return (StatusCode::BAD_GATEWAY, "image too large").into_response();
        }
    }
    let bytes = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => {
            log::warn!("[proxy-image] 读取响应失败: {}", e);
            return (StatusCode::BAD_GATEWAY, "read failed").into_response();
        }
    };
    if bytes.len() > 16 * 1024 * 1024 {
        return (StatusCode::BAD_GATEWAY, "image too large").into_response();
    }

    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", content_type)
        .header("Cache-Control", "public, max-age=86400")
        .header("Access-Control-Allow-Origin", "*")
        .body(axum::body::Body::from(bytes))
        .unwrap()
        .into_response()
}

#[cfg(test)]
#[path = "tests_draft_xlsx_export_save.rs"]
mod tests_draft_xlsx_export_save;
