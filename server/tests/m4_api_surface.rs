//! M4 回归护栏：数据访问层（domain 实体 + 4 个 Repository 抽象）的 API 表面未被破坏。
//!
//! 设计依据：docs/refactor_m4_design.md §3.1（domain 实体 + raw 兜底）/ §3.4（Repository 抽象）。
//! 本测试为 M4「新增数据访问层」留一道编译期 + 运行期护栏：
//!
//! 1) 编译期解析：引用 4 个 `Rusqlite*Repository` 结构体类型、4 个 `Repository` trait 的
//!    impl 关系、各 trait 方法项与 domain 实体的 `from_value`/`to_value` 签名。若 M4 改坏了
//!    任意一项的可见性 / 签名（例如把 re-export 去掉、改了 trait 方法签名、删了 impl），
//!    本测试将无法编译，立即暴露回归。
//! 2) 运行期 smoke：仅调用不依赖外部资源（无 SQLite / 无网络）的纯内存操作——
//!    `Product::from_value` / `to_value` 往返，确认 `raw` 兜底字段保留未建模列（50+ 列宽表
//!    round-trip 不丢字段），并轻量 smoke Task/Source/Shop 的 `from_value` + `raw` 兜底。
//!
//! 注意：本测试不改动任何业务源码；不调用任何 Repository 的 async 方法（其需 SQLite 连接），
//! 以避免引入外部资源依赖。
use ai_tool_core::domain::{Product, Shop, Source, Task};
use ai_tool_core::persistence::repositories::{
    ProductRepository, RusqliteProductRepository, RusqliteShopRepository, RusqliteSourceRepository,
    RusqliteTaskRepository, ShopRepository, SourceRepository, TaskRepository,
};
use serde_json::{json, Value};

#[test]
fn m4_domain_repository_api_surface_intact() {
    // ---------- 编译期解析护栏 ----------
    // 1) 4 个 Rusqlite* Repository 结构体类型可解析（证明 M4 新模块 pub 可见性未被破坏）
    let _t: Option<RusqliteTaskRepository> = None;
    let _p: Option<RusqliteProductRepository> = None;
    let _s: Option<RusqliteSourceRepository> = None;
    let _sh: Option<RusqliteShopRepository> = None;

    // 2) 4 个 Repository trait 确实被对应结构体实现（编译期证明 trait 名称 + impl 存在）
    fn _assert_task<T: TaskRepository>() {}
    fn _assert_product<T: ProductRepository>() {}
    fn _assert_source<T: SourceRepository>() {}
    fn _assert_shop<T: ShopRepository>() {}
    let _ = _assert_task::<RusqliteTaskRepository>;
    let _ = _assert_product::<RusqliteProductRepository>;
    let _ = _assert_source::<RusqliteSourceRepository>;
    let _ = _assert_shop::<RusqliteShopRepository>;

    // 3) 各 Repository trait 方法项可被引用（名字/可见性仍在；async fn 仅取函数项，
    //    具体签名由编译期 + 调用方共同保证）。覆盖 TaskRepository / ProductRepository /
    //    SourceRepository / ShopRepository 全部方法。
    let _ = RusqliteTaskRepository::create;
    let _ = RusqliteTaskRepository::get;
    let _ = RusqliteTaskRepository::list;
    let _ = RusqliteTaskRepository::delete;
    let _ = RusqliteTaskRepository::update_status;
    let _ = RusqliteTaskRepository::update_progress;
    let _ = RusqliteTaskRepository::mark_stopped;

    let _ = RusqliteProductRepository::get;
    let _ = RusqliteProductRepository::list_for_task;
    let _ = RusqliteProductRepository::insert;
    let _ = RusqliteProductRepository::apply_source;
    let _ = RusqliteProductRepository::update_pricing;
    let _ = RusqliteProductRepository::mark_listed;
    let _ = RusqliteProductRepository::delete;
    let _ = RusqliteProductRepository::delete_by_task;

    let _ = RusqliteSourceRepository::insert;
    let _ = RusqliteSourceRepository::list_for_product;
    let _ = RusqliteSourceRepository::find_by_link;
    let _ = RusqliteSourceRepository::set_selected;
    let _ = RusqliteSourceRepository::delete;
    let _ = RusqliteSourceRepository::delete_by_product;

    let _ = RusqliteShopRepository::list;
    let _ = RusqliteShopRepository::get;
    let _ = RusqliteShopRepository::create;
    let _ = RusqliteShopRepository::delete;

    // 4) domain 实体的 from_value / to_value 签名绑定（精确 fn 指针类型，签名一旦改坏即编译失败）
    let _ = Product::from_value as fn(&Value) -> Product;
    let _ = Product::to_value as fn(&Product) -> Value;
    let _ = Task::from_value as fn(&Value) -> Task;
    let _ = Task::to_value as fn(&Task) -> Value;
    let _ = Source::from_value as fn(&Value) -> Source;
    let _ = Source::to_value as fn(&Source) -> Value;
    let _ = Shop::from_value as fn(&Value) -> Shop;
    let _ = Shop::to_value as fn(&Shop) -> Value;

    // ---------- 运行期 smoke（纯内存，无外部资源） ----------
    // Product：from_value 解析 + raw 兜底 + to_value 往返（验证 50+ 列宽表不丢字段）
    let v = json!({
        "id": 42,
        "task_id": 7,
        "title": "测试商品",
        "weight_kg": 2.5,
        "images": "[\"http://x/a.png\"]",
        "plugin_custom_field": "兜底值"
    });
    let p = Product::from_value(&v);
    assert_eq!(p.id, 42, "Product::from_value 应解析已建模字段 id");
    assert_eq!(p.title, "测试商品");
    assert_eq!(p.weight_kg, Some(2.5));
    // raw 兜底字段存在且等于原始行（含未建模的 plugin_custom_field）
    assert_eq!(p.raw, v, "raw 应等于原始 SELECT * 行（未建模列不丢）");
    assert_eq!(
        p.raw.get("plugin_custom_field").and_then(|x| x.as_str()),
        Some("兜底值"),
        "raw 兜底应保留未建模列 plugin_custom_field"
    );
    // to_value() 返回 raw；二次 from_value 重建等价（round-trip 不丢字段）
    let round = Product::from_value(&p.to_value());
    assert_eq!(round.raw, v, "to_value→from_value 往返应保持原始行不变");
    assert_eq!(round.id, 42);

    // Task / Source / Shop：轻量 from_value + raw 兜底 smoke（确认实体可构造、未建模列不丢）
    let tv = json!({"id": 11, "name": "t"});
    let t = Task::from_value(&tv);
    assert_eq!(t.id, 11);
    assert_eq!(t.raw, tv, "Task::from_value raw 兜底应保留原始行");

    let sv = json!({"id": 22, "product_id": 5});
    let s = Source::from_value(&sv);
    assert_eq!(s.id, 22);
    assert_eq!(s.raw, sv, "Source::from_value raw 兜底应保留原始行");

    let shv = json!({"id": 33, "name": "店"});
    let sh = Shop::from_value(&shv);
    assert_eq!(sh.id, 33);
    assert_eq!(sh.raw, shv, "Shop::from_value raw 兜底应保留原始行");
}
