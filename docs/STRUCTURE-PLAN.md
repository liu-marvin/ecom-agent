# 结构诊断与重构方案（STRUCTURE-PLAN）

> 诊断视角：`a-philosophy-of-software-design`（主）、`clean-architecture`、`refactoring`、`working-effectively-with-legacy-code`
> 诊断对象：整个仓库 `/Users/marvin/Documents/ozon/ai-product-tool`
> 日期：2026-10-31

---

## 0. 一句话结论

应用代码架构**基本健康**（Rust 后端已经是 Clean Architecture），你感受到的"混乱"主要来自**仓库级卫生**和**少量内部落地不一致**，而不是模块设计本身。

**不要重写模块。** 该做的不是重设计，而是：收拾仓库根目录、删重复数据与构建产物、统一适配器实现的物理落点。

---

## 1. 现状快照

```
ai-product-tool/
├── frontend/        Vite/React（src 按 views/components 平铺，规模小、可接受）
├── server/          Rust 后端（ai_tool_core lib + ai-tool-server bin）
├── src-tauri/       Tauri 桌面壳（resources 内嵌 frontend / maozi-plugin / ai-tool-server）
├── design-system/   大量 speculative 概念板（cyberpunk/aurora/holographic）—— 非产品代码
├── docs/            40+ 架构/分析/QA 文档（已很丰富）
├── scripts/         30+ 临时调试脚本（py/js/rs 混装，无分组）
├── data/           app.db + logistics.json —— 陈旧副本
├── deliverables/    对外交付报告
├── archived/       旧 electron-app / 旧组件
├── skills/         空
├── mauzi-plugin-3.0.9/  根级插件副本（src-tauri/resources 已内嵌）
├── $DB / 300000    误建空目录
├── reveiws.html / test_1688_extract.html / 1688_extracted_data.json / ozon-product-editor*. / app-icon / logo.png / skills-lock.json  散落根级
└── .agents .claude .codebuddy .trae .workbuddy .playwright-cli .idea .worktrees   共 8 个工具/IDE 配置目录
```

### server 内部结构（关键：其实很规整）

```
server/src/
├── adapter_port/    端口 + 适配器（ozon_port / image_host_port / exchange_port / ai_port + adapters/）
├── collector_port/  采集端口 + 适配器（factory / adapters: electron_collector, extension_collector）
├── persistence/     repositories/（listing_draft / source / task / shop / category_mapping / enrichment ...）
├── application/     用例服务（sourcing / pricing / config / collection_orchestrator / pdp_field ...）
├── domain/          领域实体
├── ai/              provider / capability / prompt（AI 抽象）
├── api/             axum handlers / middleware（HTTP 适配器）
├── collectors.rs         2253 行  ← 顶层扁平模块
├── source_collector.rs   946 行
├── pdd_source_collector.rs 1072 行
├── ozon.rs              1127 行
├── electron_driver.rs   1211 行
├── electron_collector.rs / electron_source_collector.rs
├── db.rs 1339 / rule_engine.rs 1005 / lib.rs 967 / config.rs / logistics.rs / tariff.rs / profit.rs / exchange.rs
└── bin/              verify_maozi_login / verify_source_collector
```

`lib.rs` 里 `pub mod` 同时声明了**结构化模块**（`collector_port`/`adapter_port`/`persistence`/`application`/`domain`/`api`）和**顶层扁平模块**（`collectors`/`source_collector`/`pdd_source_collector`/`ozon`/`electron_*`）。

---

## 2. 问题清单（按严重度）

### P0 — 高认知负荷 / 真混乱

1. **仓库根混杂**：源码（frontend/server/src-tauri）与 设计探索、脚本、数据、交付、归档、杂项文件 `$DB`/`300000` 平铺在一起。读者无法一眼区分"源码 / 生成物 / 探索 / 工具 / 垃圾"。
2. **适配器实现落点不一致**：`collector_port` 的部分 impl 在 `collector_port/adapters/`（electron_collector、extension_collector），另一部分却是顶层扁平模块（`collectors.rs` / `source_collector.rs` / `pdd_source_collector.rs` / `ozon.rs`）。同一概念两处落地。
   - 证据：`collector_port/adapters/mod.rs` 注释明确写"端口 impl 集中在既有适配器模块（`collectors.rs` / `source_collector.rs` / …）"——说明扁平模块是**有意的 impl 落地**，但物理位置与端口定义割裂，读者找不到 impl。
3. **重复数据目录**：根 `data/` 是 `server/data/` 的**陈旧副本**（app.db 81KB vs 5.7MB；logistics.json 6.9KB vs 157KB）。两个真相源，隐藏依赖。

### P1 — 该收拾但非阻塞

4. **构建产物 / 临时文件在源码树**：`frontend/dist-qa2`（**未被 .gitignore 覆盖**，会被提交）、`frontend/*.timestamp*.mjs`（vite 临时）、`src-tauri/target_bak`、`server/data/config.json.corrupt_bak`。
5. **根 `package.json` 与实现不符**：写的是 `electron`、main `extract_values.js`，实际是 Tauri 应用（真实构建是 `build.sh`）。误导新人。
6. **杂项/拼写文件散落根级**：`reveiws.html`（拼写）、`test_1688_extract.html`、`1688_extracted_data.json`、`ozon-product-editor.html`、`ozon-product-editor-design-spec.md`、`app-icon-1024.png`、`logo.png`、`skills-lock.json`、`maozi-plugin-3.0.9/`。
7. **设计探索 clutter**：`design-system/` 大量 speculative 概念板（cyberpunk/aurora/holographic），不是产品代码。
8. **工具配置 sprawl**：8 个配置目录。其中 `.workbuddy` / `.codebuddy` 在用；`.claude` / `.agents` / `.trae` / `.idea` / `.playwright-cli` / `.worktrees` 多为尝鲜遗留。

### P2 — 需核查，勿盲动

9. **超大模块**：`collectors.rs` 2253 / `db.rs` 1339 / `electron_driver.rs` 1211 / `ozon.rs` 1127 / `pdd_source_collector.rs` 1072 / `rule_engine.rs` 1005 / `lib.rs` 967。
   - 大 ≠ 坏。按 APhSD 判断是"深模块"（接口小、隐藏复杂度）还是"浅模块"（接口大、堆细节）。**不要按行数拆。**
10. **electron_* 在 Tauri 应用里仍被引用**（`electron_driver.rs` 有 10 处外部引用）。运行时是否可达需确认，**勿盲删**。
11. **scripts/ 平铺杂物抽屉**：30+ 临时脚本，未按用途分组；部分功能应已被 server 模块取代。

---

## 3. 设计原则（为什么这样组织）

- **首要指标是降低认知负荷**：合并/拆分看"总复杂度"，不看文件大小、运行时顺序或习惯。
- **深模块 > 浅模块**：小而语义化的接口隐藏真实复杂度；拒绝透传服务、薄封装、小碎片——它们只加名字不加价值。
- **依赖向内**（Clean Architecture）：业务规则（application/domain）不依赖框架/UI/DB/网络；端口由内层拥有，外层实现。
- **信息隐藏**：易变决策（存储形态、协议、文件格式、代理开关）藏在拥有知识的模块内。
- **结构揭示意图**：按用例/能力组织，而非按技术桶（"services" / "utils" / "common"）。

---

## 4. 目标结构（两档）

### 档 A：最小改动（推荐先做）
保持 `frontend/` `server/` `src-tauri/` 在根不动，**只把非源码移入明确桶**：

```
ai-product-tool/
├── frontend/  server/  src-tauri/        # 保持
├── tooling/       ← scripts/ 按用途分组
├── design/        ← design-system/
├── docs/          # 保持
├── deliveries/    ← deliverables/
├── archive/       ← archived/ + 删除 target_bak / electron 遗留
├── README.md      # 补：构建/运行 + 目录导览
└── package.json   # 修订为 Tauri 描述
```

### 档 B：彻底归置（可选，需改构建链）
把三个应用收进 `apps/`：`apps/web`(原 frontend) / `apps/server`(原 server) / `apps/desktop`(原 src-tauri)；删除根 `data/`，单一真相源 = `apps/server/data/`。
> 档 B 动构建脚本，收益有限、风险更高，除非你后续要加更多子应用，否则**档 A 足够**。

---

## 5. server 内部微调（低风险、先验证后动）

1. **统一适配器落点**：把 `collectors.rs` / `source_collector.rs` / `pdd_source_collector.rs` / `ozon.rs` 的 impl 明确归属到 `collector_port/adapters/` 与 `adapter_port/adapters/`，消除"一处端口、两处实现"。移动前先 `grep` 全部引用。
2. **核查 ozon 双份**：顶层 `ozon.rs` 与 `adapter_port/adapters/ozon_api.rs` 是否重叠，避免两份 Ozon 客户端。
3. **electron_* 可达性核查**：加启动日志/配置开关确认运行时是否真的走到；确认后归档或删除。
4. **超大模块看内聚**：仅当某模块是"浅模块"才下沉复杂度，否则保留。

---

## 6. 分步路线（增量、行为保持）

| 步骤 | 动作 | 护栏 |
|---|---|---|
| 0 | 补 `.gitignore`：`dist-qa2/`、`*.timestamp*.mjs`、`target_bak/`、`/data/`、`*.corrupt_bak` | — |
| 1 | 删根 `data/`（陈旧副本），确认路径引用指向 `server/data/` | grep `data/` 引用 |
| 2 | 清构建产物/临时：`dist-qa2`、vite timestamp mjs、`src-tauri/target_bak`、`config.json.corrupt_bak` | 保留 `server/target`(已忽略) |
| 3 | 根杂项归位/改名/删除：`$DB`/`300000`、改 `reveiws.html`→`reviews.html`、图标进 `src-tauri/resources`、ozon-product-editor* 进 `design/` 或 `archive/` | — |
| 4 | `scripts/`→`tooling/`，按 `ozon/ extraction/ logistics/ diagnostics/` 分组；删已被 server 取代的脚本 | — |
| 5 | `design-system/`→`design/`；确认非产品代码后归档 speculative boards | — |
| 6 | 工具配置收敛：保留 `.workbuddy`/`.codebuddy`；其余确认无用后移除 | 不碰在用配置 |
| 7 | 修订根 `package.json` + 写 `README.md` 目录导览 | — |
| 8 | server 微调（第 5 节）：先特征测试/启动日志确认可达，再统一落点、核查 ozon 双份、归档 electron_* | 编译通过 + `tests/*_api_surface.rs` 全绿 |

---

## 7. 风险与验证

- **每步先 grep 依赖**，避免断引用；小步提交，先开分支/`git stash`。
- 回归护栏：`server/tests/*_api_surface.rs`、`frontend/e2e/qa-regression.mjs` 必须保持全绿。
- 用 `refactoring` 落地移动；动 electron_* 等疑似遗留时改用 `working-effectively-with-legacy-code` 先补可达性证据再删。
- **不全局常驻代码规则**（前次已定）；按需触发即可。

## 8. 明确不做的事

- ❌ 不重写 server 的 ports/adapters —— 那是优点，不是问题。
- ❌ 不按文件大小拆模块。
- ❌ 不盲删 `electron_*`（仍被引用）。
- ❌ 不改业务行为，只改组织。

---

## 9. 用哪个 skill（回顾）

- 收拾仓库 / 决定合并拆分 → **`a-philosophy-of-software-design`**
- 定分层与依赖方向 → **`clean-architecture`**
- 落地移动/重命名 → **`refactoring`**
- 动疑似遗留代码 → **`working-effectively-with-legacy-code`**
