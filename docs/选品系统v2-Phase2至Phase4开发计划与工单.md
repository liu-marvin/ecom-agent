# 选品系统 v2：Phase 2 ～ Phase 4 开发计划与执行工单（Claude 交接版）

> **基线分支**：`feat/selection-optimization`  
> **当前基线提交**：Phase 0（`b8cce4aa` 治理基座与 Workspace 骨架） + Phase 1（`ebba2b18` 去幻觉选品内核、Ozon ACL 与 `AI采集` 接线）  
> **上位规范**：[AGENTS.md](../AGENTS.md) ｜ [系统演进架构蓝图](./系统演进架构蓝图-DDD与平台化演进指南.md) ｜ [技术方案 v2](./选品系统去幻觉与系统化优化技术方案.md) ｜ [ADR-0007](./adr/ADR-0007-pragmatic-modular-monolith-fcis-and-vertical-slices.md)  
> **最后更新**：2026-12-16

---

## 1. 给执行智能体（Claude）的强制执行协议

在领取并实施任何一张工单前，请严格遵守以下工程与治理契约：

1. **先读权威文档**：必须先阅读 [AGENTS.md](../AGENTS.md)、[技术方案 v2](./选品系统去幻觉与系统化优化技术方案.md) 与 [ADR-0001](./adr/) ～ [ADR-0007](./adr/ADR-0007-pragmatic-modular-monolith-fcis-and-vertical-slices.md)。
2. **务实架构分治（ADR-0007）**：
   - `server/crates/selection-core` 内**只放纯函数决策/评分算法（FCIS）**，严禁 I/O、严禁 `serde_json::Value`、严禁出现整词 `ozon`/`maozi`/`wildberries`/`tiktok`/`noon`/`yandex`、严禁全局单例、生产代码严禁 `.unwrap()`/`.expect()`/`panic!()`，单函数 ≤ 50 行（`clippy.toml` 阈值 60）。
   - `server/crates/selection-store` 与 `server/migrations/*.sql` 严格遵守 ANSI SQL 子集（`ON CONFLICT ... DO UPDATE`、UTC RFC3339 时间、强类型 Filter），严禁 `INSERT OR REPLACE` / `INSERT OR IGNORE` / `localtime` / `where_sql` / `db::db()` / `serde_json::Value`；列表检索、漏斗聚合等读切片保持简洁强类型，**禁止为简单查询硬造多层 DDD 空壳套娃**。
   - **瘦前端与增量 TS（ADR-0002 & ADR-0006）**：`frontend/src/{contracts,clients,components/selection}/` **强制 `.ts`/`.tsx`**（`strict: true`，零 `any`、零 `!`，通过 `tsc --noEmit` 与 Biome 检查），且**严禁编写利润/佣金/VAT/保本价/蓝海计算公式**；前端只做交互与展示格式化，一切计算与决策由后端返回。
   - **存量保护**：`Collection.jsx` / `Tasks.jsx` / `Settings.jsx` 仅做最小局部集成，禁止顺手重写或格式化无关代码；**严禁改动历史数据库已有行数据**；保留 `competitor_profit` / `tail_logistics` 物理列不 `DROP`；保持 `enable_ai=false`（「运行」）兼容路径零破坏。
   - **语言规范**：全部代码注释、日志、错误信息与 UI 文案使用**简体中文**。
3. **本机实测验证环境注意事项（重要）**：
   - Rust 测试须传 `TMPDIR=/tmp`；主包测试须串行执行：`cd server && TMPDIR=/tmp cargo test --lib --offline -- --test-threads=1`。
   - 已知基线失败项仅 2 条：`tests_lib::test_maozi_plugin_path_default`（用户此前主动删除 `maozi-plugin-3.0.9/` 目录并决定不恢复）及受其同一互斥锁连带触发的 `tests_lib::test_maozi_plugin_path_env_override`；**严禁恢复该目录**，其余测试必须 100% 通过。
   - 新 Crate 严格 Clippy 检查命令：
     `cd server && cargo +nightly-2025-10-12-aarch64-apple-darwin clippy -p platform-spi -p selection-core -p selection-store --offline --all-targets -- -D warnings`
   - 架构守护门禁：`bash scripts/arch_guard.sh`（须 6/6 通过）。
   - 前端构建：`cd frontend && npm run typecheck && npm run lint && npm run test:unit && npm run build`。
   - **提交粒度**：建议按 **Phase 2 → Phase 3 → Phase 4** 分三批各自验收全绿后做干净的 `git commit`（不要将 `frontend/dist/` 与 `frontend/node_modules/.vite/` 混入源码提交）。

---

## 2. 依赖拓扑总览

```mermaid
flowchart LR
    T2_1["T2-1: 后端排序白名单 + CSV导出"] --> T2_2["T2-2: 前端 TS 契约与 Client"]
    T2_2 --> T2_3["T2-3: 采集箱双口径列与核价弹窗"]

    T3_1["T3-1: 策略 CRUD 与导入导出 API"] --> T3_3["T3-3: PolicyPicker/Modal + Settings"]
    T3_2["T3-2: 全局成本快照与建任务固化"] --> T3_3
    T3_3 --> T3_4["T3-4: Tasks.jsx 极简表单重构"]

    T4_1["T4-1: selection-core 5维蓝海评分"] --> T4_2["T4-2: 拦截池仓储/漏斗/人工捞回 API"]
    T3_1 --> T4_2
    T2_2 --> T4_3["T4-3: BlueOceanBadge + RejectionsModal"]
    T2_3 --> T4_3
    T3_4 --> T4_3
    T4_2 --> T4_3
```

---

## 3. Phase 2 工单：采集箱双口径改版与核价弹窗升级

### Ticket `T2-1`：后端采集箱排序白名单、展示计算字段与 CSV 导出升级
- **依赖**：无（基于 `ebba2b18`）
- **涉及文件**：
  - 修改 [pricing_service.rs](../server/src/application/pricing_service.rs)（`list()` L108-198、`export()` L230-290）
  - 修改 [tests_pricing_service.rs](../server/src/application/tests_pricing_service.rs)
- **具体任务**：
  1. 在 `PricingService::list()` 的 `allowed_fields` 排序白名单新增：
     `deal_price_cny`、`breakeven_price`、`monthly_sales`、`return_cancel_rate`、`blue_ocean_score`。
  2. 在 `PricingService::list()` 的列表项投影中，由后端直接下发只读计算字段 `expected_profit_cny`（当 `my_price > 0.0` 时 `round2(my_price * profit_margin)`，否则为 `null`），确保前端列表页无需推导利润额（严格遵守 `ADR-0006` 瘦前端）。
  3. 更新 `PricingService::export()` 的 CSV 导出：
     - 移除「尾程」「竞品利润」导出列；
     - 新增导出列：**真实成交价(CNY)**、**成交价来源**、**盈亏平衡价(CNY)**、**预期利润(@成交价)**、**假设利润(@挂牌基准)**、**假设利润率**、**退货取消率**、**蓝海评分**、**蓝海评级**；
     - 老商品为 `NULL` 的列导出为空字符串 `""`，绝不输出 `null` / `NaN`。
  4. 为新排序白名单过滤和 CSV 导出（含老数据兼容空值行）编写单元测试。
- **验收标准（DoD）**：
  - `TMPDIR=/tmp cargo test --lib --offline pricing_service` 全绿；
  - 新旧行导出 CSV 表头与列数完全对齐、无报错。

### Ticket `T2-2`：前端选品强类型契约与 API 客户端（严格 TS + Biome）
- **依赖**：`T2-1`
- **涉及文件**：
  - 新建 `frontend/src/contracts/selection.ts`
  - 新建 `frontend/src/clients/selectionClient.ts`
  - 修改 [frontend/src/clients/index.ts](../frontend/src/clients/index.ts)
- **具体任务**：
  1. 新建 `frontend/src/contracts/selection.ts`：
     - 定义全量接口类型（**严禁 `any`、严禁 `!`、严禁业务公式**），覆盖 Phase 2～4：
       - `DealPriceSource`、`PricingUpdateRequestDto`、`DualBasisPricingResultDto`（对齐 `/api/products/:id/pricing`：含 `deal_price_rub`、`deal_price_cny`、`deal_price_source`、`hypothetical_price_cny`、`hypothetical_profit_cny`、`hypothetical_margin`、`deal_premium_pct`，不含已废弃 `compete_ok`）；
       - `PolicyOverridesDto`、`GateOpDto`、`GateStageDto`、`GateRuleSpecDto`、`SelectionPolicyDto`、`SelectionPolicyRecordDto`、`PolicyValidationErrorResponseDto`；
       - `TaskFunnelSummaryDto`、`RejectionRecordDto`、`RejectionListQueryDto`、`RejectionListPageDto`、`ManualOverrideRequestDto`、`BlueOceanDimensionDto`、`BlueOceanDetailDto`。
     - 编写 `unknown` 类型守卫函数（`isDualBasisPricingResult`、`isSelectionPolicyRecord`、`isRejectionListPage` 等）。
  2. 新建 `frontend/src/clients/selectionClient.ts`：
     - 实现统一的超时控制（默认 15s）与强类型错误抛出工具（不改动存量 [api.js](../frontend/src/api.js)）；
     - 封装并导出 API 调用函数：`updateProductPricing`、`listSelectionPolicies`、`createSelectionPolicy`、`updateSelectionPolicy`、`deleteSelectionPolicy`、`importSelectionPolicy`、`getExportPolicyDownloadUrl`、`getTaskFunnel`、`listTaskRejections`、`overrideRejection`。
  3. 在 `frontend/src/clients/index.ts` 中统一 `export *`。
- **验收标准（DoD）**：
  - `cd frontend && npm run typecheck && npm run lint` 零报错；
  - `bash scripts/arch_guard.sh` 6/6 全绿。

### Ticket `T2-3`：采集箱双口径列表改版与核价弹窗升级
- **依赖**：`T2-1`、`T2-2`
- **涉及文件**：
  - 修改 [Collection.jsx](../frontend/src/views/Collection.jsx)（仅改表头/单元格 L980-1150 与核价弹窗 L1610-1748，禁动无关代码）
- **具体任务**：
  1. **采集箱主表格升级**：
     - 彻底移除「竞品利润（`competitor_profit`）」和「尾程（`tail_logistics`）」表头与单元格；
     - 新增列（全部只读渲染后端下发字段，缺值统一渲染 `—`）：
       - **真实成交价**：展示 `deal_price_cny` + `deal_price_rub` + 来源小标签（如「P25降级 / 挂牌降级 / 异常降级」），支持按 `deal_price_cny` 排序；
       - **盈亏平衡价**：展示 `breakeven_price`（支持排序）；
       - **预期利润(@成交价)**：展示后端下发的 `expected_profit_cny` 与 `profit_margin`；
       - **假设利润(@挂牌基准)**：展示 `hypothetical_profit_cny` 与 `hypothetical_margin`；
       - **蓝海评分**占位列：有值展示 `blue_ocean_score` / `blue_ocean_grade`，缺值显示 `—`（Phase 4 替换为 `BlueOceanBadge`）。
  2. **核价弹窗升级**：
     - `PRICE_BASIS_LABEL` 与定价方式切换区新增并**置顶 `deal_price`（「真实成交价 · 推荐」）**；
     - 删除结果区里的「尾程运费」「竞品利润」展示行；
     - 改为**双口径对照区**：并排直观对比「主口径（真实成交价/选中基准：售价、盈亏平衡价、预期利润、利润率）」vs「假设对照口径（@挂牌基准：假设售价、假设利润、假设利润率）」；
     - 保留 `deal_premium_pct > 0.15` 的溢价红色提示；老商品无新字段时全部安全回退 `—`。
- **验收标准（DoD）**：
  - `cd frontend && npm run typecheck && npm run lint && npm run test:unit && npm run build` 全绿；
  - `grep -n "competitor_profit\|tail_logistics\|compete_ok" frontend/src/views/Collection.jsx` 输出为空。

---

## 4. Phase 3 工单：策略导入导出 + 全局成本归口 + 新建任务极简重构

### Ticket `T3-1`：后端策略包 CRUD 与导入导出 API（多租户上下文穿透）
- **依赖**：Phase 1（`ebba2b18`）
- **涉及文件**：
  - 新建 `server/src/api/selection_handlers.rs`（仅路由提取与响应装配，零业务逻辑、零 SQL）
  - 新建 `server/src/application/selection_policy_service.rs`
  - 修改 [server/src/api/mod.rs](../server/src/api/mod.rs)
  - 修改 [server/src/application/mod.rs](../server/src/application/mod.rs)
- **具体任务**：
  1. 在 `SelectionPolicyService` 初始化仓储时基于共享 SQLite 连接（不新建全局连接单例）幂等触发 `seed_builtins(&ExecutionContext::local_default(), &ozon_russia::builtin_policies())`。
  2. 注册 6 个 HTTP 端点（每个 Handler 显式传递 `ExecutionContext::local_default()`，为后续 JWT 中间件留好接缝）：
     - `GET /api/selection/policies?platform=ozon`：列出内置 + 自定义策略包；
     - `POST /api/selection/policies`：新建/克隆自定义策略包（强制 `builtin = false`，校验 `validate_with_plugins`）；
     - `PUT /api/selection/policies/:id`：更新自定义策略包（拦截对内置策略的更新，返回 400 + 中文克隆引导提示）；
     - `DELETE /api/selection/policies/:id`：删除自定义策略包（拦截对内置策略的删除，返回 400）；
     - `GET /api/selection/policies/:id/export`：返回标准格式化 `SelectionPolicy` JSON + 下载头 `Content-Disposition: attachment; filename="<id>.policy.json"`；
     - `POST /api/selection/policies/import`：支持 JSON 字符串或结构化对象导入，校验 `schema_version == "1.0"`、支持平台、算子、`PluginRegistry` 白名单、非负且正和权重、`S > A > B > 0` 阈值，失败返回 HTTP 400 + `errors: string[]` 逐字段中文错误清单，成功强制 `builtin = false` 入库。
  3. 编写单元测试：覆盖导入导出 round-trip、非法插件名/非法版本号拦截、禁止修改/删除内置策略、以及 `api_surface` / `m1_api_surface` / `m4_api_surface` 全绿。
- **验收标准（DoD）**：
  - 全部新增单测与现有 API 表面测试通过；`selection_handlers.rs` 中零 SQL / 零 `rusqlite` 调用。

### Ticket `T3-2`：全局成本配置扩展与新建任务快照固化
- **依赖**：`T3-1`
- **涉及文件**：
  - 修改 [server/src/config.rs](../server/src/config.rs)
  - 修改 `server/src/application/config_service.rs`
  - 修改 [server/src/application/task_service.rs](../server/src/application/task_service.rs)（`create()`、`copy()`）
- **具体任务**：
  1. `server/src/config.rs` 的 `default_cfg().pricing` 补齐全局默认值与强类型读取函数：
     `default_domestic_logistics`、`default_agent_fee`、`default_other_fee`、`default_packaging_fee`、`default_ad_fee_rate`、`default_return_reserve_rate`、`default_fx_buffer_rate`、`default_logistics_provider`、`default_shipping_method`、`default_target_margin`、`vat_rate`（保留原有 `withdrawal_fee_rate`、`payment_processing_fee_rate`）。
  2. `config_service.rs` 补齐新 `pricing` 字段的参数范围校验（费率 `0..1`，金额 `>= 0`）。
  3. `TaskService::create(p)` 升级（完全兼容旧字段与存量 `tests_lib::test_create_task_*`）：
     - 接收可选 `platform`（默认 `"ozon"`）、`policy_id`（默认 `"ozon-balanced-v1"`）、`strategy_overrides`；
     - 校验并加载策略包 + 应用 `with_overrides`，生成不可变 `policy_snapshot_json` 写入 `tasks` 行；
     - 请求体未传成本/费率/物流商时，自动读取全局 `config::load()["pricing"]` 固化写入 `tasks` 行（确保后续修改 Settings 绝不影响历史任务）；
     - `TaskService::copy()` 同步复制新列（不复制 `funnel_stats_json`）。
  4. 补充单元测试：验证新建任务固化策略与全局成本快照、修改全局配置不污染旧任务、旧格式 `custom_rules` 请求仍正常建单。
- **验收标准（DoD）**：
  - `TMPDIR=/tmp cargo test --lib --offline -- --test-threads=1` 中 `task_service`、`config` 与 `tests_lib::test_create_task_*` 全部通过。

### Ticket `T3-3`：前端策略选择器、导入导出弹窗与全局成本设置升级
- **依赖**：`T2-2`、`T3-1`、`T3-2`
- **涉及文件**：
  - 新建 `frontend/src/components/selection/PolicyPicker.tsx`
  - 新建 `frontend/src/components/selection/PolicyImportExportModal.tsx`
  - 修改 [frontend/src/components/selection/index.ts](../frontend/src/components/selection/index.ts)
  - 修改 [Settings.jsx](../frontend/src/views/Settings.jsx)
- **具体任务**：
  1. `PolicyPicker.tsx`：展示「保守 / 均衡（默认推荐）/ 激进」三张透明阈值卡片（列出最低成交利润率、最大跟卖人数、最大退货率、最低月销量），支持下拉切换自定义策略包，并提供「管理/导入导出策略」触发入口。
  2. `PolicyImportExportModal.tsx`：列表查看所有策略、导出 JSON 下载、拖拽/粘贴 JSON 导入（直接展示后端返回的逐字段中文错误数组）、基于内置策略克隆、删除自定义策略（完整处理 `loading / error / empty` 状态）。
  3. `Settings.jsx`：升级「利润计算参数」卡片，暴露全局固定成本（国内物流、货代、其他、包材）、默认物流商与运输方式、各项费率（提现、支付、退货准备金、汇损缓冲、默认广告费率、默认目标利润率）及 **VAT 快捷预设按钮**（`18.03% 进口 VAT` vs `16.67% 旧 NDS`），并挂载策略包管理按钮。
- **验收标准（DoD）**：
  - `cd frontend && npm run typecheck && npm run lint && npm run test:unit && npm run build` 全绿；
  - `bash scripts/arch_guard.sh` 6/6 全绿。

### Ticket `T3-4`：新建任务页面极简重构（[Tasks.jsx](../frontend/src/views/Tasks.jsx)）
- **依赖**：`T3-2`、`T3-3`
- **涉及文件**：
  - 修改 [Tasks.jsx](../frontend/src/views/Tasks.jsx)
- **具体任务**：
  1. 精简主表单为：「任务名 + 采集数量 + 目标 URL + `PolicyPicker`（策略包选择） + 货源偏好（1688/PDD）」。
  2. 移除 15+ 个细碎流量/促销/加购率/点击率输入框及过时文案（「售价按采集价与跟卖最低价的平均价定」等）；展示当前全局成本只读摘要与「前往系统设置修改」入口。
  3. 「高级覆盖（默认折叠）」仅保留 6 项核心覆盖：最低成交利润率(%)、最大跟卖人数、成交价区间（最低/最高 ¥）、最大重量（g）、仅中国跨境可跟卖开关；提交时发送 `policy_id` + `strategy_overrides`。
  4. 任务列表正确展示策略名称并向下兼容无 `policy_id` 的历史旧任务。
- **验收标准（DoD）**：
  - `cd frontend && npm run typecheck && npm run lint && npm run test:unit && npm run build` 全绿；
  - 旧任务列表零报错，新建任务载荷直接走 `T3-2` 新契约。

---

## 5. Phase 4 工单：5 维蓝海评分 + 独立拦截池 + 人工捞回闭环

### Ticket `T4-1`：`selection-core` 实现 5 维可解释蓝海评分（`BlueOceanScorer`）
- **依赖**：Phase 1（`ebba2b18`）
- **涉及文件**：
  - 新建 `server/crates/selection-core/src/scoring.rs`（或拆 `scoring/{mod.rs,dimensions.rs}` 控制单文件 ≤ 300 行、单函数 ≤ 50 行）
  - 修改 [server/crates/selection-core/src/lib.rs](../server/crates/selection-core/src/lib.rs)
- **具体任务**：
  1. 实现纯函数评分引擎 `BlueOceanScorer::score(...) -> BlueOceanReport`（**严禁平台硬编码、严禁 I/O、严禁 `Value`、严禁 `.unwrap()`/`.expect()`/`panic!()`**）。
  2. 严格按 [技术方案 §3.4](./选品系统去幻觉与系统化优化技术方案.md#L135-L148) 实现 5 维百分制（0~100）加权评分与中文拆解理由：
     - `demand`（25）：月销、月销额、周转动态 + 浏览/上架天数；
     - `price_space`（30）：`deal_price / breakeven_price`、预期利润率（搜前无采购价标记 `estimated = true` 并以零采购成本空间占位）；
     - `competition`（25）：跨范式竞争健康度倒数 + 跨境占比 + 报价离散度；
     - `fulfillment`（10）：重量、抛重比、运费占成交价比例；
     - `risk_health`（10）：退货取消率 + 广告费占比/促销天数/转化健康度。
  3. 缺失维度自动以 `policy.scoring.missing_data_neutral_score`（默认 50）中性得分并附明文说明；总分按 `policy.normalized_weights()` 自动归一化，按 `grade_thresholds` 产出 `S / A / B / C` 分级（**仅用于排序与分级，不做准入否决**）。
  4. 补充单元测试：验证蓝海高分品（S 级）、红海 id=144 特征品（C 级）、全缺字段中性兜底 50 分、自定义权重归一化。
- **验收标准（DoD）**：
  - `cargo fmt --check`、新 Crate `clippy -D warnings`、`arch_guard`（6/6）、`cargo test -p selection-core --offline` 全绿。

### Ticket `T4-2`：独立拦截池仓储、漏斗统计与人工捞回闭环（后端）
- **依赖**：`T3-1`、`T4-1`
- **涉及文件**：
  - 新建 `server/crates/selection-store/src/rejection_repo.rs`
  - 修改 [server/crates/selection-store/src/lib.rs](../server/crates/selection-store/src/lib.rs)
  - 新建 `server/src/application/rejection_service.rs`
  - 修改 `server/src/api/selection_handlers.rs` & [server/src/api/mod.rs](../server/src/api/mod.rs)
  - 修改 [worker_collect.rs](../server/src/application/collection_orchestrator/worker_collect.rs)、[worker_source.rs](../server/src/application/collection_orchestrator/worker_source.rs)、[worker_finalize.rs](../server/src/application/collection_orchestrator/worker_finalize.rs)、[product_raw.rs](../server/src/application/sourcing_service/product_raw.rs)
  - 修改 [pricing_recompute.rs](../server/src/application/sourcing_service/pricing_recompute.rs#L221-L244)
- **具体任务**：
  1. `SqliteSelectionRejectionRepository` 实现 `SelectionRejectionRepository` 与漏斗聚合查询（ANSI SQL、强制租户过滤、禁止 `where_sql`、`ON CONFLICT(tenant_id, workspace_id, task_id, item_id) DO UPDATE`）。
  2. 新增 3 个接口：
     - `GET /api/tasks/:id/funnel`：返回 `{ seen, zero_sales, pre_rejected, post_rejected, inserted, overridden, by_code }`；
     - `GET /api/tasks/:id/rejections`：支持 `stage`、`reject_code`、`overridden`、`sort_by`、`page`、`page_size` 强类型过滤排序；
     - `POST /api/rejections/:id/override`：接收 `{ reason, fetch_sources? }`（`reason` 非空必填）；
       - 搜后拦截捞回 → 用 `snapshot_json` + `best_source_json` 幂等写入 `collected_products`（`is_manual_override=1`, `manual_override_reason=reason`）+ `product_sources`，回标 `selection_rejections.overridden=1`；
       - 搜前拦截捞回 → 写入 `collected_products`（`source_status='pending'`, `is_manual_override=1`），并在 `fetch_sources=true` 时触发单品豁免红海门禁的货源补采。
  3. 仅在 `enable_ai=true` 的 `CollectionWorker` 主链路接入拦截记录落库、`tasks.funnel_stats_json` 实时更新，以及入库达标商品的 `blue_ocean_score`/`blue_ocean_grade`/`blue_ocean_detail` 写入（`snapshot_json` 控制体积 `< 2KB`）。
  4. **风险点规避**：修改 `pricing_recompute.rs`（L221-L244），对 `is_manual_override == 1` 的捞回商品在重算时**放开真实覆盖写回**并附 `pricing_warnings`，禁止旧 `guard_recomputed_margin` 掩盖其低利润事实。
- **验收标准（DoD）**：
  - `selection-store` Clippy 零警告 + 单测全绿 + `arch_guard` 6/6 全绿；
  - 宿主串行单测（含拦截、防重复捞回、`is_manual_override=1` 重算保护单测）除已知 2 条 `maozi-plugin-3.0.9` 基线外全部通过。

### Ticket `T4-3`：前端蓝海评分徽章、拦截池漏斗弹窗与权重调优
- **依赖**：`T2-2`、`T2-3`、`T3-4`、`T4-2`
- **涉及文件**：
  - 新建 `frontend/src/components/selection/BlueOceanBadge.tsx`
  - 新建 `frontend/src/components/selection/RejectionsModal.tsx`
  - 修改 [frontend/src/components/selection/index.ts](../frontend/src/components/selection/index.ts)
  - 修改 [Collection.jsx](../frontend/src/views/Collection.jsx)、[Tasks.jsx](../frontend/src/views/Tasks.jsx)、[Settings.jsx](../frontend/src/views/Settings.jsx)
- **具体任务**：
  1. `BlueOceanBadge.tsx`：显示 `S/A/B/C` 徽章与分数，点击/悬停展示 5 维得分进度条、权重与中文理由；`is_manual_override` 为真时叠加「人工捞回」标识与理由。
  2. `RejectionsModal.tsx`：顶部可视化展示任务漏斗（采集 → 0 销量丢弃 → 搜前拦截 → 搜后拦截 → 入库 → 捞回），下方筛选拦截列表（默认按蓝海分降序）与「人工推翻捞回（必填理由）」表单交互。
  3. 最小局部挂载：
     - `Collection.jsx`：蓝海评分列挂载 `BlueOceanBadge`；
     - `Tasks.jsx`：任务行增加漏斗摘要点击触发 `RejectionsModal`；
     - `Settings.jsx`：增加默认 5 维蓝海权重编辑项（读写 `selection.blue_ocean_weights`，前端不做计算）。
- **验收标准（DoD）**：
  - `cd frontend && npm run typecheck && npm run lint && npm run test:unit && npm run build` 全绿；
  - `bash scripts/arch_guard.sh` 6/6 全绿。

---

## 6. 每阶段 Review 验收核对单

每当一个 Phase 交付回审时，按下列条目逐项验收：
1. **门禁验证**：`arch_guard` 6/6、新 Crate `fmt`/`clippy -D warnings` 零警告、`selection-core` 与 `selection-store` 全量单测、主包串行测试、前端 `tsc`/`biome`/`test:unit`/`build` 全绿。
2. **架构纯度**：`selection-core` 内是否只放了纯算法/策略，未出现数据库操作或平台硬编码；读路径/列表查询是否保持精简，无多余套娃抽象。
3. **瘦前端边界**：前端是否零利润/VAT/保本价/蓝海计算公式，老数据缺失字段是否全部安全展示 `—`。
4. **提交洁净度**：无 `frontend/dist/`、`.DS_Store`、临时日志或 `node_modules/.vite` 被污染带入提交。
