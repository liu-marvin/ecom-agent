# 四个 Ozon 项目的 CodeGraph 源码对比

2027-01-01｜对照基线：ecom-agent dev，HEAD `f551e4475711ab3d0be8b1c212f3c03af4f49f79`，按本地工作树静态分析，非干净构建。落地见[优化方案与开发计划](../Ozon选品系统优化方案与开发计划.md)。

**结论：保留现有 Rust 模块化单体。** 四个项目分别擅长候选筛选、运营预览、分阶段核价和安全试跑，没有一个在本次追踪中证明能替代「逐 SKU 找到同款、确认一件价、按保守竞争价核算、拦住失效草稿」整条链。值得移植的是设计约束，而不是再接一个 Python 服务。

## 1. 样本、可复核性与边界

四个 main 分支均浅克隆到本机 `~/Codex/ozon-research-20270101/<仓库名>`，独立建图。下表日期为提交日期，不代表发布日期。链接固定到研究版本；索引数量只衡量图规模，不代表完成度。

| 仓库 | 提交 / 日期 | 文件 / 节点 / 边 | 已追到的完成边界 | 复用限制 |
|---|---|---:|---|---|
| [tanxu1993/select_product](https://github.com/tanxu1993/select_product/blob/a74f18755429c52b973ed7fba43d33f499f32ac3/src/ozon_selection/services/ozon_candidate_pipeline.py#L74) | a74f187 / 07-10 | 138 / 2044 / 4365 | 有批量采集、规则评价、图搜精选及测试；不是逐 SKU 履约证明 | 未见根目录许可，仅读设计 |
| [kennard520/ozon-helper](https://github.com/kennard520/ozon-helper/blob/bdb744106d8610ca187beabc4ea1afe3b724b78c/apps/webui/src/webui/services/_publish.py#L79) | bdb7441 / 10-13 | 441 / 7135 / 18555 | 有 Web 工作台、插件、费表、预览和提交路径；未验证线上店铺 | 未见根目录许可，仅读设计 |
| [jlcglobal/jlc-global-ozon-auto-listing](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/pricing-engine/pricing_engine/service.py#L414) | e173daf / 12-30 | 237 / 7667 / 22216 | 有市场评分、SKU 定价包和阶段状态；上传建议不是平台回执 | [PolyForm Noncommercial](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/LICENSE)，另有[商业许可说明](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/COMMERCIAL-LICENSE.md)，不移植代码 |
| [miaorrr8888-cloud/ozon-product-uploader](https://github.com/miaorrr8888-cloud/ozon-product-uploader/blob/a80d1fbdeebc80ced98745abd0e5a7306aa7ae4d/upload.py#L218) | a80d1fb / 12-19 | 37 / 337 / 640 | 有命令行转换、检查、模拟与真实上传分支；不是上游选品器 | [MIT](https://github.com/miaorrr8888-cloud/ozon-product-uploader/blob/a80d1fbdeebc80ced98745abd0e5a7306aa7ae4d/LICENSE)，本次仍只借鉴思路 |
| ecom-agent | f551e44 | 552 / 11611 / 40707 | 采集、找源、门禁、评分、草稿、预检均有实现；并非所有入口口径相同 | 遵循本仓库 ADR |

使用 CodeGraph CLI 1.6.4，先定位定义，再反查生产入口、排除测试调用，最后读源码确认条件、字段以及实际写入。可在独立研究副本中复查：

```sh
git rev-parse HEAD
codegraph status
# 未建图的外部副本才执行 codegraph init -iy --local-only
# 以下各行在相应仓库根运行
codegraph callees finalize_collected_products   # select_product
codegraph callers _validate_and_build_item     # ozon-helper
codegraph callees build_pricing_package        # jlc-global-ozon-auto-listing
codegraph callees run_product                  # ozon-product-uploader
codegraph callers score_and_write_product      # ecom-agent
codegraph callers finalize                     # 核对 AdmissionSignal 所属文件
```

图检索不能独自证明路径可达：Python 动态属性调用会漏边，Rust 未注册的源文件也会被索引。未安装外部依赖、未运行外部代码或线上操作，未验证成本参数时效、真实成功率及吞吐。以下“未证明”不等于项目完全没有该功能。

## 2. 四条外部调用链

### 2.1 select_product：在昂贵的详情请求前减少候选，但不能只看图片

- Python + Playwright 采集与插件数据、SQLite/Supabase 存储、Streamlit 工作台。[批任务](https://github.com/tanxu1993/select_product/blob/a74f18755429c52b973ed7fba43d33f499f32ac3/src/ozon_selection/services/ozon_candidate_pipeline.py#L286)按关键词设超时，写检查点与批次清单；`finalize_collected_products → evaluate_products → collector.evaluate` 把采集和评价分开。适合我们把分页失败限定在单页，而非重跑已成功的所有 SKU。
- [评价实现](https://github.com/tanxu1993/select_product/blob/a74f18755429c52b973ed7fba43d33f499f32ac3/src/ozon_selection/collectors/ozon/product_collector.py#L1584)先估可承受采购成本，重量缺失时用 300 g，还有硬红线和警告。这个数适合安排搜源顺序，不是确认采购价；不应用默认重量判定可入库。
- [实际图搜路径](https://github.com/tanxu1993/select_product/blob/a74f18755429c52b973ed7fba43d33f499f32ac3/src/ozon_selection/services/alibaba_image_search_pipeline.py#L146)先比较图片，再[选出最佳项](https://github.com/tanxu1993/select_product/blob/a74f18755429c52b973ed7fba43d33f499f32ac3/src/ozon_selection/services/alibaba_image_search_pipeline.py#L610)，之后才取详情。另一个 [AISelectorService](https://github.com/tanxu1993/select_product/blob/a74f18755429c52b973ed7fba43d33f499f32ac3/src/ozon_selection/services/ai_selector.py#L7) 的评分入口图上只追到[测试](https://github.com/tanxu1993/select_product/blob/a74f18755429c52b973ed7fba43d33f499f32ac3/tests/test_ai_selector.py#L10)，不能据命名认定整条选品由 AI 决策。
- **取舍**：保留多路召回，按型号、整机/配件、图片相似度排序，首轮查前三个不同供应商；首项 MOQ 不合格继续下探。以“详情请求数 / 找到有效对应关系的 SKU 数”和标注集召回率一起衡量，避免省请求却漏掉真货源。

### 2.2 ozon-helper：预览和提交共享构建器，费表可运营

- 浏览器插件、Vue 工作台、FastAPI 服务及共享 API 包分工，另有图片处理和 MCP 入口。以实际的 `apps/webui`、`packages/ozon_common`、`packages/ozon_api` 等目录为准。
- [预览](https://github.com/kennard520/ozon-helper/blob/bdb744106d8610ca187beabc4ea1afe3b724b78c/apps/webui/src/webui/services/_publish.py#L155)与[发布](https://github.com/kennard520/ozon-helper/blob/bdb744106d8610ca187beabc4ea1afe3b724b78c/apps/webui/src/webui/services/_publish.py#L300)都经过[构建器](https://github.com/kennard520/ozon-helper/blob/bdb744106d8610ca187beabc4ea1afe3b724b78c/apps/webui/src/webui/services/_publish.py#L79)，返回 item、错误、警告；另有[多店铺测试](https://github.com/kennard520/ozon-helper/blob/bdb744106d8610ca187beabc4ea1afe3b724b78c/apps/webui/tests/test_multistore.py#L103)。但一部分 blocking_errors 进入警告，技术错误单列，媒体处理也有后续步骤。共享构建器不等于所有风险都被阻断。
- 费表 [router](https://github.com/kennard520/ozon-helper/blob/bdb744106d8610ca187beabc4ea1afe3b724b78c/apps/webui/src/webui/routers/pricing.py#L66) 经动态对象调用[佣金表导入](https://github.com/kennard520/ozon-helper/blob/bdb744106d8610ca187beabc4ea1afe3b724b78c/apps/webui/src/webui/services/_pricing.py#L178)，后者图中零调用方，源码却能确认路由。另一方面，[弹窗重算](https://github.com/kennard520/ozon-helper/blob/bdb744106d8610ca187beabc4ea1afe3b724b78c/apps/webui/frontend/src/components/PricingDialog.vue#L294)调用[前端求价器](https://github.com/kennard520/ozon-helper/blob/bdb744106d8610ca187beabc4ea1afe3b724b78c/apps/webui/frontend/src/utils/pricing.js#L207)，含线路筛选与佣金档位。
- **取舍**：学习费表导入校验、不可用线路原因与同一构建入口。我们由后端返回逐项费用、拒绝码及版本；不把公式复制到 React，也不把缺少单件证据降为提示。

### 2.3 JLC：评分与完整度分离，核价后使旧预检失效

- Python 以阶段产物连接市场情报、定价和上传准备。[商品数据组装](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/market-intelligence/market_intelligence/storage.py#L289)调用 [FBS 评价](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/market-intelligence/market_intelligence/storage.py#L229)，再进[加权计算](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/market-intelligence/market_intelligence/scoring.py#L8)。包装适配、需求趋势、成本效率、买断率、搜索转化权重为 30/25/20/15/10。缺值不进入有效分母，同时报告加权覆盖率和缺项；全缺返回未知。**借算法表达，不替换我们的五维业务权重。**
- [定价包入口](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/pricing-engine/pricing_engine/service.py#L414)遍历 SKU → [_price_sku](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/pricing-engine/pricing_engine/service.py#L265) → [analyze_profit](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/pricing-engine/pricing_engine/profitability_checker.py#L8)。利润额和利润率有底线，物流占比偏高可警告。包级建议取最差结果，空包保守拒绝。[成本选择](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/pricing-engine/pricing_engine/service.py#L86)允许用区间高端估价，仍不能证明对应 SKU 可一件购买。
- [重新核价后重置预检](https://github.com/jlcglobal/jlc-global-ozon-auto-listing/blob/e173daf29e9df88d58af35aa8b80993293d967f5/pricing-engine/pricing_engine/service.py#L540)最值得借鉴：价格或证据变了，旧通过结果不能沿用。只聚合本次明确勾选的 SKU，未选变体不连坐；不能静默删掉不合格行后继续。阶段产物用数据库不可变记录表达，不照搬文件夹传状态。

### 2.4 ozon-product-uploader：模拟执行需要从入口到传输层隔离

- [upload.py](https://github.com/miaorrr8888-cloud/ozon-product-uploader/blob/a80d1fbdeebc80ced98745abd0e5a7306aa7ae4d/upload.py#L218)解析参数，dry-run 优先于 live，有翻译复核提示与中间产物；真实分支经 [run_upload](https://github.com/miaorrr8888-cloud/ozon-product-uploader/blob/a80d1fbdeebc80ced98745abd0e5a7306aa7ae4d/upload.py#L184) 到 [OzonPipeline.run_product](https://github.com/miaorrr8888-cloud/ozon-product-uploader/blob/a80d1fbdeebc80ced98745abd0e5a7306aa7ae4d/src/ozon/pipeline.py#L72)，图中可追到类目、属性、币种和错误解析。
- 但 [run_real.py](https://github.com/miaorrr8888-cloud/ozon-product-uploader/blob/a80d1fbdeebc80ced98745abd0e5a7306aa7ae4d/run_real.py#L156) 是另一入口，默认行为不同；[模拟实现](https://github.com/miaorrr8888-cloud/ozon-product-uploader/blob/a80d1fbdeebc80ced98745abd0e5a7306aa7ae4d/run_real.py#L80)使用模拟数据。不要拿一个入口的安全默认推断另一个入口，也不要拿模拟成功当成线上认可。
- **取舍**：预检装配真实本地草稿，输出脱敏差异，不注入任何写平台的客户端。单条、批量、重试均经过同一授权和版本检查；测试用拒绝一切外写的替身计数，禁止真实刊登验收。

## 3. 回到本仓库：调用图改变了哪些判断

### 3.1 “硬拦截改评分”目前不能作为全流程事实

1. [采集工作器](../../server/src/application/collection_orchestrator/worker_collect.rs#L718)在相应选品分支执行搜前检查，失败记拦截并跳过；[实际调用](../../server/src/application/collection_orchestrator/worker_collect.rs#L909)进[门禁引擎](../../server/crates/selection-core/src/gate/mod.rs#L150)，仍存在首个失败即返回。月销缺失与零销量还要检查更早的分支，单改门禁表无法改变全部行为。
2. [找源工作器](../../server/src/application/collection_orchestrator/worker_source.rs#L52) → [select_profitable_source_v2](../../server/src/application/sourcing_service/find_v2.rs#L67) → 候选复核与[搜后门禁](../../server/src/application/sourcing_service/find_v2.rs#L450)。无有效报价或货源不能凭评分通过。该路径中退取消率缺值有按零取值的分支，可能把未知当低风险。
3. [写库后评分](../../server/src/application/collection_orchestrator/worker_source.rs#L389)的三个调用点分属正常落库和两个捞回路径。被提前跳过的候选不会靠这一步重新参与排序。[五维评分](../../server/crates/selection-core/src/scoring/mod.rs#L75)已有估算维度标识，不等于对全部候选输出证据覆盖率。
4. [AdmissionSignal::finalize](../../server/src/application/collection_orchestrator/admission.rs#L46)图上七个调用点均在同文件测试；[模块入口](../../server/src/application/collection_orchestrator/mod.rs)未注册该文件，[策略注册](../../server/src/adapters/ozon_russia/policies.rs#L11)也不能靠新增 JSON 自动扩展。该草案存在利润覆盖 Block 的逻辑，蓝海分并非直接裁决条件。**不要直接接通草案**，应先拆开不可覆盖的履约事实和可调的市场偏好。

### 3.2 同一行 SKU 有多个价格消费者

| 节点 | 当前读写 | 风险 |
|---|---|---|
| [变体整理](../../server/src/application/listing_draft_service/variant_prices.rs#L74) | 保存 display_price_rub，跟卖状态 ok 时把最低跟卖价写进 price | price 已不是原始主价 |
| [核价目标](../../server/src/application/sourcing_service/variant_quote.rs#L169)与[报价统计](../../server/src/application/offer_stats.rs#L390) | blackPrice 缺失会回读 price，另算 competitive_price_rub | 同一跟卖价可能同时扮演两个输入 |
| [编辑器](../../frontend/src/views/ProductEditor.jsx#L259)与[草稿映射](../../server/src/application/listing_draft_service/draft_payload.rs#L224) | 前者取 competitive_price_rub，后者读 price | 两个字段不同就可能出现保存前后漂移 |
| [恢复按钮](../../frontend/src/components/selection/RestoreVariantPrices.tsx#L25)与[报价单元格](../../frontend/src/components/selection/VariantQuoteCells.tsx#L22) | 恢复 price；按跟卖价和采购价判断一致 | 主价更低时可能误报失效；运费变化也可能未识别 |

静态反例（非本轮实测）：主价 4094 ₽、有效最低跟卖价 6430 ₽，应按 4094 ₽ 评估。如果两字段按上述分支生成，恢复可能拿到 6430 ₽，收入基数高估 2336 ₽，并非等额净利润差。反过来，主价缺失时绝不能把同一份跟卖证据使用两次。

### 3.3 补采、成本及预检存在跨步骤信息损失

- [详情补采](../../server/src/application/pdp_field_service/collect.rs#L70)有 HTTP 结果与逐项补采的分支选择；[缺项判据](../../server/src/application/pdp_field_service/collect.rs#L292)未覆盖全部主价、宽高字段。[卖家补采](../../server/src/application/pdp_field_service/variant_offers.rs#L75)有数量上限。上限应是批大小，不应让第 21 项永久未知。请求失败不能解释成只有一个卖家。
- [变体找源](../../server/src/application/sourcing_service/variant_quote.rs#L67)在完整物流成本前按采购和境内运费比较，父商品面板和费率也会传入。若 A 比 B 便宜 ¥2 却贵 ¥6 国际运费，排序会反转。[采集脚本](../../server/shared/js/extract_detail.js#L1590)的运费下界信息需沿[货源转换](../../server/src/source_collector.rs#L178)保留，不能把“¥3 起”转成确定的 ¥3。
- [单件校验](../../server/src/application/sourcing_service/unit_quote.rs#L222)可追到商品预检、单条和批量商品路径；草稿还有[字段校验](../../server/src/application/listing_draft_service/validate.rs#L55)、[批次提交](../../server/src/application/listing_draft_service/submission_batch.rs#L122)和[发布前保护](../../server/src/application/pre_publish_guard.rs)。问题是校验范围和输入版本不统一，而不是完全没有防护。

## 4. 研究结论如何证伪

优先用同一批固定输入跑旧、新两个纯计算路径。若现有端到端测试证明某个入口已统一取值，则该项改为锁定契约的回归测试，不重复开发。若真实页面、费率或供货证据缺失，必须记录未知；不以仓库星数、图规模、README 或入库数量替代正确性。具体工单、样本和放量条件见[开发计划](../Ozon选品系统优化方案与开发计划.md)。
