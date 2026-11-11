# 统一列表页布局 / 视觉规范（上架草稿 · 采集箱 · 选品任务）

> 架构师：高见远 ｜ 目标：三页「页面外框 / 操作栏 / 筛选栏 / 表格容器」视觉骨架对齐
> 原则：**最小变更**——业务功能、字段、交互逻辑一律不动；只统一视觉骨架。
> 不改动：`.btn` / `.card` / `.badge` / `.row-actions` 等既有通用类。

---

## 1. 统一布局规范

### 1.1 统一后的 DOM 骨架（ASCII）

```
<div class="list-page {page-specific}">          ← 根容器：统一纵向节奏 gap:14px
  │
  ├─ <header class="page-header">                 ← 页头（上架草稿必有返回键；其余可选）
  │     ├─ ( <button class="btn ghost">返回</button> )   可选
  │     ├─ <h2 class="page-title">标题</h2>                可选（顶层 topbar 已显示标题）
  │     └─ <div class="page-header-actions"> 统计 / 主操作 </div>   (margin-left:auto)
  │
  ├─ <div class="page-toolbar | page-filter">      ← 筛选/操作栏（有筛选的页）
  │     ├─ <div class="filter-row">  …左：筛选控件… </div>      (flex:1 占左)
  │     ├─ <div class="rate-bar"> 汇率 </div>                [仅采集箱]
  │     └─ <div class="filter-actions"> …右：操作按钮… </div>  (flex-end)
  │
  ├─ <div class="kpi"> <div class="box">…</div>×3 </div>     [仅选品任务]
  │
  └─ <div class="card">
        ├─ <div class="empty"> 无数据 </div>                 [空态，直接置于 card 内]
        ├─ <div class="table-wrap">                          [三页统一表格滚动容器]
        │     <table class="collection-table"> … </table>
        └─ <div class="pagination"> … </div>                 [分页，采集箱已有]
```

### 1.2 三页落位映射

| 区块 | 上架草稿 (ListingDrafts) | 采集箱 (Collection) | 选品任务 (Tasks) |
|------|--------------------------|---------------------|------------------|
| 根容器 | `.listing-drafts-page list-page` | `.collection-page list-page` | `.tasks-page list-page`（裸 div→加类）|
| 页头 | `.drafts-header` →加 `page-header`（返回+标题）| 不单独加（依赖 topbar 标题）| 新增 `.page-header`（标题 + 新建任务 + crumb）|
| 筛选/操作栏 | `.drafts-toolbar` →加 `page-toolbar`（filter-row 左 + 批量提交包入 filter-actions 右）| `.collection-filter` →加 `page-filter` 别名（filter-row + rate-bar + filter-actions）| 无筛选；主操作放页头右侧 |
| KPI | — | — | `.kpi`（3 个 box，保留）|
| 卡片+表格 | `.card > .table-wrap > .collection-table`（已合规）| `.card > .table-wrap > .collection-table`（已合规）| `.card` 内裸 table → 包 `.table-wrap` + 加 `.collection-table` ⭐关键补齐 |
| 分页 | 无 | `.pagination`（已合规）| 无 |

### 1.3 需新增 / 对齐的 CSS 类清单（仅新增，不改既有类）

插入位置：`styles.css` 末尾「上架草稿覆盖规则」**之前**新增一个区块（不要插在 1664 行之后，避免影响覆盖规则顺序；新类特异性低，不会覆盖既有规则）。

```css
/* ============================================================
   统一列表页骨架 (List Page Unified Layout)
   仅新增类；不修改 .btn/.card/.badge/.row-actions 等既有类。
   ============================================================ */
/* 页面根容器：统一纵向节奏 */
.list-page { display: flex; flex-direction: column; gap: 14px; }

/* 页头：标题(左) + 操作/统计(右) */
.page-header { display: flex; align-items: center; gap: 12px; }
.page-header .page-title { margin: 0; font-size: 18px; font-weight: 700; line-height: 1.2; }
.page-header-actions { margin-left: auto; display: flex; align-items: center; gap: 10px; }

/* 工具栏：左筛选(.filter-row) + 右操作(.filter-actions) */
.page-toolbar { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; justify-content: space-between; }
.page-toolbar .filter-row { flex: 1 1 auto; }

/* 筛选卡片容器（与 .collection-filter 同款外观），用于需要"加框"的筛选区 */
.page-filter {
  background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius);
  padding: 14px 16px; box-shadow: var(--shadow-sm);
  display: flex; flex-direction: column; gap: 12px;
}
```

> 注：`.collection-filter` 现有规则与 `.page-filter` 完全相同，仅作为共享别名加在 Collection 根筛选 div 上，无视觉变化。
> `.listing-drafts-page > .card` / `.listing-drafts-page .table-wrap` 的透明覆盖（styles.css:1664-1676）**原样保留**，新类特异性 (0,0,1,0) 低于该覆盖 (0,0,2,0)，不会被误伤。

---

## 2. 文件清单（改什么）

| 文件 | 改动类型 | 具体改动 |
|------|----------|----------|
| `frontend/styles.css` | 新增 CSS 区块 | 新增 `.list-page` / `.page-header`(+`.page-title`,`.page-header-actions`) / `.page-toolbar` / `.page-filter` 共 5 组规则（见 1.3）。**不触碰** 1664-1676 覆盖规则、`.btn`/`.card`/`.badge`/`.row-actions`/`.collection-table`/`.table-wrap`。 |
| `frontend/src/views/ListingDrafts.jsx` | 类名对齐（纯布局） | ① 根 div 加 `list-page`；② `.drafts-header` 加 `page-header`，`<h2>` 加 `page-title`；③ `.drafts-toolbar` 加 `page-toolbar`；④ 把「批量提交」primary 按钮包进 `<div className="filter-actions">`。表格/字段/逻辑不动。 |
| `frontend/src/views/Collection.jsx` | 类名对齐（极小） | ① 根 div 加 `list-page`；② `.collection-filter` 加 `page-filter` 别名。表/分页/逻辑不动。（可选：是否加 `.page-header` 见风险项 R2） |
| `frontend/src/views/Tasks.jsx` | 结构补齐（关键） | ① 根 `<div>` 加 `tasks-page list-page`；② 旧 `.toolbar`（新建任务+grow+crumb）改为 `.page-header`：`<h2 className="page-title">选品任务</h2>` + `.page-header-actions`（crumb + 新建任务按钮）；③ `.kpi` 保留；④ **裸 `<table>` 包入 `<div className="table-wrap">` 并加 `className="collection-table"`**（thead/tbody/字段/逻辑全不动）。 |

---

## 3. 任务分解（有序 · 含依赖）

| Task | 名称 | 源文件 | 依赖 | 优先级 |
|------|------|--------|------|--------|
| **T1** | 定义共享 CSS 骨架类 | `styles.css` | 无 | P0 |
| **T2** | 上架草稿骨架对齐 | `ListingDrafts.jsx` | T1 | P1 |
| **T3** | 采集箱最小对齐 | `Collection.jsx` | T1 | P2 |
| **T4** | 选品任务补齐表格容器（关键）| `Tasks.jsx` | T1 | P0 |
| **T5** | 统一页头模式 + 视觉自测 | 三 jsx + `styles.css`(补丁) | T2,T3,T4 | P1 |

```mermaid
graph TD
  T1["T1 共享CSS骨架<br/>(styles.css)"]
  T2["T2 上架草稿对齐<br/>(ListingDrafts.jsx)"]
  T3["T3 采集箱最小对齐<br/>(Collection.jsx)"]
  T4["T4 选品任务补table-wrap<br/>(Tasks.jsx)"]
  T5["T5 统一页头+视觉自测<br/>(三jsx)"]
  T1 --> T2
  T1 --> T3
  T1 --> T4
  T2 --> T5
  T3 --> T5
  T4 --> T5
```

---

## 4. 共享约定（跨文件）

- **间距变量用法**：页面纵向节奏统一由 `.list-page { gap:14px }` 提供；筛选卡片内部 `gap:12px`、`padding:14px 16px`；卡片 `.card` 默认 `padding:20px`。禁止在各页硬编码 `margin-bottom` 制造节奏，统一交给 `.list-page` 的 gap。
- **筛选栏按钮排布**：`.filter-row`（左，可 `flex:1` 占满）放筛选控件；`.filter-actions`（右，`justify-content:flex-end; gap:8px`）放操作按钮；移动端 `.filter-row` 自动 `flex-direction:column` 竖排（已有媒体查询）。
- **卡片 padding**：`.card` 统一 20px；表格容器 `.table-wrap` 直接被 20px padding 包裹铺满，不在 table-wrap 外再夹边距。
- **表格容器高度 / 滚动**：三页统一由 `.table-wrap` 提供 `max-height: calc(100vh - 260px); overflow:auto; background:var(--surface); backdrop-filter:none; box-shadow:none`，保证 sticky 表头 + 横向滚动 + 纯净背景（固定列阴影干净显示）。滚动条 `scrollbar-width:thin`。
- **配色 / 字体**：沿用 token（`--surface`/`--border`/`--text-*`/`--primary`/`--danger`/`--radius-sm`）；按钮、徽章、操作列沿用既有类，**不重定义**。
- **操作列位置**：统一位于表末；`.collection-table .row-actions` 自动 `flex-wrap:wrap; justify-content:center`（配合固定列 160px 两列排布）。

---

## 5. 待确认 / 风险点

- **R1（中·Tasks 表格补齐的视觉副作用）**：Tasks 裸 table 套 `.table-wrap > .collection-table` 后：
  - `.collection-table` 设 `width:max-content; min-width:100%` → 6 列会铺满卡片宽度（原为内容自适应）；
  - `.collection-table .row-actions` 规则会使其**居中且可换行**（原 Tasks 为左对齐不换行）；
  - `td` padding 由 `10px 12px` 变 `10px 8px`（更紧凑，与其余两页一致）。
  - **建议**：以上属"与其余页对齐"的预期效果，可接受；若坚持保留 Tasks 操作列左对齐，可在 `styles.css` 加 `.tasks-page .collection-table .row-actions { justify-content:flex-start; }` 一行补丁（T5 内处理）。
- **R2（确认·Collection 是否加页头）**：顶层 `topbar`（`App.jsx:122`）已按 nav label 显示「采集箱」标题。本方案默认**不给 Collection 加独立 `.page-header`**（避免与 topbar 重复），仅加 `list-page` 类。若要求三页形式完全一致，可补一个轻量 `.page-header`（仅放可选统计，不放标题）。需用户确认采用哪种。
- **R3（确认·上架草稿筛选栏是否加框）**：当前上架草稿筛选为无框行（`.page-toolbar`）。采集箱筛选为有框卡片（`.page-filter`）。默认保持上架草稿无框（最小变更）；若要求两页筛选外观也完全一致，可把 `.drafts-toolbar` 改用 `.page-filter`（加框）。需用户确认。
- **R4（低·覆盖规则安全）**：新增 `.list-page` 等类特异性 (0,0,1,0)，**不会**覆盖 `styles.css:1664` 的 `.listing-drafts-page > .card`(0,0,2,0) 透明规则；Tasks 新增 `.tasks-page .card` 为默认有框卡片（符合预期）。⚠ 切勿新增 `.list-page > .card { background:transparent }` 之类规则，否则会误伤 Tasks/Collection 卡片。
- **R5（低·Tasks 状态徽章组件差异）**：Tasks 用 `<Badge status>` 组件，另两页用 `<span className="badge …">`。本次**不统一**徽章实现（超出"最小变更/视觉骨架"范围）；如后续要统一状态徽章，单列任务。
- **R6（低·sticky 表头依赖滚动容器）**：`.collection-table th{position:sticky;top:0}` 依赖 `.table-wrap` 为滚动祖先。Tasks 套上 `.table-wrap` 后即具备；Tasks 无分页、任务多时会自然滚动，KPI 占用高度后 `.table-wrap` 的 `calc(100vh-260px)` 仍留足空间。
