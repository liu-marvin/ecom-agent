# 毛子ERP 选品任务技术分析报告

> **分析对象**：毛子ERP v1.1.1（Electron 桌面客户端）
> **分析范围**：`dist-electron/main.js`、`dist/assets/Task-DMUYK5FT.js`、`dist/assets/task-DMv0GurQ.js`、`dist/assets/request-C3YshKVA.js`
> **分析日期**：2026-07-18

---

## 目录

1. [整体架构概览](#1-整体架构概览)
2. [任务启动机制](#2-任务启动机制)
3. [浏览器控制技术](#3-浏览器控制技术)
4. [数据采集技术](#4-数据采集技术)
5. [商品信息采集字段](#5-商品信息采集字段)
6. [1688货源数据采集](#6-1688货源数据采集)
7. [定价计算流程](#7-定价计算流程)
8. [商品上架逻辑](#8-商品上架逻辑)
9. [完整执行流程图](#9-完整执行流程图)
10. [技术栈总结](#10-技术栈总结)
11. [API端点清单](#11-api端点清单)

---

## 1. 整体架构概览

该应用是基于 **Electron** 的桌面客户端，采用**主进程-渲染进程分离架构**。选品任务的核心流程涉及三层：

| 层级 | 文件 | 职责 |
|------|------|------|
| **渲染进程（UI层）** | `dist/assets/Task-DMUYK5FT.js` | 任务管理界面，"启动"按钮触发 |
| **主进程（控制层）** | `dist-electron/main.js` | 浏览器窗口管理、数据采集引擎 |
| **API层** | `dist/assets/request-C3YshKVA.js` + 后端PHP | 任务CRUD、商品筛选、数据存储 |

### 架构特点

- **瘦客户端 + 胖服务端**模式：客户端负责浏览器自动化采集和UI展示，所有业务逻辑（定价、上架、1688数据匹配）均由后端PHP服务处理
- 采集引擎完全运行在 **Electron 主进程**中，非渲染进程
- 使用 **IPC（进程间通信）** 实现渲染进程与主进程的交互

---

## 2. 任务启动机制

### 2.1 从点击"启动"到采集开始的完整链路

```
用户点击"启动" → de(任务对象) → te(任务对象) → r(任务对象)
```

### 2.2 启动前校验流程（共6道关卡）

#### 关卡1：VIP权限校验

```javascript
if ($.value.vip < 1) {
  k.error("请先开通会员");
  return;
}
```

#### 关卡2：启动间隔限制

```javascript
const le = 2 * 60 * 1000; // 2分钟间隔
const zt = () => {
  const e = Number(localStorage.getItem(se) || 0);
  if (!e) return 0;
  const l = Date.now() - e;
  return l >= le ? 0 : le - l;
};
```

如果上次启动不足2分钟，弹出确认框提示用户等待。

#### 关卡3：1688账号授权检查

```javascript
const p = await Xt(); // 调用 /api.source.ali1688/check_valid_account
if (!R(p)) {
  Zt.confirm({ title: "1688账号未授权", ... });
  return;
}
```

#### 关卡4：并发任务数量限制

```javascript
const Lt = 5; // 最多同时5个任务
if (Ut.value >= Lt) {
  k.error(`同时最多只能启动${Lt}个任务`);
  return;
}
```

#### 关卡5：采集箱容量检查

```javascript
const f = await ce(); // 调用 /api.desktop.task/check_collection_capacity
if (!f.can_start_task) {
  k.error("采集任务已满，请先清理采集箱");
  return;
}
```

#### 关卡6：通过 IPC 调用主进程

```javascript
// 第1步：打开浏览器窗口
const z = oi(e.url); // 解析URL列表
const v = await window.ipcRenderer.invoke("launch-browser", z, String(e.id), e.name);

// 第2步：启动采集
const N = await window.ipcRenderer.invoke("scrape-products", JSON.parse(JSON.stringify(e)), 5000);
```

---

## 3. 浏览器控制技术

### 3.1 技术方案

该应用**没有使用** Puppeteer、Playwright 或 Selenium。使用的是 **Electron 原生的 `BrowserWindow`** 作为浏览器载体。

### 3.2 核心类：`Gb`（采集器窗口管理器）

位于 `main.js` 第24425行附近：

```javascript
class Gb {
  constructor(taskId, taskName, mainWindow) {
    this.taskId = taskId;
    this.taskName = taskName;
    this.mainWindow = mainWindow;
  }

  async create(url) {
    // 创建独立的浏览器会话（每次采集使用全新session，避免缓存污染）
    const session = CP.fromPartition(`persist:collect-${Date.now()}`, {
      cache: false  // 禁用缓存，避免脏数据
    });

    // 创建 BrowserWindow（1200x800，初始隐藏）
    this.browserWindow = new Ss({
      width: 1200,
      height: 800,
      x: Math.max(0, mainWindowBounds.x - 80),
      y: Math.max(0, mainWindowBounds.y - 80),
      title: `毛子ERP采集器 - ${this.taskName}`,
      show: false,       // 初始隐藏
      focusable: true,
      webPreferences: {
        contextIsolation: true,   // 上下文隔离
        sandbox: true,            // 沙箱模式（安全加固）
        nodeIntegration: false,   // 禁用Node集成
        session: session,         // 独立session
        backgroundThrottling: false  // 后台不节流
      }
    });

    // 页面加载完成后注入反检测脚本
    this.browserWindow.webContents.on("did-finish-load", () => {
      this.injectAntiDetection();
    });

    // 阻止新窗口弹出
    this.browserWindow.webContents.setWindowOpenHandler(() => ({ action: "deny" }));

    // 加载目标URL（25秒超时）
    await v7(this.browserWindow.loadURL(url), 25000, "页面加载超时，请检查网络或风控");

    // 显示窗口（非激活状态）
    this.browserWindow.showInactive();
    return this.browserWindow;
  }
}
```

### 3.3 关键技术特点

| 特性 | 实现方式 | 目的 |
|------|----------|------|
| 独立会话 | `session.fromPartition("persist:collect-${timestamp}")` | 每次采集互不干扰 |
| 禁用缓存 | `cache: false` | 防止脏数据 |
| 沙箱模式 | `sandbox: true` | 安全加固 |
| 上下文隔离 | `contextIsolation: true` | 防止XSS攻击 |
| 禁用Node集成 | `nodeIntegration: false` | 防止恶意代码执行 |
| 后台不节流 | `backgroundThrottling: false` | 保证后台采集不被暂停 |
| 初始隐藏 | `show: false` → `showInactive()` | 减少视觉干扰 |
| 阻止弹窗 | `setWindowOpenHandler(() => ({ action: "deny" }))` | 防止广告弹窗干扰采集 |

---

## 4. 数据采集技术

### 4.1 方案概述

采集引擎是 `wB` 类（`main.js` 第62137行附近），采用**三模式混合采集**：

### 4.2 模式A：主动滚动采集（`startCollecting`）

这是主要的采集模式。

#### 4.2.1 执行流程

```
waitForPageReady(60s) → collectOnce() → enrichWithFollowData() → 发送筛选
→ smoothScroll() → waitForProductLinksToGrow() → collectOnce() → 循环...
→ 直到达到目标数量或页面底部
```

#### 4.2.2 核心采集函数 `collectOnce()`

通过 `webContents.executeJavaScript()` 在页面内执行JS代码：

```javascript
async collectOnce() {
  const products = await this.browserWindow.webContents.executeJavaScript(`
    (() => {
      // 1. 定位商品容器
      const container = document.querySelector("#contentScrollPaginator");
      if (!container) return [];

      // 2. 查找所有商品链接
      const anchors = Array.from(container.querySelectorAll('a[href*="/product/"]'));

      // 3. 对每个商品提取数据
      const products = [];
      for (const anchor of anchors) {
        // 提取SKU（从URL中解析）
        const sku = anchor.href.match(/\/product\/[^/]+-(\d+)/)?.[1];

        // 提取标题
        const title = anchor.closest(".tile-root")
          .querySelector(".tsBody500Medium")?.textContent?.trim();

        // 提取图片（多重来源）
        const images = extractImages(tile);

        // 提取价格、评分、评论数等
        const price = tile.querySelector(".tsHeadline500Medium")?.textContent;
        const oldPrice = tile.querySelector(".tsBodyControl400Small")?.textContent;
        const rating = tile.querySelector(".tsBodyMBold")?.textContent?.match(/\d+\.\d+/);
        const reviewCount = tile.querySelector(".tsBodyMBold")?.textContent?.match(/(\d+)\s*отзыв/);

        // 提取轮播图数量
        const carouselCount = countCarouselDots(tile);

        products.push({ url, sku, title, image_url, images, price, old_price, rating, review_count });
      }
      return products;
    })();
  `);
}
```

#### 4.2.3 平滑滚动实现

```javascript
async smoothScroll() {
  await this.browserWindow.webContents.executeJavaScript(`
    (function() {
      return new Promise((resolve) => {
        const startY = window.pageYOffset;
        const targetY = Math.min(startY + 800, document.body.scrollHeight - window.innerHeight);

        // 检查是否已到达底部
        if (startY >= document.body.scrollHeight - window.innerHeight - 10) {
          resolve({ scrolled: false, ... });
          return;
        }

        // easeInOutQuad 缓动函数，600ms滚动
        const duration = 600;
        const startTime = performance.now();

        function step(now) {
          const progress = Math.min((now - startTime) / duration, 1);
          const ease = progress < 0.5
            ? 2 * progress * progress
            : 1 - Math.pow(-2 * progress + 2, 2) / 2;
          window.scrollTo(0, startY + (targetY - startY) * ease);
          if (progress < 1) requestAnimationFrame(step);
          else resolve({ scrolled: true, ... });
        }
        requestAnimationFrame(step);
      });
    })();
  `);
}
```

### 4.3 模式B：DOM Observer 被动监听采集（`startObserving`）

作为辅助模式，通过 `MutationObserver` 监听DOM变化：

```javascript
async injectDOMObserver() {
  await this.browserWindow.webContents.executeJavaScript(`
    (() => {
      window.__notifyDOMChanged = () => console.log("DOM_CHANGED");

      const observer = new MutationObserver(() => {
        clearTimeout(debounceTimer);
        debounceTimer = setTimeout(() => window.__notifyDOMChanged(), 500);
      });
      observer.observe(document.body, { childList: true, subtree: true });
    })();
  `);
}
```

主进程监听 `console-message` 事件：

```javascript
this.browserWindow.webContents.on("console-message", async (event, level, message) => {
  if (message === "DOM_CHANGED") {
    const html = await this.browserWindow.webContents.executeJavaScript(
      "document.documentElement.outerHTML"
    );
    const products = this.extractProductsFromHTML(html);
    const newProducts = products.filter(p => !this.scrapedSkus.has(p.sku));
    if (newProducts.length > 0) {
      this.totalCount += newProducts.length;
      callback(newProducts, this.totalCount);
    }
  }
});
```

### 4.4 模式C：Cheerio 服务端解析（`extractProductsFromHTML`）

```javascript
extractProductsFromHTML(html) {
  const $ = cheerio.load(html); // 使用cheerio解析HTML
  const container = $("#contentScrollPaginator").first();
  const anchors = container.find('a[href*="/product/"]');

  anchors.each((index, el) => {
    const href = $(el).attr("href");
    const sku = href.match(/\/product\/[^/]+-(\d+)/)?.[1];
    const tile = $(el).closest(".tile-root");
    const title = tile.find(".tsBody500Medium").text().trim();

    // 从img标签提取图片（多重来源）
    tile.find("img").each((i, img) => {
      const src = $(img).attr("src") || $(img).attr("data-src") || ...;
    });

    // 提取轮播图数量
    const carouselCount = countCarouselDots(tile);
  });
}
```

### 4.5 跟卖数据采集

通过浏览器内 `fetch` 调用Ozon内部API：

```javascript
async fetchFollowData(sku) {
  return await this.browserWindow.webContents.executeJavaScript(`
    (async () => {
      const res = await fetch(
        'https://www.ozon.ru/api/entrypoint-api.bx/page/json/v2?url=/modal/otherOffersFromSellers?product_id=${sku}',
        { credentials: 'include' }
      );
      const data = await res.json();
      const sellers = data.widgetStates[key].sellers || [];
      return {
        min_follow_count: sellers.length,
        min_follow_price_rub: Math.min(...prices),
        sellers
      };
    })();
  `);
}
```

**关键技术点**：通过 `executeJavaScript` 在已登录的浏览器上下文中调用 Ozon 的内部 API，自动携带 Cookie/Session，无需额外登录。

---

## 5. 商品信息采集字段

### 5.1 第一阶段：Ozon页面DOM采集

通过 `webContents.executeJavaScript()` 从 `#contentScrollPaginator` 容器中提取：

| 字段名 | 来源 | 提取方式 |
|--------|------|----------|
| `sku` | URL路径 | 正则 `/\/product\/[^/]+-(\d+)/` 提取 |
| `title` | `.tsBody500Medium` | `textContent.trim()` |
| `url` | `a[href]` | 拼接 `https://www.ozon.ru` + href |
| `image_url` | `img` 标签 | 多重来源：`src` → `data-src` → `data-lazy-src` → `srcset` → `data-srcset` → `data-lazy-srcset` → `<source>` → `background-image` 样式 |
| `images` | 同上 | 去重后的图片URL数组（最多6-12张） |
| `price` | `.tsHeadline500Medium` | 提取数字，移除货币符号 |
| `old_price` | `.tsBodyControl400Small` | 提取 `₽` 前的数字 |
| `rating` | `.tsBodyMBold` | 正则匹配 `\d+\.\d+` |
| `review_count` | `.tsBodyMBold` | 正则匹配 `(\d+)\s*отзыв` |
| `seo_url` | 同 `url` | 完整URL |
| `has_list_carousel` | 轮播图检测 | 多种检测方式（见5.1.1） |

#### 5.1.1 轮播图检测逻辑（`countCarouselDots`）

- `button[aria-label]` 含 "слайд/slide" 的数量
- `[role="tablist"] [role="tab"]` 数量
- `aria-label/aria-valuemax/aria-valuetext` 中匹配 `(\d+)\s*(?:из|of)\s*(\d+)`
- Swiper分页器（`.swiper-pagination-bullet`、`.swiper-pagination`）
- 含 dot/bullet/pagination/indicator/swiper 类名的小元素（≤14px）
- 含 carousel/gallery/swiper 类名或 `data-widget` 属性的包装器

### 5.2 第二阶段：SKU详情API补充

通过 `/api.chrome/sku3?sku={sku}` API 获取：

| 字段名 | 来源 | 提取方式 |
|--------|------|----------|
| `weight` | `custom_weight` 或 `weight` | 正则 `(\d+(?:\.\d+)?)\s*g` 提取克数 |
| `length` | `custom_volume` | 正则 `(\d+)\s*[xX×]\s*(\d+)\s*[xX×]\s*(\d+)` 解析 |
| `width` | 同上 | 同上 |
| `height` | 同上 | 同上 |
| `category_name` | `category` | 取最后一级分类（`split("/")` 取最后一个） |

### 5.3 第三阶段：跟卖数据采集

通过Ozon内部API获取：

| 字段名 | 来源 |
|--------|------|
| `min_follow_count` | 跟卖卖家数量 |
| `min_follow_price_rub` | 跟卖最低价 |
| `seller_details` | 卖家详情数组 |

### 5.4 第四阶段：轮播图补充

通过Ozon API获取商品详情页的完整轮播图：

```
https://www.ozon.ru/api/entrypoint-api.bx/page/json/v2?url={path}
https://www.ozon.ru/api/composer-api.bx/page/json/v2?url={path}
```

### 5.5 尺寸与重量数据

**是的，采集字段中包含商品尺寸与重量数据**，但不是从Ozon页面直接采集的，而是通过 `/api.chrome/sku3` API 从后端获取的。具体逻辑：

```javascript
// 重量：优先从 custom_weight 提取（带g单位），否则用 weight 字段
const o = String(i.custom_weight ?? "").match(/(\d+(?:\.\d+)?)\s*g/);
o ? s.weight = Number(o[1]) : s.weight = i.weight ?? i.custom_weight ?? null;

// 尺寸：从 custom_volume 字段解析 "长x宽x高" 格式
const a = G_(i.custom_volume); // 正则: (\d+)\s*[xX×]\s*(\d+)\s*[xX×]\s*(\d+)
s.length = a.length, s.width = a.width, s.height = a.height;
```

---

## 6. 1688货源数据采集

### 6.1 技术实现流程

1688相关功能在客户端**仅涉及授权流程**，不涉及商品数据采集：

```
用户点击"1688授权"
  → 渲染进程调用 api.source.ali1688/auth_url 获取授权链接
  → ipcRenderer.invoke("open-ali1688-auth-window", authUrl)
  → 主进程创建独立 BrowserWindow（1100x760，modal模式）
  → 监听URL变化（will-redirect / did-redirect-navigation / did-navigate）
  → 如果是1688/淘宝/阿里域名 → 发送 "ali1688-auth-redirect" 事件
  → 如果是其他域名 → 发送 "ali1688-auth-callback" 事件，关闭窗口
```

### 6.2 1688域名白名单

```javascript
.1688.com, 1688.com, .alibaba.com, alibaba.com,
.taobao.com, taobao.com, .tmall.com, tmall.com,
.alicdn.com, alicdn.com, .alipay.com, alipay.com,
.mmstat.com, mmstat.com
```

### 6.3 1688数据采集字段

**客户端代码中不存在1688商品数据采集逻辑。** 1688货源数据的采集、解析、匹配均由**后端PHP服务**完成。客户端仅负责：

- 通过 `/api.source.ali1688/check_valid_account` 检查1688账号授权状态
- 通过 `/api.source.ali1688/auth_url` 获取授权链接

1688商品数据的实际采集字段（如价格、MOQ、供应商信息等）需要在后端代码中查看，客户端代码中不可见。

---

## 7. 定价计算流程

### 7.1 客户端代码中的定价逻辑

**经过全面搜索，客户端代码中不存在任何定价计算逻辑。** 没有发现以下任何内容：

- 国际物流费用计算
- 类目佣金计算
- 末端配送费用计算
- 竞品利润率计算
- 最终售价核算公式

### 7.2 客户端仅有的价格相关操作

#### 7.2.1 价格解析（从页面提取）

```javascript
// 当前价格
const L = B.find(".tsHeadline500Medium").text().trim()
  .replace(/[^\d\s,.]/g, "").trim().replace(/\s+/g, "").replace(/,/g, ".");

// 原价
const _ = B.find(".tsBodyControl400Small").text().trim()
  .match(/[\d\s,]+(?=₽)/);
```

#### 7.2.2 跟卖价格获取（从Ozon API）

```javascript
const prices = sellers.map(s => {
  const p = s?.price?.cardPrice?.price || s?.price?.price;
  const cleaned = p.replace(/[^\d,.]/g, '');
  return parseFloat(cleaned.replace(',', '.'));
}).filter(p => p !== null);
const min_follow_price_rub = prices.length ? Math.min(...prices) : null;
```

#### 7.2.3 价格筛选（用户设定的价格范围过滤）

```javascript
// 在 matchProduct() 中
if (ot(r.price_min, r.price_max)) {
  const s = parseFloat(t.price);
  if (!isNaN(s) && !Zt(s, r.price_min, r.price_max)) return !1;
}
```

### 7.3 结论

**所有定价计算逻辑（国际物流、类目佣金、末端配送、竞品利润率、最终售价）均在后端PHP服务中实现**，客户端仅负责展示结果。如需了解具体计算公式，需要查看后端代码。

---

## 8. 商品上架逻辑

### 8.1 客户端可用的API端点

经过全面搜索，客户端代码中**仅有以下API端点**：

| API | 方法 | 用途 |
|-----|------|------|
| `/api.desktop.task/create` | POST | 创建选品任务 |
| `/api.desktop.task/lists` | GET | 获取任务列表 |
| `/api.desktop.task/edit` | POST | 编辑任务 |
| `/api.desktop.task/delete` | POST | 删除任务 |
| `/api.desktop.task/check_collection_capacity` | GET | 检查采集箱容量 |
| `/api.desktop.filter/ozon` | POST | 商品筛选（发送采集数据到后端） |
| `/api.chrome/sku3` | GET | 获取SKU详情（重量/尺寸/分类） |
| `/api.source.ali1688/auth_url` | GET | 1688授权链接 |
| `/api.source.ali1688/check_valid_account` | GET | 检查1688账号状态 |
| `/api.config/get_advertising` | GET | 获取广告配置 |
| `/api.user/info` | GET | 用户信息 |
| `/api.user/vip/check` | GET | VIP状态检查 |

### 8.2 商品上架相关结论

**客户端代码中不存在任何商品上架/创建/发布/复制的逻辑。** 没有发现以下任何API或功能：

- `api.desktop.product` — 不存在
- `api.desktop.listing` — 不存在
- `api.desktop.publish` — 不存在
- `api.desktop.shelf` — 不存在
- 新建商品逻辑 — 不存在
- SKU复制逻辑 — 不存在

### 8.3 实际流程推断

从代码可以推断出完整的产品工作流：

```
选品任务启动 → Ozon页面采集商品 → 后端筛选(/api.desktop.filter/ozon)
→ 符合条件的商品存入"采集箱" → 用户在采集箱界面操作上架
→ 上架操作由后端PHP服务处理（客户端代码中不可见）
```

**"新建商品" vs "SKU复制"的判定逻辑同样在后端PHP服务中实现**，客户端代码中无法看到。

---

## 9. 完整执行流程图

```
用户点击"启动"
    │
    ▼
[渲染进程] VIP校验 → 启动间隔检查 → 1688授权检查 → 并发限制检查 → 采集箱容量检查
    │
    ▼
[渲染进程] ipcRenderer.invoke("launch-browser", url, taskId, taskName)
    │
    ▼
[主进程] Gb.create(url)
    ├── 创建独立 session (persist:collect-${timestamp}, cache:false)
    ├── 创建 BrowserWindow (1200x800, sandbox:true, nodeIntegration:false)
    ├── 注册事件监听 (did-finish-load → injectAntiDetection)
    └── loadURL(url) → 25秒超时 → showInactive()
    │
    ▼
[渲染进程] ipcRenderer.invoke("scrape-products", taskConfig, 5000)
    │
    ▼
[主进程] wB.startCollecting()
    ├── waitForPageReady(60s) → 等待页面加载
    ├── collectOnce() → executeJavaScript → DOM查询提取商品
    ├── enrichWithFollowData() → executeJavaScript → 调用Ozon API获取跟卖数据
    ├── 发送筛选 → 后端API筛选 → 符合条件计数+1
    ├── smoothScroll() → executeJavaScript → easeInOutQuad滚动800px
    ├── 循环: 滚动 → 等待新商品 → 采集 → 筛选 → 直到达到目标数量或页面底部
    └── 返回采集结果
    │
    ▼
[主进程] task-completed 事件 → 渲染进程更新UI
```

---

## 10. 技术栈总结

| 技术 | 用途 | 具体实现 |
|------|------|----------|
| **Electron BrowserWindow** | 浏览器控制 | 原生 `new BrowserWindow()`，非 Puppeteer/Playwright |
| **webContents.executeJavaScript()** | 页面内JS执行 | 在渲染的网页中执行DOM查询、滚动、API调用 |
| **Cheerio** | HTML解析 | 服务端解析 `document.documentElement.outerHTML` |
| **MutationObserver** | DOM变化监听 | 被动监听新商品加载 |
| **session.fromPartition()** | 独立浏览器会话 | 每次采集使用全新session，禁用缓存 |
| **Ozon内部API** | 跟卖数据获取 | `fetch('/api/entrypoint-api.bx/page/json/v2')` 带Cookie |
| **Axios** | HTTP请求 | 与后端PHP API通信（任务CRUD、商品筛选） |
| **SQLite** | 本地数据存储 | 跟卖监控任务的数据持久化 |
| **IPC (ipcMain/ipcRenderer)** | 进程间通信 | 渲染进程↔主进程的任务控制 |

---

## 11. API端点清单

### 11.1 任务管理API

| 端点 | 方法 | 说明 |
|------|------|------|
| `/api.desktop.task/create` | POST | 创建选品任务 |
| `/api.desktop.task/lists` | GET | 获取任务列表 |
| `/api.desktop.task/edit` | POST | 编辑任务（参数：id + 其他字段） |
| `/api.desktop.task/delete` | POST | 删除任务（参数：id） |
| `/api.desktop.task/check_collection_capacity` | GET | 检查采集箱容量（返回 `can_start_task`） |

### 11.2 数据采集API

| 端点 | 方法 | 说明 |
|------|------|------|
| `/api.desktop.filter/ozon` | POST | 商品筛选（发送采集数据到后端进行匹配） |
| `/api.chrome/sku3` | GET | 获取SKU详情（重量/尺寸/分类等补充数据） |

### 11.3 1688授权API

| 端点 | 方法 | 说明 |
|------|------|------|
| `/api.source.ali1688/auth_url` | GET | 获取1688 OAuth授权链接 |
| `/api.source.ali1688/check_valid_account` | GET | 检查1688账号授权状态 |

### 11.4 用户与配置API

| 端点 | 方法 | 说明 |
|------|------|------|
| `/api.user/info` | GET | 获取用户信息 |
| `/api.user/vip/check` | GET | 检查VIP会员状态 |
| `/api.config/get_advertising` | GET | 获取广告配置 |

### 11.5 IPC通信接口

| 通道名 | 方向 | 说明 |
|--------|------|------|
| `launch-browser` | 渲染→主 | 打开采集浏览器窗口 |
| `scrape-products` | 渲染→主 | 启动商品采集任务 |
| `task-completed` | 主→渲染 | 采集完成通知 |
| `open-ali1688-auth-window` | 渲染→主 | 打开1688授权窗口 |
| `ali1688-auth-redirect` | 主→渲染 | 1688授权重定向事件 |
| `ali1688-auth-callback` | 主→渲染 | 1688授权回调事件 |

---

## 附录：关键代码位置索引

| 功能模块 | 文件 | 行号范围 |
|----------|------|----------|
| 采集器窗口管理器 `Gb` | `dist-electron/main.js` | ~24425 |
| 采集引擎 `wB` | `dist-electron/main.js` | ~62137 |
| `collectOnce()` | `dist-electron/main.js` | ~62670 |
| `extractProductsFromHTML()` | `dist-electron/main.js` | ~63120 |
| `smoothScroll()` | `dist-electron/main.js` | ~62170 |
| `fetchFollowData()` | `dist-electron/main.js` | ~70150 |
| `startCollecting()` | `dist-electron/main.js` | ~70300 |
| `startObserving()` | `dist-electron/main.js` | ~70460 |
| `injectDOMObserver()` | `dist-electron/main.js` | ~71340 |
| 1688授权窗口 | `dist-electron/main.js` | ~71820 |
| SKU详情补充 | `dist-electron/main.js` | ~72100 |
| IPC handler: scrape-products | `dist-electron/main.js` | ~69960 |
| 任务前端组件 | `dist/assets/Task-DMUYK5FT.js` | 全文 |
| 任务API封装 | `dist/assets/task-DMv0GurQ.js` | 全文 |
| 请求模块 | `dist/assets/request-C3YshKVA.js` | 全文 |
