//! 素材增强（Enrichment）数据访问层。
//!
//! 零开销 unit struct `EnrichmentRepository`：复用 `db::db()` 静态单连接，
//! 所有写操作经 `persistence::blocking`（`spawn_blocking` 包裹 `db::*` 同步调用，
//! 与 `RusqliteTaskRepository` 同构），隔离阻塞 I/O，避免毒化 tokio worker 线程。
//!
//! 注意：`db::to_json` 会把以 `[`/`{` 开头的文本字段（logs / images_json）
//! 自动反序列化为 `Value::Array` / `Value::Object`。因此读取这些 JSON 文本列时，
//! 必须兼容 `Value::Array` 与 `Value::String` —— 统一经私有 `as_array` 辅助处理。
use crate::application::now_str;
use crate::application::s;
use crate::persistence::blocking;
use serde_json::{json, Value};

/// 单条评论入库输入（rating 仅 1/2/5；bucket 为 positive/negative）。
#[derive(Debug, Clone)]
pub struct EnrichmentReviewInput {
    pub rating: i32,
    pub content: String,
    pub review_time: String,
    pub nickname: String,
    pub video_url: String,
    pub bucket: String,
}

pub struct EnrichmentRepository;

impl EnrichmentRepository {
    /// 读取 JSON 文本列，兼容 `Value::Array`（to_json 已解析）与 `Value::String`（原始文本）。
    fn as_array(v: &Value) -> Vec<Value> {
        match v {
            Value::Array(a) => a.clone(),
            Value::String(s) => serde_json::from_str(s).unwrap_or_default(),
            _ => vec![],
        }
    }

    /// 读取 JSON 对象列，兼容 `Value::Object`（to_json 已解析）与 `Value::String`（原始文本）。
    fn as_object(v: &Value) -> serde_json::Map<String, Value> {
        match v {
            Value::Object(o) => o.clone(),
            Value::String(s) => serde_json::from_str(s).unwrap_or_default(),
            _ => serde_json::Map::new(),
        }
    }

    /// 新建采集任务（status=pending, stage=init, progress=0, retry_count=0, logs='[]', images_json='[]'）。
    pub async fn insert_job(product_id: i64, ozon_url: &str) -> i64 {
        let now = now_str();
        blocking::execute_vals(
            "INSERT INTO enrichment_jobs (product_id, ozon_url, status, stage, progress, retry_count, max_retries, last_error, logs, images_json, created_at, updated_at) VALUES (?,?, 'pending','init',0,0,3,'','[]','[]',?,?)".to_string(),
            vec![json!(product_id), json!(ozon_url), json!(now), json!(now)],
        )
        .await
        .unwrap_or(0)
    }

    /// 取某商品最新（id 最大）的一条 job。
    pub async fn get_latest_by_product(product_id: i64) -> Option<Value> {
        blocking::get_one_vals(
            "SELECT * FROM enrichment_jobs WHERE product_id=? ORDER BY id DESC LIMIT 1".to_string(),
            vec![json!(product_id)],
        )
        .await
        .ok()
        .flatten()
    }

    /// 按 id 取单条 job。
    pub async fn get_one(id: i64) -> Option<Value> {
        blocking::get_one_vals(
            "SELECT * FROM enrichment_jobs WHERE id=? LIMIT 1".to_string(),
            vec![json!(id)],
        )
        .await
        .ok()
        .flatten()
    }

    /// 计算终态写入的 `last_error`：字段只承载真实错误，完成态一律清空。
    /// 采集来源（`detail=dom,reviews=api-page` 等）由日志保留，不进该字段。
    fn terminal_last_error<'a>(status: &str, last_error: &'a str) -> &'a str {
        if status == "completed" {
            ""
        } else {
            last_error
        }
    }

    /// 写状态机：终态（completed/failed/stopped）同时写 finished_at=now。
    pub async fn set_state(
        id: i64,
        status: &str,
        stage: &str,
        progress: f64,
        retry_count: i64,
        last_error: &str,
    ) {
        let last_error = Self::terminal_last_error(status, last_error);
        let now = now_str();
        let is_terminal = matches!(status, "completed" | "failed" | "stopped");
        if is_terminal {
            blocking::execute_vals(
                "UPDATE enrichment_jobs SET status=?, stage=?, progress=?, retry_count=?, last_error=?, updated_at=?, finished_at=? WHERE id=?".to_string(),
                vec![
                    json!(status),
                    json!(stage),
                    json!(progress),
                    json!(retry_count),
                    json!(last_error),
                    json!(now),
                    json!(now),
                    json!(id),
                ],
            )
            .await
            .ok();
        } else {
            blocking::execute_vals(
                "UPDATE enrichment_jobs SET status=?, stage=?, progress=?, retry_count=?, last_error=?, updated_at=? WHERE id=?".to_string(),
                vec![
                    json!(status),
                    json!(stage),
                    json!(progress),
                    json!(retry_count),
                    json!(last_error),
                    json!(now),
                    json!(id),
                ],
            )
            .await
            .ok();
        }
    }

    /// 追加一行日志（logs 为 JSON 文本数组）。
    pub async fn append_log(id: i64, line: String) {
        if let Some(job) = Self::get_one(id).await {
            let mut logs = Self::as_array(job.get("logs").unwrap_or(&Value::Null));
            logs.push(json!(line));
            let logs_json = serde_json::to_string(&logs).unwrap_or_else(|_| "[]".to_string());
            let now = now_str();
            blocking::execute_vals(
                "UPDATE enrichment_jobs SET logs=?, updated_at=? WHERE id=?".to_string(),
                vec![json!(logs_json), json!(now), json!(id)],
            )
            .await
            .ok();
        }
    }

    /// 保存详情：images_json / videos_json 写去重后的 JSON 文本；image_count / video_count=len；
    /// has_description 按非空判定；characteristics 写映射后的 JSON 对象；progress=50。
    pub async fn save_detail(
        id: i64,
        images: &[String],
        videos: &[String],
        description: &str,
        characteristics: &Value,
    ) {
        let mut seen = std::collections::HashSet::new();
        let dedup: Vec<String> = images
            .iter()
            .filter(|u| seen.insert(u.as_str()))
            .cloned()
            .collect();
        let images_json = serde_json::to_string(&dedup).unwrap_or_else(|_| "[]".to_string());
        let image_count = dedup.len() as i64;

        let mut seen_videos = std::collections::HashSet::new();
        let dedup_videos: Vec<String> = videos
            .iter()
            .filter(|u| seen_videos.insert(u.as_str()))
            .cloned()
            .collect();
        let videos_json = serde_json::to_string(&dedup_videos).unwrap_or_else(|_| "[]".to_string());
        let video_count = dedup_videos.len() as i64;

        let has_description = if description.trim().is_empty() { 0 } else { 1 };
        let characteristics_json = if characteristics.is_object() {
            serde_json::to_string(characteristics).unwrap_or_else(|_| "{}".to_string())
        } else {
            "{}".to_string()
        };
        let now = now_str();
        blocking::execute_vals(
            "UPDATE enrichment_jobs SET images_json=?, videos_json=?, image_count=?, video_count=?, description=?, has_description=?, characteristics=?, progress=50, updated_at=? WHERE id=?".to_string(),
            vec![
                json!(images_json),
                json!(videos_json),
                json!(image_count),
                json!(video_count),
                json!(description),
                json!(has_description),
                json!(characteristics_json),
                json!(now),
                json!(id),
            ],
        )
        .await
        .ok();
    }

    /// 将映射后的 characteristics 回写到 collected_products，供 ProductEditor buildInitialDraft 读取。
    pub async fn save_product_characteristics(product_id: i64, characteristics: &Value) {
        if product_id <= 0 {
            return;
        }
        let characteristics_json = if characteristics.is_object() {
            serde_json::to_string(characteristics).unwrap_or_else(|_| "{}".to_string())
        } else {
            "{}".to_string()
        };
        let now = now_str();
        blocking::execute_vals(
            "UPDATE collected_products SET characteristics=?, updated_at=? WHERE id=?".to_string(),
            vec![json!(characteristics_json), json!(now), json!(product_id)],
        )
        .await
        .ok();
    }

    /// 将商品详细描述回写到 collected_products.description。
    ///
    /// 此前 description 只写进 enrichment_jobs，collected_products.description 在主采集阶段
    /// 又被误写成 1688 货源描述，导致编辑页「简介/描述」长期为空。这里把 Ozon 商品自身的
    /// 详细描述回写，仅在非空时覆盖，避免用空值冲掉已有内容。
    ///
    /// 另外：`description` 若只是链接 / widget 配置 JSON / 标题截断（探针误命中），
    /// 一律丢弃 —— 历史上 1432504525、5792081929、3108687901 的「简介/描述」
    /// 分别被写成了商品 URL、widget JSON、商品标题。
    pub async fn save_product_description(product_id: i64, description: &str) {
        if product_id <= 0 || description.trim().is_empty() {
            return;
        }
        // 标题比对需要同一行的数据；查不到就退化为「只过滤 URL/JSON」。
        let title = blocking::get_one_vals(
            "SELECT title FROM collected_products WHERE id=?".to_string(),
            vec![json!(product_id)],
        )
        .await
        .ok()
        .flatten()
        .and_then(|v| v.get("title").and_then(|x| x.as_str()).map(str::to_string))
        .unwrap_or_default();
        if crate::application::is_noise_description(description, &title) {
            return;
        }
        let now = now_str();
        blocking::execute_vals(
            "UPDATE collected_products SET description=?, updated_at=? WHERE id=?".to_string(),
            vec![json!(description.trim()), json!(now), json!(product_id)],
        )
        .await
        .ok();
    }

    /// 回写 PDP 商业字段：跟卖（双轨列）/ 价格体系 / 卖家。
    ///
    /// 背景（2026-11-08 线上问题）：首采只扫列表页卡片，卡片上**没有**跟卖信息，
    /// 于是 `follow_seller_count` / `follow_lowest_price` 恒为默认 0 —— 采集箱显示
    /// 「跟卖 0 人 / ₽0.00」，而商品详情页真实是「278 个卖家 / 最低 534 ₽」。
    /// 素材增强阶段本来就会打开同一个商品页（取图片/描述/评论），顺手跑一次 PDP
    /// 商业字段探针即可补齐，不需要额外导航。
    ///
    /// 取值纪律：探针「未采到」用哨兵表示（跟卖数 -1、价格 None），此时**保留库内原值**，
    /// 绝不把「未采到」写成 0 —— 0 在业务上表示「确实没有跟卖」，二者必须可区分。
    pub async fn save_product_commercial(
        product_id: i64,
        follow_count: i64,
        follow_min_price: Option<f64>,
        black_price: Option<f64>,
        green_price: Option<f64>,
        wallet_price: Option<f64>,
        price_currency: &str,
        seller_name: &str,
        seller_link: &str,
        seller_id: i64,
    ) {
        if product_id <= 0 {
            return;
        }
        let has_follow = follow_count >= 0;
        let has_min = follow_min_price.map(|v| v > 0.0).unwrap_or(false);
        if !has_follow
            && !has_min
            && black_price.is_none()
            && green_price.is_none()
            && seller_name.trim().is_empty()
        {
            return;
        }
        let now = now_str();
        let n = |v: Option<f64>| v.map(|x| json!(x)).unwrap_or(Value::Null);
        blocking::execute_vals(
            "UPDATE collected_products SET \
               follow_seller_count=CASE WHEN ?>0 THEN ? ELSE follow_seller_count END, \
               follow_lowest_price=CASE WHEN ?>0 THEN ? ELSE follow_lowest_price END, \
               follow_count=CASE WHEN ?>0 THEN ? ELSE follow_count END, \
               follow_min_price=COALESCE(?, follow_min_price), \
               black_price=COALESCE(?, black_price), \
               green_price=COALESCE(?, green_price), \
               wallet_price=COALESCE(?, wallet_price), \
               price_currency=CASE WHEN COALESCE(price_currency,'')='' THEN ? ELSE price_currency END, \
               seller_name=CASE WHEN COALESCE(seller_name,'')='' THEN ? ELSE seller_name END, \
               seller_link=CASE WHEN COALESCE(seller_link,'')='' THEN ? ELSE seller_link END, \
               seller_id=CASE WHEN COALESCE(seller_id,0)<=0 THEN ? ELSE seller_id END, \
               updated_at=? \
             WHERE id=?"
                .to_string(),
            vec![
                json!(follow_count),
                json!(follow_count),
                n(follow_min_price),
                n(follow_min_price),
                json!(follow_count),
                json!(follow_count),
                n(follow_min_price),
                n(black_price),
                n(green_price),
                n(wallet_price),
                json!(price_currency),
                json!(seller_name),
                json!(seller_link),
                json!(seller_id),
                json!(now),
                json!(product_id),
            ],
        )
        .await
        .ok();
    }

    /// 保存评论：逐条入库（rating 仅 1/2/5）；video_review_count 为含 video_url 非空的条数。
    /// 返回 (review_count, video_review_count)。
    pub async fn save_reviews(
        job_id: i64,
        product_id: i64,
        reviews: &[EnrichmentReviewInput],
    ) -> (i64, i64) {
        let mut video_count: i64 = 0;
        for r in reviews {
            if !r.video_url.trim().is_empty() {
                video_count += 1;
            }
            blocking::execute_vals(
                "INSERT INTO enrichment_reviews (job_id, product_id, rating, content, review_time, nickname, video_url, bucket) VALUES (?,?,?,?,?,?,?,?)".to_string(),
                vec![
                    json!(job_id),
                    json!(product_id),
                    json!(r.rating),
                    json!(r.content),
                    json!(r.review_time),
                    json!(r.nickname),
                    json!(r.video_url),
                    json!(r.bucket),
                ],
            )
            .await
            .ok();
        }
        let review_count = reviews.len() as i64;
        let now = now_str();
        blocking::execute_vals(
            "UPDATE enrichment_jobs SET review_count=?, video_review_count=?, progress=90, updated_at=? WHERE id=?".to_string(),
            vec![json!(review_count), json!(video_count), json!(now), json!(job_id)],
        )
        .await
        .ok();
        (review_count, video_count)
    }

    /// 重置为可重试状态：清空上次采集结果，避免旧图片/描述/评论残留导致「重新采集」看起来没生效。
    pub async fn reset_for_retry(id: i64) {
        let now = now_str();
        // 重置状态字段并清空详情与评论计数（包括图片、视频、描述、特性、日志）
        blocking::execute_vals(
            "UPDATE enrichment_jobs SET status='pending', stage='init', progress=0, retry_count=0, last_error='', finished_at=NULL, images_json='[]', videos_json='[]', image_count=0, video_count=0, description='', has_description=0, review_count=0, video_review_count=0, characteristics='{}', logs='[]', updated_at=? WHERE id=?".to_string(),
            vec![json!(now), json!(id)],
        )
        .await
        .ok();
        // 删除旧评论，防止重复累积；review_summaries 由 summary 接口按需重新生成。
        blocking::execute_vals(
            "DELETE FROM enrichment_reviews WHERE job_id=?".to_string(),
            vec![json!(id)],
        )
        .await
        .ok();
    }

    /// 删除 job 及其全部评论。
    pub async fn delete_job(id: i64) {
        blocking::execute_vals(
            "DELETE FROM enrichment_reviews WHERE job_id=?".to_string(),
            vec![json!(id)],
        )
        .await
        .ok();
        blocking::execute_vals(
            "DELETE FROM enrichment_jobs WHERE id=?".to_string(),
            vec![json!(id)],
        )
        .await
        .ok();
    }

    /// 按 bucket 聚合某 job 的评论数。
    async fn bucket_counts(job_id: i64) -> Vec<Value> {
        let rows = blocking::query_vals(
            "SELECT bucket, COUNT(*) as c FROM enrichment_reviews WHERE job_id=? GROUP BY bucket"
                .to_string(),
            vec![json!(job_id)],
        )
        .await
        .unwrap_or_default();
        rows.into_iter()
            .map(|r| {
                json!({
                    "bucket": s(&r, "bucket"),
                    "count": r.get("c").and_then(|x| x.as_i64()).unwrap_or(0),
                })
            })
            .collect()
    }

    /// 轮询摘要：返回最新 job 的状态/阶段/进度/计数，以及按 bucket 聚合的评论数。
    pub async fn summary_by_product(product_id: i64) -> Value {
        match Self::get_latest_by_product(product_id).await {
            None => json!({ "job": Value::Null, "buckets": Vec::<Value>::new() }),
            Some(j) => {
                let job_id = j.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
                let buckets = Self::bucket_counts(job_id).await;
                // images_json / videos_json 经 db::to_json 可能已是 Value::Array，也可能仍是 JSON 字符串，
                // 统一用 as_array 兼容两种形态后返回给前端。
                let images_json = Self::as_array(j.get("images_json").unwrap_or(&Value::Null));
                let videos_json = Self::as_array(j.get("videos_json").unwrap_or(&Value::Null));
                // description 可能被 to_json 解析为对象，必须保证返回字符串，避免前端 ReactMarkdown 收到对象报错。
                let description_val = crate::application::json_or_string(&j, "description");
                let description_str = match description_val {
                    Value::String(s) => s,
                    Value::Null => String::new(),
                    other => serde_json::to_string_pretty(&other).unwrap_or_default(),
                };
                // characteristics 经 to_json 可能已是对象；统一按对象返回，供前端「属性参数」回填。
                let characteristics_obj =
                    Self::as_object(j.get("characteristics").unwrap_or(&Value::Null));
                json!({
                    "job": {
                        "id": job_id,
                        "product_id": product_id,
                        "ozon_url": s(&j, "ozon_url"),
                        "status": s(&j, "status"),
                        "stage": s(&j, "stage"),
                        "progress": j.get("progress").and_then(|x| x.as_f64()).unwrap_or(0.0),
                        "retry_count": j.get("retry_count").and_then(|x| x.as_i64()).unwrap_or(0),
                        "image_count": j.get("image_count").and_then(|x| x.as_i64()).unwrap_or(0),
                        "video_count": j.get("video_count").and_then(|x| x.as_i64()).unwrap_or(0),
                        "has_description": j.get("has_description").and_then(|x| x.as_i64()).unwrap_or(0),
                        "description": description_str,
                        "images_json": images_json,
                        "videos_json": videos_json,
                        "review_count": j.get("review_count").and_then(|x| x.as_i64()).unwrap_or(0),
                        "video_review_count": j.get("video_review_count").and_then(|x| x.as_i64()).unwrap_or(0),
                        "characteristics": Value::Object(characteristics_obj),
                        "last_error": s(&j, "last_error"),
                    },
                    "buckets": buckets,
                })
            }
        }
    }

    /// 分页读取某 job 的评论详情。
    ///
    /// 参数：
    /// - `job_id`：素材增强任务 ID；
    /// - `page`：从 1 开始；
    /// - `page_size`：每页条数，上限 100。
    ///
    /// 返回：{ "reviews": [...], "total": N, "page", "page_size", "pages" }
    pub async fn list_reviews(job_id: i64, page: i64, page_size: i64) -> Value {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;

        let total = blocking::get_one_vals(
            "SELECT COUNT(*) as c FROM enrichment_reviews WHERE job_id=?".to_string(),
            vec![json!(job_id)],
        )
        .await
        .ok()
        .flatten()
        .and_then(|r| r.get("c").and_then(|x| x.as_i64()))
        .unwrap_or(0);

        // 注意：enrichment_reviews 表当前无 created_at 列，SELECT 必须只查实际存在的列，
        // 否则会因「no such column」失败并返回空数组（表现为 total>0 但 reviews=[]）。
        let rows = blocking::query_vals(
            "SELECT id, rating, content, review_time, nickname, video_url, bucket FROM enrichment_reviews WHERE job_id=? ORDER BY id DESC LIMIT ? OFFSET ?".to_string(),
            vec![json!(job_id), json!(page_size), json!(offset)],
        )
        .await
        .unwrap_or_default();

        let reviews: Vec<Value> = rows
            .into_iter()
            .map(|r| {
                json!({
                    "id": r.get("id").and_then(|x| x.as_i64()).unwrap_or(0),
                    "rating": r.get("rating").and_then(|x| x.as_i64()).unwrap_or(0),
                    "content": s(&r, "content"),
                    "review_time": s(&r, "review_time"),
                    "nickname": s(&r, "nickname"),
                    "video_url": s(&r, "video_url"),
                    "bucket": s(&r, "bucket"),
                })
            })
            .collect();

        let pages = ((total + page_size - 1) / page_size).max(1);
        json!({
            "reviews": reviews,
            "total": total,
            "page": page,
            "page_size": page_size,
            "pages": pages,
        })
    }
}

#[cfg(test)]
#[path = "tests_enrichment_repository.rs"]
mod tests_enrichment_repository;
