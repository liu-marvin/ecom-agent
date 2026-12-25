//! 类型化 Repository（M4 数据访问抽象，Tier A 异步路径）。
//!
//! 设计依据：docs/refactor_m4_design.md §3.4。
pub mod ai_prompt_log_repository;
pub mod app_config_repository;
pub mod category_mapping_repository;
pub mod enrichment_repository;
pub mod listing_detail_repository;
pub mod listing_draft_repository;
pub mod listing_draft_sku_repository;
pub mod listing_upload_log_repository;
pub mod ozon_carriage_repository;
/// Ozon 类目目录统一表 Repository（两源共用，复合主键 cid+type_id）。
pub mod ozon_category_catalog_repository;
/// 卖家后台（ego-lite）俄语类目属性库 Repository。
pub mod ozon_category_repository;
pub mod ozon_feedback_repository;
pub mod product_repository;
pub mod product_sku_repository;
pub mod review_summary_repository;
pub mod shop_repository;
pub mod source_attempt_repository;
pub mod source_repository;
pub mod task_repository;

// M4：重新导出 Repository 结构体与 trait，使 `crate::persistence::repositories::RusqliteXxxRepository`
// 以及 `crate::persistence::repositories::XxxRepository` 顶层路径可用（供各 service 经 `.await` 调用）。
pub use ai_prompt_log_repository::{AiPromptLogRepository, RusqliteAiPromptLogRepository};
pub use app_config_repository::{AppConfigRepository, RusqliteAppConfigRepository};
pub use category_mapping_repository::{
    CategoryMappingRepository, RusqliteCategoryMappingRepository,
};
pub use enrichment_repository::{EnrichmentRepository, EnrichmentReviewInput};
pub use listing_detail_repository::{ListingDetailRepository, RusqliteListingDetailRepository};
pub use listing_draft_repository::{ListingDraftRepository, RusqliteListingDraftRepository};
pub use listing_draft_sku_repository::{
    ListingDraftSkuRepository, RusqliteListingDraftSkuRepository,
};
pub use listing_upload_log_repository::{
    ListingUploadLogRepository, RusqliteListingUploadLogRepository,
};
pub use ozon_carriage_repository::OzonCarriageRepository;
pub use ozon_category_catalog_repository::{CatalogRow, OzonCategoryCatalogRepository};
pub use ozon_category_repository::OzonCategoryRepository;
pub use ozon_feedback_repository::OzonFeedbackRepository;
pub use product_repository::{ProductRepository, RusqliteProductRepository};
pub use product_sku_repository::{ProductSkuRepository, RusqliteProductSkuRepository};
pub use review_summary_repository::ReviewSummaryRepository;
pub use shop_repository::{RusqliteShopRepository, ShopRepository};
pub use source_attempt_repository::{RusqliteSourceAttemptRepository, SourceAttemptRow};
pub use source_repository::{RusqliteSourceRepository, SourceRepository};
pub use task_repository::{RusqliteTaskRepository, TaskRepository};
