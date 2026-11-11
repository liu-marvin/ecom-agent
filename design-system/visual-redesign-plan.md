# AI 选品台 — 前端视觉设计优化方案

> 基于 `ui-ux-pro-max` 设计智能生成，结合当前代码实际梳理。
> **原则：仅做视觉与交互体验优化，不改动任何业务逻辑、API 调用、状态流转。**

---

## 一、设计目标与现状诊断

### 1.1 产品定位
- **类型**：跨境电商（Ozon）SaaS 后台 / 数据密集型工作台
- **用户**：跨境卖家、运营人员，长时间高频操作
- **核心页面**：选品任务、采集箱、上架草稿、商品编辑、物流配置、店铺配置、系统配置、AI/OSS 配置

### 1.2 当前视觉痛点

| 维度 | 现状 | 问题 |
|------|------|------|
| **图标** | 导航、按钮大量使用 emoji（🎯 📦 📝 🚚 🛒 ⚙️ 🔐 ☰ 🌙） | 平台渲染不一致、无法随主题变色、专业感弱 |
| **色彩** | 已有 CSS 变量，但部分页面（AppConfig、Logistics）与 ProductEditor 的 Ozon 蓝风格割裂 | 品牌色不统一，深色模式部分 token 饱和度过高 |
| **字体** | 纯系统字体，无数字等宽/tabular 处理 | 价格列对齐不够稳，大表格易读性一般 |
| **组件** | 卡片、按钮、输入框样式基础可用，但缺乏统一的 focus/hover/loading/empty 状态 | 操作反馈弱，键盘可达性不足 |
| **表格** | 列多、信息密，固定列阴影生硬，行操作按钮堆砌 | 视觉噪音大，关键数据不突出 |
| **动效** | 已有淡入和过渡，但缺少骨架屏、加载状态、减少动效适配 | 长加载时感知差 |

### 1.3 优化后预期
- **专业感**：统一图标、色彩、圆角、阴影，形成「Ozon 工作后台」视觉语言
- **可读性**：数据表格更清晰，价格/利润/状态一目了然
- **操作感**：按钮/输入/链接有明确 hover/focus/active 反馈
- **无障碍**：对比度 ≥ 4.5:1、可见焦点环、`prefers-reduced-motion` 适配
- **不破坏功能**：所有 JSX 事件处理、API 调用、路由跳转保持原样

---

## 二、设计方向与关键词

- **风格关键词**：专业、清晰、可信、数据密集、轻量 Ozon 蓝
- **主色调**：以现有 `#2f6df6` 为锚点，向更现代的 `#2563EB` 校准，保持蓝色信任感
- **辅助色**：成功绿、警示橙、危险红、中性灰阶严格按语义使用
- **密度**：高密度（dashboard 8/10），保留当前紧凑表格；通过留白和层级让密集信息可扫描
- **圆角**：大卡片 14px、按钮/输入 10px、小标签 999px
- **阴影**：克制、分层，仅在卡片/浮层/ sticky 头部使用

---

## 三、设计 Token（色彩 / 字体 / 间距 / 阴影）

### 3.1 色彩系统

沿用现有 CSS 变量名，调整值以提升一致性与对比度：

```css
:root {
  /* 背景与表面 */
  --bg: #f3f4f6;                 /* 页面底色，比当前稍冷 */
  --surface: #ffffff;            /* 卡片、弹窗、侧边栏 */
  --surface-2: #f8fafc;          /* 表格表头、输入框底色、hover 背景 */
  --surface-3: #f1f5f9;          /* 新增：二级背景、标签、折叠面板 */

  /* 边框与分隔 */
  --border: #e2e8f0;             /* 主边框 */
  --border-strong: #cbd5e1;      /* 新增：聚焦前输入框、强分隔 */
  --divider: #f1f5f9;            /* 新增：表格行分隔、卡片内分组 */

  /* 文字 */
  --text: #0f172a;               /* 主文字，加深提高对比 */
  --text-2: #475569;             /* 次要文字 */
  --text-3: #94a3b8;             /* 占位、禁用、提示 */

  /* 主色（Ozon 蓝） */
  --primary: #2563eb;            /* 主按钮、链接、激活态 */
  --primary-weak: #eff6ff;       /* hover 背景、轻提示背景 */
  --primary-strong: #1d4ed8;     /* 新增：按下、深色 hover */

  /* 强调色（紫）仅用于特殊高亮，降低使用面 */
  --accent: #7c5cff;
  --accent-weak: #f3e8ff;

  /* 语义色 */
  --success: #16a34a;
  --success-weak: #dcfce7;
  --warning: #d97706;
  --warning-weak: #fef3c7;
  --danger: #dc2626;
  --danger-weak: #fee2e2;

  /* 阴影 */
  --shadow-sm: 0 1px 2px 0 rgb(15 23 42 / 0.04), 0 1px 3px 0 rgb(15 23 42 / 0.04);
  --shadow-md: 0 4px 6px -1px rgb(15 23 42 / 0.05), 0 2px 4px -2px rgb(15 23 42 / 0.05);
  --shadow-lg: 0 10px 15px -3px rgb(15 23 42 / 0.08), 0 4px 6px -4px rgb(15 23 42 / 0.08);
  --shadow-xl: 0 20px 25px -5px rgb(15 23 42 / 0.12), 0 8px 10px -6px rgb(15 23 42 / 0.12);

  /* 圆角 */
  --radius: 14px;
  --radius-sm: 10px;
  --radius-xs: 8px;

  /* 间距基数 */
  --space: 8px;
}
```

**深色模式 `data-theme="dark"`：**

```css
[data-theme="dark"] {
  --bg: #0b0f19;
  --surface: #111827;
  --surface-2: #1e293b;
  --surface-3: #334155;
  --border: #334155;
  --border-strong: #475569;
  --divider: #1e293b;

  --text: #f8fafc;
  --text-2: #cbd5e1;
  --text-3: #64748b;

  --primary: #3b82f6;
  --primary-weak: #1e3a8a;
  --primary-strong: #60a5fa;

  --success: #22c55e;
  --success-weak: #14532d;
  --warning: #f59e0b;
  --warning-weak: #78350f;
  --danger: #f87171;
  --danger-weak: #7f1d1d;

  --shadow-sm: 0 1px 2px 0 rgb(0 0 0 / 0.25);
  --shadow-md: 0 4px 6px -1px rgb(0 0 0 / 0.35);
  --shadow-lg: 0 10px 15px -3px rgb(0 0 0 / 0.45);
  --shadow-xl: 0 20px 25px -5px rgb(0 0 0 / 0.55);
}
```

**对比度说明：**
- `--text: #0f172a` 在 `--surface: #ffffff` 上 ≈ 15.5:1（远高于 4.5:1）
- `--text-2: #475569` 在 `--surface: #ffffff` 上 ≈ 7.5:1（满足 AA）
- `--primary: #2563eb` 在 `--surface: #ffffff` 上 ≈ 5.9:1（满足 AA）

### 3.2 字体系统

保留中文字体回退，新增西文/数字优先字体，提升数据列对齐：

```css
body {
  font-family:
    "Inter",
    -apple-system, BlinkMacSystemFont, "Segoe UI",
    "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei",
    sans-serif;
  font-size: 14px;
  line-height: 1.5;
}

/* 价格、ID、数字列使用 tabular-nums */
.tabular { font-variant-numeric: tabular-nums; }
```

- `Inter` 通过 Google Fonts CDN 引入（仅 400/500/600/700 4 个字重），中文字符回退到系统字体
- 保留等宽代码块样式不变

### 3.3 字号层级

| Token | Size | Weight | 用途 |
|-------|------|--------|------|
| `--text-xs` | 12px | 500 | 辅助文字、徽章、表头 |
| `--text-sm` | 13px | 500 | 按钮、标签、卡片标题 |
| `--text-base` | 14px | 400 | 正文、表格内容 |
| `--text-md` | 15px | 600 | 小标题、导航项 |
| `--text-lg` | 17px | 700 | 页面标题（topbar h1） |
| `--text-xl` | 22px | 800 | 配置页大标题、商品编辑 hero |

---

## 四、全局组件设计规范

### 4.1 按钮 Button

```css
.btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 9px 15px;
  border-radius: var(--radius-sm);
  font-size: 13px;
  font-weight: 600;
  line-height: 1;
  border: 1px solid transparent;
  background: var(--surface);
  color: var(--text);
  border-color: var(--border-strong);
  transition: all 150ms ease;
  cursor: pointer;
  min-height: 36px; /* 触摸/点击目标 */
}

.btn:hover {
  background: var(--surface-2);
  border-color: var(--primary);
  color: var(--primary);
}

.btn:active { transform: translateY(1px); }
.btn:focus-visible { outline: none; box-shadow: 0 0 0 3px var(--primary-weak); }
.btn:disabled { opacity: 0.5; cursor: not-allowed; transform: none; }

/* 主按钮 */
.btn.primary {
  background: var(--primary);
  color: #fff;
  border-color: var(--primary);
  box-shadow: 0 1px 2px rgb(37 99 235 / 0.2);
}
.btn.primary:hover { background: var(--primary-strong); border-color: var(--primary-strong); }

/* 幽灵按钮 */
.btn.ghost { background: transparent; border-color: transparent; }
.btn.ghost:hover { background: var(--surface-2); }

/* 危险按钮 */
.btn.danger { color: var(--danger); background: var(--danger-weak); border-color: color-mix(in srgb, var(--danger) 20%, transparent); }
.btn.danger:hover { background: var(--danger); color: #fff; }

/* 尺寸 */
.btn.sm { padding: 6px 10px; font-size: 12px; min-height: 28px; }
.btn.xs { padding: 4px 8px; font-size: 11px; min-height: 24px; }
.btn.icon { padding: 8px; min-height: 36px; min-width: 36px; }
```

### 4.2 输入框 Input / Select / Textarea

```css
input, select, textarea {
  background: var(--surface);
  border: 1px solid var(--border-strong);
  color: var(--text);
  border-radius: var(--radius-sm);
  padding: 9px 12px;
  font-size: 14px;
  width: 100%;
  transition: border-color 150ms, box-shadow 150ms, background 150ms;
  min-height: 38px;
}

input:hover, select:hover, textarea:hover { border-color: var(--border); }
input:focus, select:focus, textarea:focus {
  outline: none;
  border-color: var(--primary);
  box-shadow: 0 0 0 3px var(--primary-weak);
  background: var(--surface);
}

input::placeholder, textarea::placeholder { color: var(--text-3); }
input:disabled, select:disabled, textarea:disabled { opacity: 0.55; background: var(--surface-2); cursor: not-allowed; }
```

### 4.3 卡片 Card

```css
.card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius);
  box-shadow: var(--shadow-sm);
  padding: 20px;
}
.card + .card { margin-top: 16px; }
```

### 4.4 表格 Table

```css
table { width: 100%; border-collapse: separate; border-spacing: 0; font-size: 13px; }
th, td { padding: 10px 12px; text-align: left; border-bottom: 1px solid var(--divider); white-space: nowrap; }
th {
  font-size: 12px; font-weight: 600; color: var(--text-2);
  background: var(--surface-2);
  position: sticky; top: 0; z-index: 1;
}
tbody tr { transition: background 120ms ease; }
tbody tr:hover { background: var(--surface-2); }
tbody tr:last-child td { border-bottom: none; }
```

### 4.5 徽章 Badge

```css
.badge {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 10px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  line-height: 1.4;
}
```

状态色映射保持现有语义名：`idle / running / done / stopped / pending / listed / archived`，值按新 token 更新。

### 4.6 导航 Navigation

侧边栏：

```css
.nav-item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 10px 12px;
  border-radius: var(--radius-sm);
  color: var(--text-2);
  font-weight: 500;
  border: none;
  background: transparent;
  width: 100%;
  text-align: left;
  transition: all 150ms ease;
  min-height: 40px;
}
.nav-item:hover { background: var(--surface-2); color: var(--text); }
.nav-item.active { background: var(--primary-weak); color: var(--primary); font-weight: 600; }
```

### 4.7 弹窗 Modal / Drawer

```css
.modal-mask { background: rgba(2, 6, 23, 0.55); backdrop-filter: blur(4px); }
.modal { background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius); box-shadow: var(--shadow-xl); }
.drawer { background: var(--surface); border-left: 1px solid var(--border); box-shadow: var(--shadow-lg); }
```

---

## 五、页面级优化计划

### 5.1 全局布局（App.jsx / styles.css）

| 区域 | 优化项 |
|------|--------|
| **侧边栏 Logo** | 保留「选」字 + 渐变，微调渐变从 `#2563EB → #7C5CFF`，与主色一致 |
| **导航项** | 用 SVG 图标替换 emoji；active 态加 3px 左侧指示条（不破坏布局） |
| **顶部栏** | 加 subtle 底部 border，标题字号 17px / 700，暗色模式保持清晰 |
| **主题切换按钮** | emoji 替换为 SVG 太阳/月亮图标 |
| **移动端菜单按钮** | 汉堡图标改为 SVG |
| **页面切换** | 保留淡入动画，增加 `prefers-reduced-motion` 关闭 |

### 5.2 采集箱 Collection

| 区域 | 优化项 |
|------|--------|
| **筛选栏** | 统一输入框/选择框圆角与高度；按钮分组更紧凑；汇率条用小型 info badge 样式 |
| **操作按钮栏** | 主操作（手动上架、生成草稿）用 `.primary`；清空数据用 `.danger`；导出用 `.ghost` |
| **表格** | 表头加 subtle 下划线；固定列阴影改用 `box-shadow: 2px 0 8px rgba(15,23,42,0.04)`；行操作按钮在 hover 行时才完全展开或改为下拉菜单（保持所有操作可点） |
| **价格列** | 统一 `font-variant-numeric: tabular-nums`；我的定价加粗 + 主色 |
| **状态徽章** | 保持映射，颜色按新 token |
| **评分** | 星号改为 SVG 星星（当前是文字 ★），颜色 `#f59e0b` |
| **空状态** | 保留文案，增加一个简洁插画占位（CSS 渐变图形或 SVG） |
| **分页** | 当前页按钮更突出，翻页按钮禁用态更清晰 |
| **详情弹窗** | 统一卡片背景、标题、Kv 网格；区块标题加左侧色条 |

### 5.3 上架草稿 ListingDrafts

| 区域 | 优化项 |
|------|--------|
| **头部** | 「返回采集箱」用带左箭头的 secondary 按钮；标题与操作分明 |
| **工具栏** | 筛选左对齐，批量提交右对齐且 primary |
| **表格** | 与采集箱统一；错误信息列过长时显示省略号 + tooltip |
| **行操作** | 编辑/提交/重试/删除按语义色区分 |

### 5.4 商品编辑 ProductEditor

该页本身已有较完整的设计语言，本次只进行「对齐式微调」：

| 区域 | 优化项 |
|------|--------|
| **局部 token** | 将 `ProductEditor.css` 中 hardcoded 的 `#2563EB` / `#1E40AF` 等映射到全局 `--primary`，使深色模式自动适配 |
| **图标** | 折叠箭头、返回箭头、加号等 emoji/符号改为 SVG |
| **AI 面板** | 勾选标记、关闭按钮使用 SVG |
| **右侧 rail** | 保持 sticky，统一卡片样式与全局卡片一致 |
| **进度环** | 颜色随全局 primary |

### 5.5 物流配置 LogisticsConfig

| 区域 | 优化项 |
|------|--------|
| **物流商卡片** | 统一 `.card`；名称输入框用标准输入样式 |
| **表格内输入** | 聚焦时高亮，hover 行背景变化 |
| **公式说明卡片** | 用 info 色左边条提示 |
| **运费试算** | 字段分组更清晰，结果用 KPI 卡片展示 |

### 5.6 店铺配置 Shops

| 区域 | 优化项 |
|------|--------|
| **表格** | 与全局表格一致 |
| **密钥显示** | 已配置/未配置用 badge 替代文字 ✓/— |
| **弹窗表单** | 标签、输入框、提示文字统一间距 |

### 5.7 系统配置 Settings / AI/OSS 配置 AppConfig

| 区域 | 优化项 |
|------|--------|
| **图标** | `AppConfig.jsx` 中 emoji（🤖 🖼️ ☁️ ℹ️）替换为 SVG |
| **Settings.jsx 已有 SVG 图标** | 保持，统一尺寸与描边粗细（1.5px stroke） |
| **卡片 hover** | 轻微上浮 + 阴影，已有效果保留并统一 |
| **状态点** | 颜色改为语义 token |
| **底部操作栏** | 保持 sticky，颜色与 token 对齐 |

---

## 六、图标系统方案

为了避免引入额外依赖，使用 **内联 SVG Icon 组件**。

新增 `src/components/Icon.jsx`：

```jsx
export const icons = {
  tasks: 'M...',       // 目标/任务
  collection: 'M...',  // 盒子
  drafts: 'M...',      // 文件编辑
  logistics: 'M...',   // 卡车
  shops: 'M...',       // 店铺
  settings: 'M...',    // 齿轮
  appConfig: 'M...',   // 钥匙/盾牌
  menu: 'M...',        // 汉堡
  moon: 'M...',        // 暗色
  sun: 'M...',         // 亮色
  search: 'M...',
  filter: 'M...',
  plus: 'M...',
  edit: 'M...',
  trash: 'M...',
  check: 'M...',
  x: 'M...',
  arrowLeft: 'M...',
  external: 'M...',
  star: 'M...',
  // ... 按需补充
};

export default function Icon({ name, size = 18, className = '' }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
      aria-hidden="true"
    >
      <path d={icons[name]} />
    </svg>
  );
}
```

- 所有图标统一 1.75px 描边、24×24 viewBox、currentColor 随文字变色
- 导航图标尺寸 18px，按钮内图标 16px

---

## 七、交互动效规范

### 7.1 时长与缓动

| 场景 | 时长 | 缓动 |
|------|------|------|
| hover 背景/边框 | 150ms | ease |
| 按钮按下 | 120ms | ease-out |
| 弹窗/抽屉进入 | 200-250ms | cubic-bezier(0.16, 1, 0.3, 1) |
| 页面淡入 | 200ms | ease |
| Toast | 250ms | ease |
| 进度条 | 400ms | ease-out |

### 7.2 加载与空状态

- 表格首屏加载：保留「加载中…」文字，可加一个尺寸 24px 的 spinner
- 按钮异步操作：disabled + spinner（保留现有逻辑）
- 长列表滚动：暂不引入虚拟化（功能不动），仅优化行 hover 与骨架感

### 7.3 减少动效

```css
@media (prefers-reduced-motion: reduce) {
  *, *::before, *::after {
    animation-duration: 0.01ms !important;
    transition-duration: 0.01ms !important;
  }
}
```

---

## 八、无障碍与响应式

### 8.1 无障碍

- 所有 `<button>` 保持可聚焦；新增 `:focus-visible` 环
- 图标按钮若纯图标，补 `aria-label`
- 表格排序表头保留可点击与光标提示
- 弹窗关闭按钮保持可见

### 8.2 响应式

- 保持现有断点：1100px / 900px / 768px / 520px
- 移动端侧边栏、卡片、表单列数保持现有行为
- 高密度表格在移动端仍切换为卡片视图

---

## 九、实施范围与文件清单

**仅修改样式与图标，不修改业务逻辑。**

| 文件 | 修改内容 |
|------|----------|
| `frontend/styles.css` | 更新 design tokens、全局组件样式、表格、按钮、输入框、focus 状态、动画 |
| `frontend/src/ui.jsx` | 可选：导出 `Icon` 组件；货币函数保持不动 |
| `frontend/src/App.jsx` | 导航 emoji → Icon 组件；主题切换按钮 emoji → Icon |
| `frontend/src/components/Icon.jsx` | 新增 SVG 图标组件 |
| `frontend/src/views/Collection.jsx` | 替换 emoji/符号为 Icon；表格操作按钮语义色；状态徽章保持 |
| `frontend/src/views/ListingDrafts.jsx` | 同上 |
| `frontend/src/views/Shops.jsx` | 表格与弹窗样式对齐 |
| `frontend/src/views/LogisticsConfig.jsx` | 卡片与表格内输入样式对齐 |
| `frontend/src/views/Settings.jsx` | 已有 SVG 保持，统一尺寸/描边；颜色 token 对齐 |
| `frontend/src/views/AppConfig.jsx` | emoji → Icon；卡片颜色 token 对齐 |
| `frontend/src/views/ProductEditor.css` | hardcoded 颜色映射到全局 token；emoji/符号 → SVG |
| `frontend/src/views/ProductEditor.jsx` | 仅替换图标/符号，不动逻辑 |
| `frontend/src/components/EnrichmentPanel.jsx` | 状态颜色 token 对齐；图标符号替换 |

**不动文件：**
- `api.js`（所有接口调用）
- `main.jsx`
- 各页面的状态、useEffect、事件处理函数

---

## 十、效果展示

详见同目录 `design-showcase.html`：
- 色板对比（当前 vs 优化后）
- 按钮、输入框、徽章、卡片组件样例
- 表格行样式样例
- 导航项 active/hover 状态
- 浅色/深色模式切换预览

---

## 十一、风险与回退

| 风险 | 应对 |
|------|------|
| 样式覆盖导致某页布局错乱 | 按页面逐步验证；任何改动优先用 CSS 变量，避免写死尺寸 |
| 图标替换后标题/提示变化 | 保留原 `label` 文本，仅替换视觉 `ico` |
| 深色模式某些元素不可见 | 所有颜色必须来自 token；逐页在深色下检查 |
| 用户希望保持原有风格 | 本方案为纯视觉优化，若确认后可先实现「低风险」部分（token+图标），再逐步细化 |

---

## 十二、下一步

1. 确认本方案整体方向
2. 确认是否需要先实现「基础 token + 全局组件 + 图标替换」作为第一阶段
3. 确认深色模式是否一并优化，或分阶段交付
4. 开始编码实现，每完成一个页面即提供截图/运行验证说明
