//! `ozon_category_sync_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::adapter_port::ozon_port::{OzonError, OzonPort};
use crate::persistence::repositories::ozon_description_category_repository::{
    OzonDescriptionCategoryRepository, CREATE_TABLE_SQL,
};
use async_trait::async_trait;
use serde_json::json;
use std::sync::{Mutex, Once};

/// Mock OzonPort：按 language 返回不同的 tree JSON（DEFAULT 俄文 / ZH_HANS 中文）。
struct MockOzonPort {
    ru_tree: Value,
    zh_tree: Value,
    /// 非空时断言每轮同步用的是热加载后的凭证，而非构造时的旧快照。
    expected_api_key: Option<String>,
    /// 非空时模拟 Ozon 返回错误响应体（用于验证后台任务的日志策略）。
    error: Option<Value>,
}

#[async_trait]
impl OzonPort for MockOzonPort {
    async fn quick_list(&self, _product: &Value, _shop: &Value) -> Value {
        json!({})
    }
    async fn edit_list(&self, _product: &Value, _shop: &Value) -> Value {
        json!({})
    }
    async fn commission_rate(&self, _category_id: i64, _shop: &Value) -> Value {
        json!({})
    }
    async fn ad_fee_rate(&self, _category_id: i64, _shop: &Value) -> Value {
        json!({})
    }
    fn extract_category_id_from_url(&self, _url: &str) -> Option<i64> {
        None
    }
    async fn import_products_v3(&self, _items: Vec<Value>) -> Result<Value, OzonError> {
        Ok(json!({}))
    }
    async fn description_category_tree(
        &self,
        shop_config: &Value,
        language: &str,
    ) -> Result<Value, OzonError> {
        if let Some(expected) = &self.expected_api_key {
            assert_eq!(
                shop_config.get("api_key").and_then(|v| v.as_str()),
                Some(expected.as_str()),
                "后台同步必须每轮热加载当前凭证"
            );
        }
        if let Some(body) = &self.error {
            return Err(OzonError::Api(body.clone()));
        }
        if language == LANG_ZH {
            Ok(self.zh_tree.clone())
        } else {
            Ok(self.ru_tree.clone())
        }
    }
}

/// 构造内存数据库 + 建表 + 返回 repo。
fn make_repo() -> OzonDescriptionCategoryRepository {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(CREATE_TABLE_SQL).unwrap();
    OzonDescriptionCategoryRepository::new(Arc::new(std::sync::Mutex::new(conn)))
}

/// 构造 mock service（俄文树 + 中文树）。
fn make_service(ru_tree: Value, zh_tree: Value) -> OzonCategorySyncService {
    let port = Arc::new(MockOzonPort {
        ru_tree,
        zh_tree,
        expected_api_key: None,
        error: None,
    });
    let repo = make_repo();
    let shop_config = json!({"client_id": "test", "api_key": "test"});
    OzonCategorySyncService::new(port, repo, shop_config)
}

/// 官方结构的俄文树：Дом/Кухня/Термос（叶子带 type_id）。
fn ru_tree_fixture() -> Value {
    json!({
        "result": [
            {
                "description_category_id": 1,
                "category_name": "Дом",
                "disabled": false,
                "children": [
                    {
                        "description_category_id": 2,
                        "category_name": "Кухня",
                        "disabled": false,
                        "children": [
                            {
                                "type_name": "Термос",
                                "type_id": 94024,
                                "disabled": false,
                                "children": []
                            }
                        ]
                    }
                ]
            },
            {
                "description_category_id": 10,
                "category_name": "Электроника",
                "disabled": false,
                "children": []
            }
        ]
    })
}

/// 官方结构的中文树：家居/厨房/保温杯（叶子带 type_id）。
fn zh_tree_fixture() -> Value {
    json!({
        "result": [
            {
                "description_category_id": 1,
                "category_name": "家居",
                "disabled": false,
                "children": [
                    {
                        "description_category_id": 2,
                        "category_name": "厨房",
                        "disabled": false,
                        "children": [
                            {
                                "type_name": "保温杯",
                                "type_id": 94024,
                                "disabled": false,
                                "children": []
                            }
                        ]
                    }
                ]
            },
            {
                "description_category_id": 10,
                "category_name": "电子产品",
                "disabled": false,
                "children": []
            }
        ]
    })
}

/// sync_full 基本测试：DEFAULT + ZH_HANS 两次拉取合并，验证 name_ru / name_zh / type_id。
#[tokio::test]
async fn test_sync_full_basic() {
    let service = make_service(ru_tree_fixture(), zh_tree_fixture());
    let count = service.sync_full().await.unwrap();
    // 行 = 2 个 desc_cat（Дом、Кухня）+ 1 个叶子 desc_cat（Электроника）。
    // type 节点（Термос）不独立成行，归并到 Кухня 行。
    assert_eq!(count, 3, "应 upsert 3 行（Дом / Кухня+type / Электроника）");

    let repo = &service.repo;

    // 非叶子：Дом，is_leaf=0，type_id=0，name_zh 合并自 ZH_HANS。
    let non_leaf = repo.find_by_id(1).unwrap().unwrap();
    assert_eq!(non_leaf["name_ru"].as_str(), Some("Дом"));
    assert_eq!(non_leaf["name_zh"].as_str(), Some("家居"));
    assert_eq!(non_leaf["is_leaf"].as_i64(), Some(0));
    assert_eq!(non_leaf["type_id"].as_i64(), Some(0));

    // 叶子归并：Кухня 行 id=2，type_id=94024（来自子 type 节点 Термос），
    // name = type 的 type_name（俄文 Термос / 中文 保温杯）。
    let leaf = repo.find_by_id(2).unwrap().unwrap();
    assert_eq!(leaf["name_ru"].as_str(), Some("Термос"));
    assert_eq!(leaf["name_zh"].as_str(), Some("保温杯"));
    assert_eq!(leaf["type_id"].as_i64(), Some(94024));
    assert_eq!(leaf["parent_id"].as_i64(), Some(1));
    assert_eq!(leaf["is_leaf"].as_i64(), Some(1));

    // children 为空数组的 desc_cat：兜底为叶子，type_id=0，name=category_name。
    let leaf2 = repo.find_by_id(10).unwrap().unwrap();
    assert_eq!(leaf2["name_ru"].as_str(), Some("Электроника"));
    assert_eq!(leaf2["name_zh"].as_str(), Some("电子产品"));
    assert_eq!(leaf2["is_leaf"].as_i64(), Some(1));
    assert_eq!(leaf2["type_id"].as_i64(), Some(0));

    // type 节点不独立成行：id=3 不存在。
    assert!(repo.find_by_id(3).unwrap().is_none());

    // reverse_lookup：path 用归并后的叶子名（type_name）拼接。
    let lookup = repo.reverse_lookup(2).unwrap();
    assert_eq!(lookup["path_ru"].as_str(), Some("Дом/Термос"));
    assert_eq!(lookup["path_zh"].as_str(), Some("家居/保温杯"));
    assert_eq!(lookup["type_id"].as_i64(), Some(94024));
    assert_eq!(lookup["is_leaf"].as_i64(), Some(1));
}

/// flatten_tree 递归扁平化测试（官方结构 + language 参数）。
/// type 节点归并到父 desc_cat 行。
#[test]
fn test_flatten_tree() {
    let tree = json!({
        "result": [
            {
                "description_category_id": 1,
                "category_name": "A",
                "disabled": false,
                "children": [
                    {
                        "type_name": "B",
                        "type_id": 9,
                        "disabled": false,
                        "children": []
                    }
                ]
            }
        ]
    });
    let rows = flatten_tree(&tree, LANG_RU);
    assert_eq!(rows.len(), 1, "type 节点归并到 desc_cat 1 行");
    assert_eq!(rows[0].id, 1);
    assert_eq!(rows[0].parent_id, 0); // 根节点
    assert_eq!(rows[0].is_leaf, 1); // children 全是 type → 叶子
    assert_eq!(rows[0].type_id, 9); // 归并子 type 的 type_id
    assert_eq!(rows[0].name_ru, "B"); // name 用 type_name
    assert_eq!(rows[0].name_zh, ""); // RU 树不填中文
}

/// flatten_tree 中文分支：ZH_HANS 填 name_zh（type_name 归并）。
#[test]
fn test_flatten_tree_zh_lang() {
    let tree = json!({
        "result": [
            {
                "description_category_id": 1,
                "category_name": "家居",
                "disabled": false,
                "children": [
                    {
                        "type_name": "保温杯",
                        "type_id": 94024,
                        "disabled": false,
                        "children": []
                    }
                ]
            }
        ]
    });
    let rows = flatten_tree(&tree, LANG_ZH);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name_zh, "保温杯"); // 归并 type_name
    assert_eq!(rows[0].name_ru, "");
    assert_eq!(rows[0].type_id, 94024);
    assert_eq!(rows[0].is_leaf, 1);
}

/// 多级 desc_cat 嵌套：每层递归 parent_id 传递正确。
#[test]
fn test_flatten_tree_nested() {
    let tree = json!({
        "result": [
            {
                "description_category_id": 1,
                "category_name": "A",
                "disabled": false,
                "children": [
                    {
                        "description_category_id": 2,
                        "category_name": "B",
                        "disabled": false,
                        "children": [
                            {
                                "type_name": "C",
                                "type_id": 99,
                                "disabled": false,
                                "children": []
                            }
                        ]
                    }
                ]
            }
        ]
    });
    let rows = flatten_tree(&tree, LANG_RU);
    assert_eq!(rows.len(), 2);
    // 根 A：非叶子，parent=0。
    assert_eq!(rows[0].id, 1);
    assert_eq!(rows[0].parent_id, 0);
    assert_eq!(rows[0].is_leaf, 0);
    assert_eq!(rows[0].type_id, 0);
    // B：叶子（children 全是 type），parent=1，type_id 归并 99。
    assert_eq!(rows[1].id, 2);
    assert_eq!(rows[1].parent_id, 1);
    assert_eq!(rows[1].is_leaf, 1);
    assert_eq!(rows[1].type_id, 99);
    assert_eq!(rows[1].name_ru, "C");
}

/// flatten_tree 空结果。
#[test]
fn test_flatten_tree_empty() {
    let tree = json!({"result": []});
    let rows = flatten_tree(&tree, LANG_RU);
    assert!(rows.is_empty());
}

/// 无效节点（无 description_category_id 的 type 节点直接出现在 result 顶层）应被跳过。
#[test]
fn test_flatten_tree_skips_invalid() {
    let tree = json!({
        "result": [
            {"type_name": "no-desc-id", "type_id": 5, "disabled": false, "children": []}
        ]
    });
    let rows = flatten_tree(&tree, LANG_RU);
    assert!(rows.is_empty());
}

/// spawn_background 幂等性测试。
#[test]
fn test_spawn_background_idempotent() {
    let flag = AtomicBool::new(false);
    let port: Arc<dyn OzonPort> = Arc::new(MockOzonPort {
        ru_tree: json!({"result": []}),
        zh_tree: json!({"result": []}),
        expected_api_key: None,
        error: None,
    });
    let cfg = json!({"client_id": "test"});

    // 无 tokio 运行时应返回 false 并复位 flag。
    let r1 = OzonCategorySyncService::spawn_background_with(
        &flag,
        port.clone(),
        make_repo(),
        cfg.clone(),
    );
    assert!(!r1, "无运行时应返回 false");
    // flag 应被复位。
    assert!(!flag.load(Ordering::SeqCst), "flag 应被复位");
}

/// spawn_background_with 在无运行时时可再次调用（flag 被复位）。
#[test]
fn test_spawn_background_reset_flag_on_no_runtime() {
    let flag = AtomicBool::new(false);
    let port: Arc<dyn OzonPort> = Arc::new(MockOzonPort {
        ru_tree: json!({"result": []}),
        zh_tree: json!({"result": []}),
        expected_api_key: None,
        error: None,
    });
    let cfg = json!({});
    // 第一次：无运行时 → false + 复位
    let _ = OzonCategorySyncService::spawn_background_with(
        &flag,
        port.clone(),
        make_repo(),
        cfg.clone(),
    );
    // 第二次：flag 已复位，应再次尝试 → 仍无运行时 → false + 复位
    let _ = OzonCategorySyncService::spawn_background_with(&flag, port, make_repo(), cfg);
    assert!(!flag.load(Ordering::SeqCst));
}

/// 后台任务必须热加载凭证：用户改密钥后无需重启服务。
#[tokio::test]
async fn config_loader_overrides_constructor_snapshot() {
    fn loader() -> Option<Value> {
        Some(json!({"client_id": "loader", "api_key": "from_loader"}))
    }
    let port = Arc::new(MockOzonPort {
        ru_tree: json!({"result": []}),
        zh_tree: json!({"result": []}),
        expected_api_key: Some("from_loader".to_string()),
        error: None,
    });
    let service = OzonCategorySyncService::with_config_loader(
        port,
        make_repo(),
        json!({"client_id": "snapshot", "api_key": "from_snapshot"}),
        loader,
    );
    assert_eq!(service.sync_full().await.unwrap(), 0);
}

/// 凭证/权限/未配置类失败进入低频静默重试，普通网络错误仍按正常刷新处理。
#[test]
fn permanent_failure_is_classified_correctly() {
    assert!(is_permanent_sync_failure(
        "description_category_tree(DEFAULT): Ozon API 错误: {\"code\":7,\"message\":\"Api-key is deactivated, use another one or generate a new one\"}"
    ));
    assert!(is_permanent_sync_failure(
        "description_category_tree(DEFAULT): Ozon API 错误: {\"code\":7,\"message\":\"Api access disabled, please contact support\"}"
    ));
    assert!(is_permanent_sync_failure("未配置 Ozon Seller API 凭证"));
    assert!(!is_permanent_sync_failure("网络请求失败: timeout"));
}

static CAPTURED_LOGS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static LOGGER_INIT: Once = Once::new();

struct CaptureLogger;

impl log::Log for CaptureLogger {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        CAPTURED_LOGS
            .lock()
            .unwrap()
            .push(format!("{} {}", record.level(), record.args()));
    }
    fn flush(&self) {}
}

fn init_capture_logger() {
    LOGGER_INIT.call_once(|| {
        let _ = log::set_boxed_logger(Box::new(CaptureLogger));
        log::set_max_level(log::LevelFilter::Debug);
    });
}

/// 复现启动期「首次同步失败」：应只有一条带正确诊断的 WARN，且不再打 ERROR。
#[tokio::test]
async fn credential_failure_logs_once_and_retries_silently() {
    init_capture_logger();
    CAPTURED_LOGS.lock().unwrap().clear();
    std::env::set_var("OZON_CATEGORY_SYNC_DELAY_SECS", "1");

    let flag = AtomicBool::new(false);
    let port: Arc<dyn OzonPort> = Arc::new(MockOzonPort {
        ru_tree: json!({"result": []}),
        zh_tree: json!({"result": []}),
        expected_api_key: None,
        error: Some(json!({
            "code": 7,
            "message": "Api-key is deactivated, use another one or generate a new one"
        })),
    });
    let started = OzonCategorySyncService::spawn_background_with_config_loader(
        &flag,
        port,
        make_repo(),
        json!({"client_id": "x", "api_key": "y"}),
        None,
    );
    assert!(started);

    // 覆盖首次失败 + 至少两轮静默重试。
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    std::env::remove_var("OZON_CATEGORY_SYNC_DELAY_SECS");

    let logs = CAPTURED_LOGS.lock().unwrap();
    let sync_warns: Vec<&String> = logs
        .iter()
        .filter(|l| l.starts_with("WARN") && l.contains("[ozon_category_sync]"))
        .collect();
    assert_eq!(
        sync_warns.len(),
        1,
        "同一凭证失败只应记一条 warn，实际: {:?}",
        sync_warns
    );
    assert!(sync_warns[0].contains("密钥已停用"));
    assert!(sync_warns[0].contains("继续使用本地类目缓存"));
    assert!(!logs
        .iter()
        .any(|l| l.starts_with("ERROR") && l.contains("[ozon_category_sync]")));
}
