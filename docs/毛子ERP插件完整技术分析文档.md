# 毛子ERP Chrome扩展 — 完整技术实现文档（深化版）

> **版本**: 3.0.9  
> **平台**: Chrome Extension (Manifest V3)  
> **目标**: 为OZON/Wildberries跨境电商卖家提供商品数据分析、一键跟卖上架、数据采集等一站式工具  
> **文档目的**: 作为完整复刻该插件的技术依据，确保具备相应技术能力的开发人员可独立实现功能一致的插件  
> **分析日期**: 2026-07-19

---

## 目录

1. [系统架构总览](#1-系统架构总览)
2. [文件组织与构建](#2-文件组织与构建)
3. [核心基础设施：API请求与通信层](#3-核心基础设施api请求与通信层)
4. [核心模块一：OZON商品数据面板](#4-核心模块一ozon商品数据面板)
5. [核心模块二：佣金计算（rFBS/FBP）](#5-核心模块二佣金计算rfbsfbp)
6. [核心模块三：销量与销售额分析](#6-核心模块三销量与销售额分析)
7. [核心模块四：跟卖数据获取与展示](#7-核心模块四跟卖数据获取与展示)
8. [核心模块五：商品上架功能（FollowProductModal）](#8-核心模块五商品上架功能followproductmodal)
9. [核心模块六：定价与利润计算工具](#9-核心模块六定价与利润计算工具)
10. [核心模块七：收藏功能](#10-核心模块七收藏功能)
11. [核心模块八：1688搜同款与数据采集](#11-核心模块八1688搜同款与数据采集)
12. [核心模块九：图片数据提取](#12-核心模块九图片数据提取)
13. [核心模块十：汇率转换与货币显示](#13-核心模块十汇率转换与货币显示)
14. [核心模块十一：Cookie绑定与安全机制](#14-核心模块十一cookie绑定与安全机制)
15. [核心模块十二：数据加密与传输安全](#15-核心模块十二数据加密与传输安全)
16. [核心模块十三：UI渲染与Shadow DOM隔离](#16-核心模块十三ui渲染与shadow-dom隔离)
17. [核心模块十四：Popup界面与登录认证](#17-核心模块十四popup界面与登录认证)
18. [错误处理与重试机制](#18-错误处理与重试机制)
19. [性能优化策略与缓存机制](#19-性能优化策略与缓存机制)
20. [API接口完整清单](#20-api接口完整清单)
21. [Chrome Extension API使用清单](#21-chrome-extension-api使用清单)
22. [数据模型完整定义](#22-数据模型完整定义)
23. [关键流程图](#23-关键流程图)
24. [附录](#24-附录)

---

## 1. 系统架构总览

### 1.1 整体架构图

```
┌─────────────────────────────────────────────────────────────────────────┐
│                        Chrome Extension (MV3)                            │
├─────────────────┬──────────────────┬───────────────┬───────────────────┤
│   popup.html    │  content.js      │ background.js │  inject.js        │
│   (Vue 3 UI)    │  (核心业务逻辑)    │  (后台代理)    │  (页面注入)        │
│   chunks/       │  content.css     │               │                   │
│   popup-*.js    │  (1.37MB压缩)     │               │                   │
└────────┬────────────────┬─────────┴───────┬───────┴───────────────────┘
         │                 │                 │               │
         └─────────────────┴────────┬────────┴───────────────┘
                                    │
                           Chrome Extension API
                   (cookies, tabs, storage, runtime,
                    scripting, declarativeNetRequest)
                                    │
         ┌──────────────────────────┼──────────────────────────┐
         │                          │                          │
    OZON Seller API          MaoziERP API              电商平台页面
    seller.ozon.ru          api.maozierp.com          ozon.ru / 1688.com
    (跨Tab通信获取)          (商品数据/跟卖/上架)        wildberries.ru 等
```

### 1.2 技术栈

| 层级 | 技术 | 说明 |
|------|------|------|
| 扩展框架 | Chrome Extension MV3 | Manifest V3, Service Worker |
| 前端框架 | Vue 3.5.16 | 响应式UI组件 |
| UI组件库 | Ant Design Vue (压缩版) | 表单、表格、选择器等 |
| 构建工具 | Vite + WXT | Shadow DOM隔离注入 |
| 语言 | JavaScript (压缩打包) | 无TypeScript编译步骤 |
| 加密 | Web Crypto API | AES-CBC + HMAC-SHA256 |
| 压缩 | CompressionStream | Gzip数据压缩 |
| 通信 | Chrome Runtime Messaging | 跨Tab/跨进程通信 |

### 1.3 核心运行流程

```
1. 用户安装插件 → background.js (Service Worker) 启动
2. 注册 declarativeNetRequest 规则 → 移除OZON的CSP限制
3. 用户访问 ozon.ru 商品页 → content.js 注入页面
4. content.js 检测URL → 识别为OZON商品页
5. 通过 Shadow DOM 注入数据面板UI
6. 跨Tab通信 → 向 seller.ozon.ru 发送API请求
7. seller.ozon.ru 页面执行API调用 → 返回数据
8. content.js 处理数据 → 渲染到数据面板
9. 用户点击"一键上架"/"编辑上架" → 弹出FollowProductModal
10. 填写表单 → 提交到MaoziERP API → 完成上架
```

### 1.4 核心函数映射表（混淆名 → 功能名）

| 混淆名 | 功能 | 所在文件 |
|--------|------|----------|
| `sn` | 核心API请求函数 | content.js |
| `db` | 获取Cookie函数 | content.js |
| `hP` | 获取API基础URL | content.js |
| `Mn` | localStorage写入 | content.js |
| `Wn` | localStorage读取 | content.js |
| `bP` | localStorage删除 | content.js |
| `pb` | 获取商品基础数据(sku3) | content.js |
| `Zc` | 跨Tab请求主函数 | content.js |
| `hb` | 检查seller标签页 | content.js |
| `mb` | 获取公司ID(Cookie) | content.js |
| `gb` | 清除公司ID缓存 | content.js |
| `wP` | seller端API请求执行 | content.js |
| `yb` | 加密并上传数据 | content.js |
| `bb` | 完整加密流程 | content.js |
| `PP` | Gzip压缩 | content.js |
| `EP` | AES-CBC加密 | content.js |
| `OP` | HMAC-SHA256签名 | content.js |
| `$P` | 生成AES密钥 | content.js |
| `_P` | 生成HMAC密钥 | content.js |
| `q` | 收藏切换API | content.js |
| `oe` | 获取收藏SKU列表 | content.js |
| `ab` | 详情页收藏切换 | content.js |
| `ib` | 自动收藏函数 | content.js |
| `Qe` | 1688找同款触发 | content.js |
| `eb` | 利润计算器URL构建 | content.js |
| `Ha` | 列表页利润计算器 | content.js |
| `N` | 货号批量生成 | content.js |
| `D` | 批量设置售价 | content.js |
| `ue` | 批量设置划线价 | content.js |
| `x` | 条形码生成算法 | content.js |
| `So` | 获取店铺列表 | content.js |
| `Go` | 获取水印列表 | content.js |
| `m` | 提交上架 | content.js |
| `Sr` | 编辑上架 | content.js |

---

## 2. 文件组织与构建

### 2.1 文件结构

```
maozi-plugin-3.0.9/
├── manifest.json              # 扩展配置文件
├── background.js              # Service Worker后台脚本
├── popup.html                 # Popup界面入口
├── inject.js                  # 页面注入脚本（处理跨域数据）
├── assets/
│   ├── logo.png               # 扩展图标 (16/32/48/96/128px)
│   ├── logo-mz.png            # 毛子ERP品牌图标
│   ├── new.png                # "新"标签图标
│   ├── favorite.png           # 收藏空状态图标
│   ├── favorite-filled.png    # 收藏已填充图标
│   └── popup-FvxDlewW.css     # Popup样式
├── chunks/
│   └── popup-CyigLZrt.js      # Popup Vue组件（压缩打包）
└── content-scripts/
    ├── content.js              # 核心内容脚本（1.37MB，压缩打包）
    └── content.css             # 内容脚本样式
```

### 2.2 manifest.json 关键配置

```json
{
  "manifest_version": 3,
  "name": "毛子ERP",
  "version": "3.0.9",
  "permissions": [
    "activeTab",
    "scripting",
    "webRequest",
    "cookies",
    "storage",
    "downloads",
    "declarativeNetRequest",
    "declarativeNetRequestWithHostAccess"
  ],
  "host_permissions": [
    "*://*.ozon.ru/*",
    "*://*.ozon.kz/*",
    "*://*.ozon.by/*",
    "*://*.1688.com/*",
    "*://*.maozierp.com/*",
    "https://item.taobao.com/*",
    "https://detail.tmall.com/*",
    "https://mobile.yangkeduo.com/*",
    "https://*.pinduoduo.com/*",
    "https://item.jd.com/*",
    "https://aliexpress.ru/*",
    "https://*.amazon.com/*",
    "https://www.wildberries.ru/*"
  ],
  "content_scripts": [{
    "matches": ["<all_urls>"],
    "js": ["content-scripts/content.js"]
  }],
  "web_accessible_resources": [{
    "resources": [
      "inject.js",
      "assets/logo.png",
      "assets/logo-mz.png",
      "assets/new.png",
      "assets/favorite.png",
      "assets/favorite-filled.png"
    ],
    "matches": ["<all_urls>"]
  }],
  "background": {
    "service_worker": "background.js"
  },
  "action": {
    "default_popup": "popup.html",
    "default_title": "毛子ERP浏览器插件"
  }
}
```

### 2.3 CSP安全策略

```json
"content_security_policy": {
  "extension_pages": "script-src 'self'; object-src 'none'; frame-src 'self' https://*.1688.com https://1688.com;"
}
```

### 2.4 declarativeNetRequest规则

```javascript
// background.js 启动时注册规则
chrome.declarativeNetRequest.updateDynamicRules({
  removeRuleIds: [9001],
  addRules: [{
    id: 9001,
    priority: 1,
    action: {
      type: "modifyHeaders",
      responseHeaders: [{
        header: "content-security-policy",
        operation: "remove"  // 移除OZON的CSP限制
      }]
    },
    condition: {
      regexFilter: "^https?://([^/]*\\.)?ozon\\.(ru|kz|by)/",
      resourceTypes: ["main_frame"]
    }
  }]
});
```

**作用**: 移除OZON页面的CSP限制，允许扩展注入脚本执行。

---

## 3. 核心基础设施：API请求与通信层

### 3.1 核心API请求函数 `sn`

所有MaoziERP API请求都通过 `sn` 函数统一代理，经由 background.js 转发。

```javascript
// sn函数 - 核心API请求入口
const sn = async(e) => {
  // 1. 从localStorage获取认证Token
  const t = await Wn("maozierp-token");
  
  // 2. 获取API基础URL
  const n = hP();
  
  // 3. 通过Chrome消息机制转发到background.js
  return new Promise(o => {
    Zt.runtime.sendMessage({
      type: "API_REQUEST",
      url: `${n}/${e.path.replace(/^\//, "")}`,
      method: e.method,
      headers: e.headers,
      body: e.body,
      token: t || void 0
    }, r => {
      // 4. 如果返回code=-1，说明Token失效，广播登出
      (r?.code) === -1 && Zt.runtime.sendMessage({
        type: "UPDATE_LOGIN_STATUS",
        status: false
      }, () => {
        Zt.runtime.lastError && console.error("更新登录状态失败:", Zt.runtime.lastError);
      });
      
      // 5. 返回响应或默认错误
      o(r || { code: 0, msg: "请求失败" });
    });
  });
};
```

### 3.2 background.js API请求代理

```javascript
// background.js 中的 API_REQUEST 处理
if (request.type === "API_REQUEST") {
  fetch(request.url, {
    method: request.method || "GET",
    headers: {
      Authorization: request.token ? `Bearer ${request.token}` : "",
      "Content-Type": "application/json",
      "Client": "plugin",
      "Plugin-Version": "3.0.9",
      ...request.headers
    },
    body: request.body ? JSON.stringify(request.body) : undefined
  })
  .then(async response => await response.json())
  .catch(error => ({ code: 0, msg: error.message || "请求失败" }))
  .then(data => sendResponse(data));
  
  return true; // 保持消息通道开放（异步响应）
}
```

### 3.3 API基础URL获取 `hP`

```javascript
const hP = () => {
  if (kp) return kp;  // 缓存
  
  const e = "https://api.maozierp.com/";  // WB ERP API
  const t = "https://api.maozierp.com/";  // OZON ERP API
  const n = typeof window < "u" ? window.location.hostname : "";
  
  // 根据当前页面域名选择API
  return /wildberries/i.test(n)
    ? e.replace(/\/+$/, "")
    : t.replace(/\/+$/, "");
};
```

### 3.4 localStorage操作封装

```javascript
// 写入
const Mn = async(e, t) => Zt.storage.local.set({ [e]: t });

// 读取
const Wn = async e => (await Zt.storage.local.get(e))[e] || null;

// 删除
const bP = async e => Zt.storage.local.remove(e);
```

### 3.5 Cookie获取函数 `db`

```javascript
const db = e => new Promise(t => {
  Zt.runtime.sendMessage({
    type: "GET_COOKIES",
    url: e
  }, n => {
    Zt.runtime.lastError
      ? (console.error("获取cookie错误:", Zt.runtime.lastError), t([]))
      : t(n || []);
  });
});
```

### 3.6 跨Tab通信完整流程

```
content.js                    background.js                 seller.ozon.ru Tab
    │                              │                              │
    │── CHECK_SELLER_TAB ─────────>│                              │
    │<── {hasSellerTab: true} ─────│                              │
    │                              │                              │
    │── CROSS_TAB_OZON_REQUEST ──>│                              │
    │                              │── tabs.query ──────────────>│
    │                              │── OZON_SKU_API_REQUEST ────>│
    │                              │                              │
    │                              │                   fetch(seller.ozon.ru/api/...)
    │                              │                              │
    │                              │<── {success:true,data:...} ──│
    │<── {success:true,data:...} ──│                              │
    │                              │                              │
```

#### 3.6.1 跨Tab请求主函数 `Zc`

```javascript
const Zc = async(e, t = "sales", n, o) => {
  // 1. 检查seller Tab是否存在
  if (!await hb()) {
    return { error: "NO_SELLER_TAB", message: "请先打开 seller.ozon.ru 页面", success: false };
  }
  
  // 2. 获取公司ID
  if (!await mb()) {
    return { error: "NO_COMPANY_ID", message: "获取Ozon公司ID失败", success: false };
  }
  
  // 3. 发送跨Tab请求（带15秒超时）
  return new Promise((i, l) => {
    const u = `ozon_cross_tab_${Date.now()}_${Math.random().toString(36).substr(2, 9)}`;
    let s = false;
    
    // 超时处理
    const c = setTimeout(() => {
      s || (s = true, l(new Error("请求超时")));
    }, 15000);
    
    const d = p => { s || (s = true, clearTimeout(c), i(p)); };
    const f = p => { s || (s = true, clearTimeout(c), l(p)); };
    
    Zt.runtime.sendMessage({
      type: "CROSS_TAB_OZON_REQUEST",
      requestId: u,
      sku: e,
      apiType: t,
      variantId: n
    }, p => {
      if (Zt.runtime.lastError) {
        Xc("发送跨Tab请求失败:", Zt.runtime.lastError);
        f(new Error("跨Tab通信失败"));
        return;
      }
      
      if (p?.error === "NO_SELLER_TAB") {
        d({ error: "NO_SELLER_TAB", message: "请先打开 seller.ozon.ru 页面" });
      } else if (p?.error === "TAB_COMMUNICATION_FAILED") {
        f(new Error("与seller.ozon.ru Tab通信失败"));
      } else if (p?.success === true) {
        d(p);
        // 成功时缓存数据到MaoziERP
        if (!o && (t === "variant_v2" || p.data.items?.length > 0)) {
          xl = t === "sales" ? "zh-Hans" : "RU";
          yb(p.data, e, t);
        }
      } else if (p?.success === false) {
        Xc("seller.ozon.ru API 请求失败:", p?.error);
        f(new Error(p?.error || "API请求失败"));
      } else {
        f(new Error("未知响应格式"));
      }
    });
  });
};
```

#### 3.6.2 seller.ozon.ru端API请求执行 `wP`

```javascript
const wP = async(e, t, n, o = "sales", r) => {
  const a = await mb();  // 获取公司ID
  if (!a) {
    n({ success: false, error: "获取Ozon公司ID失败", sku: e, requestId: t });
    return;
  }
  
  try {
    let i, l;
    xl = "RU";  // 默认语言
    
    // 根据apiType选择不同的OZON API
    switch (o) {
      case "variant":
        i = "https://seller.ozon.ru/api/v1/search-variant-model";
        l = { name: e, limit: "50" };
        break;
        
      case "variant_v2":
        i = "https://seller.ozon.ru/api/site/seller-prototype/create-bundle-by-variant-id";
        l = { company_id: a, variant_id: r, source: "SOURCE_UI_COPY_MERGED" };
        break;
        
      case "search-sku-base":
        i = "https://seller.ozon.ru/api/v1/search";
        l = {
          company_id: a,
          need_total: true,
          filter: {
            children_nodes: {
              children_nodes: [{ input_leaf: { sku: { values: [e] } } }],
              operator: "AND"
            }
          },
          pagination: { limit: "50" },
          is_copy_allowed: false
        };
        break;
        
      default: // "sales"
        i = "https://seller.ozon.ru/api/site/seller-analytics/what_to_sell/data/v3";
        l = {
          limit: "50",
          offset: "0",
          filter: {
            stock: "any_stock",
            period: "monthly",
            categories: [],
            sku: e
          },
          sort: { key: "sum_gmv_desc" }
        };
        xl = "zh-Hans";  // 销售数据使用中文
        break;
    }
    
    // 执行fetch请求（携带Cookie）
    const u = await fetch(i, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "x-o3-company-id": a,
        "x-o3-language": xl
      },
      body: JSON.stringify(l),
      credentials: "include"
    });
    
    if (!u.ok) {
      gb();  // 清除公司ID缓存
      throw new Error(`HTTP ${u.status}: ${u.statusText}`);
    }
    
    const s = await u.json();
    n({ success: true, data: s, sku: e, requestId: t });
  } catch (i) {
    gb();  // 清除公司ID缓存
    n({
      success: false,
      error: i instanceof Error ? i.message : "请求失败",
      sku: e,
      requestId: t
    });
  }
};
```

---

## 4. 核心模块一：OZON商品数据面板

### 4.1 数据面板字段完整定义

数据面板在OZON商品页面右侧以Shadow DOM隔离方式注入，展示以下字段：

| 字段名 (field) | 显示名称 | 数据来源 | 计算逻辑 | 颜色 | 后缀 |
|----------------|----------|----------|----------|------|------|
| `category` | 类目 | OZON API | `category1/category3` | 默认 | — |
| `rfbs_rate` | rFBS佣金 | MaoziERP API | `category_commission.rfbs_*` | 默认 | % |
| `fbp_rate` | FBP佣金 | MaoziERP API | `category_commission.fbp_*` | 默认 | % |
| `sku` | SKU | OZON API | `sku` 直接取值 | 默认 | — |
| `brand` | 品牌 | OZON API | `brand`，`без бренда`→`无品牌` | `#005bff` | — |
| `soldCount` | 月销量 | OZON API | `soldSum` 直接取值 | `#005bff` | — |
| `soldSum` | 月销售额 | OZON API | `soldSum` 格式化为 `₽XXX` | `#005bff` | — |
| `salesDynamics` | 月周转动态 | MaoziERP API | 直接取值 | 默认 | % |
| `avgGmvOnAccDaysRub` | 日销售额(RUB) | MaoziERP API | 直接取值 | 默认 | ₽ |
| `avgGmvOnAccDaysCny` | 日销售额(CNY) | MaoziERP API | 直接取值 | 默认 | ¥ |
| `adsRate` | 广告费占比 | MaoziERP API | 直接取值 | 默认 | % |
| `adsCost` | 付费推广天数 | MaoziERP API | 直接取值 | 默认 | 天 |
| `promotionDays` | 参与促销天数 | MaoziERP API | 直接取值 | 默认 | 天 |
| `discount` | 参与促销的折扣 | MaoziERP API | 直接取值 | 默认 | % |
| `promoConversion` | 促销活动的转化率 | MaoziERP API | 直接取值 | `#005bff` | % |
| `paidPromoDays` | 付费推广天数 | MaoziERP API | 直接取值 | 默认 | 天 |
| `views` | 商品卡浏览量 | MaoziERP API | 直接取值 | 默认 | — |
| `addToCartRate` | 商品卡加购率 | MaoziERP API | 直接取值 | 默认 | % |
| `searchViews` | 搜索目录浏览量 | MaoziERP API | 直接取值 | 默认 | — |
| `searchAddToCartRate` | 搜索目录加购率 | MaoziERP API | 直接取值 | 默认 | % |
| `displayConversion` | 展示转化率 | MaoziERP API | 直接取值 | 默认 | % |
| `custom_click_rate` | 商品点击率 | OZON API | `qtyViewPdp / views * 100` | `#ff7900` | % |
| `salesSchema` | 发货模式 | OZON API | `FBS`/`FBO`/`FBP` | 默认 | — |
| `nullableRedemptionRate` | 退货取消率 | OZON API | `100 - nullableRedemptionRate` | `#ff4d4f` | % |
| `custom_volume` | 长 宽 高 | OZON API | attributes解析(9454/9455/9456) | 默认 | mm |
| `custom_weight` | 重 量 | OZON API | attributes解析(4497) | 默认 | g |
| `nullableCreateDate` | 上架时间 | OZON API | 日期格式化+天数 | 默认 | (X天) |
| `follow_info` | 跟卖列表 | MaoziERP API | 卖家列表 | 默认 | — |
| `follow_min_price` | 跟卖最低价 | MaoziERP API | 最低价+汇率转换 | `#ff4d4f` | — |
| `follow_max_price` | 跟卖最高价 | MaoziERP API | 最高价+汇率转换 | 默认 | — |

### 4.2 数据获取完整流程

```
──────────────────────────────────────────────────────────────┐
│                    数据获取流程图                              │
├──────────────────────────────────────────────────────────────┤
│                                                              │
│  1. content.js 检测URL → 识别OZON商品页                       │
│     URL格式: https://www.ozon.ru/product/{sku}/              │
│                                                              │
│  2. 提取SKU → 从URL路径中提取                                 │
│     const sku = window.location.pathname                     │
│       .split("/").pop().replace(/\.html$/, "")               │
│                                                              │
│  3. 调用MaoziERP API获取基础数据                              │
│     POST /api.chrome/sku3?sku={sku}                          │
│     → 返回 category_commission, follow_info 等               │
│                                                              │
│  4. 跨Tab通信获取OZON内部数据                                 │
│     a. 检查seller.ozon.ru标签页是否存在                       │
│     b. 获取公司ID (sc_company_id Cookie)                     │
│     c. 发送CROSS_TAB_OZON_REQUEST消息                        │
│     d. seller.ozon.ru执行API请求:                            │
│        - sales: /api/site/seller-analytics/what_to_sell/     │
│                 data/v3                                      │
│        - variant: /api/v1/search-variant-model               │
│        - variant_v2: /api/site/seller-prototype/             │
│                      create-bundle-by-variant-id             │
│        - search-sku-base: /api/v1/search                     │
│     e. 返回销售数据、变体数据、SKU基础数据                     │
│                                                              │
│  5. 获取富文本描述（可选）                                    │
│     GET /api/entrypoint-api.bx/page/json/v2                  │
│       ?url=/product/{sku}/?layout_container=pdpPage2column   │
│       &layout_page_index=2                                   │
│     → 解析 widgetStates → richAnnotationJson                 │
│                                                              │
│  6. 数据合并与格式化                                          │
│     - 佣金率分三档: ≤1500, ≤5000, >5000                     │
│     - 汇率转换: RUB → CNY                                   │
│     - 属性解析: 尺寸(9454/9455/9456), 重量(4497)            │
│     - 点击率计算: qtyViewPdp / views * 100                  │
│     - 退货率计算: 100 - nullableRedemptionRate              │
│     - 上架时间: 格式化日期 + 距今天数                        │
│                                                              │
│  7. 渲染到Shadow DOM数据面板                                  │
└──────────────────────────────────────────────────────────────┘
```

### 4.3 核心代码实现

#### 4.3.1 SKU提取与API调用入口

```javascript
// 从URL提取SKU
const sku = window.location.pathname
  .split("/")
  .pop()
  ?.replace(/\.html$/, "") || "";

// 调用MaoziERP API获取基础数据（佣金、跟卖等）
const pb = async(sku) => await sn({
  path: "/api.chrome/sku3?sku=" + sku,
  method: "POST",
  body: { sku }
});

// 处理API响应
const ke = await pb(sku);
if (ke.code === 1 && ke.data?.data) {
  const Ae = ke.data.data;
  const $e = Ae.category_commission || {};
  
  // 填充面板数据
  d.value.forEach((Ve, We) => {
    if (Ae.hasOwnProperty(Ve.field)) {
      d.value[We].value = Ae[Ve.field];
    } else if (Ve.field === "follow_info" || 
               Ve.field === "follow_min_price" || 
               Ve.field === "follow_max_price") {
      d.value[We].value = "暂无数据";
    } else {
      d.value[We].value = "暂无数据";
    }
    
    // rFBS佣金率分三档
    if (Ve.field === "rfbs_rate") {
      d.value[We].value = {
        rfbs_leq_1500: $e.rfbs_leq_1500 || 0,
        rfbs_leq_5000: $e.rfbs_leq_5000 || 0,
        rfbs_gt_5000: $e.rfbs_gt_5000 || 0
      };
    }
    
    // FBP佣金率分三档
    if (Ve.field === "fbp_rate") {
      d.value[We].value = {
        fbp_leq_1500: $e.fbp_leq_1500 || 0,
        fbp_leq_5000: $e.fbp_leq_5000 || 0,
        fbp_gt_5000: $e.fbp_gt_5000 || 0
      };
    }
    
    // 添加后缀
    if (Ve.suffix && Ve.field !== "salesDynamics" && 
        d.value[We].value !== "暂无数据" && 
        d.value[We].value !== "无" && 
        d.value[We].value !== "--") {
      d.value[We].value = `${d.value[We].value}${Ve.suffix}`;
    }
  });
}
```

#### 4.3.2 数据格式化函数

```javascript
// 数据格式化映射表
const formatters = {
  // 月销量
  soldSum: p => p?.soldSum ? `₽${p.soldSum}` : "--",
  
  // 品牌（俄语→中文）
  brand: p => p?.brand 
    ? (p.brand === "без бренда" ? "无品牌" : p.brand) 
    : "--",
  
  // 类目
  category: p => !(p?.category1) || !(p?.category3) 
    ? "--" 
    : `${p.category1}/${p.category3}`,
  
  // 类目ID数组
  category_ids: p => {
    const ids = [p?.category1Id, p?.category2Id, p?.category3Id]
      .filter(Boolean).map(Number);
    return ids.length > 0 ? ids : [];
  },
  
  // 商品点击率 = 商品详情页浏览量 / 总浏览量 * 100
  custom_click_rate: p => {
    const views = Number(p?.views) || 0;
    const qtyViewPdp = Number(p?.qtyViewPdp) || 0;
    return views === 0 ? "--" : `${(qtyViewPdp / views * 100).toFixed(2)}%`;
  },
  
  // 上架时间（格式化 + 天数）
  nullableCreateDate: p => {
    if (!p?.nullableCreateDate) return { formatted: "--", days: 0 };
    try {
      const date = new Date(p.nullableCreateDate);
      const diff = Math.abs(new Date().getTime() - date.getTime());
      const days = Math.floor(diff / (24 * 60 * 60 * 1000));
      return {
        formatted: `${date.toISOString().slice(0, 10)}(${days}天)`,
        days
      };
    } catch {
      return { formatted: "--", days: 0 };
    }
  },
  
  // 尺寸（从attributes解析：9454=长, 9455=宽, 9456=高）
  custom_volume: p => {
    const attrs = p?.attributes || [];
    let length = 0, width = 0, height = 0;
    attrs.forEach(attr => {
      const val = Number(attr.value) || 0;
      if (attr.key === "9454") height = val;   // 高
      if (attr.key === "9455") width = val;    // 宽
      if (attr.key === "9456") length = val;   // 长
    });
    return length > 0 && width > 0 && height > 0 
      ? `${length} x ${width} x ${height}mm` 
      : "--";
  },
  
  // 重量（从attributes解析：4497=重量）
  custom_weight: p => {
    const weightAttr = (p?.attributes || []).find(a => a.key === "4497");
    const weight = Number(weightAttr?.value) || 0;
    return weight > 0 ? `${weight}g` : "--";
  },
  
  // 退货取消率 = 100 - nullableRedemptionRate
  nullableRedemptionRate: p => {
    const rate = Number(p?.nullableRedemptionRate) || 0;
    return rate === 0 ? "-" : `${(100 - rate).toFixed(1)}`;
  }
};
```

### 4.4 公司ID获取（Cookie + localStorage缓存）

```javascript
// 获取Ozon公司ID
const mb = async() => {
  // 1. 优先从localStorage缓存读取
  const cached = localStorage.getItem("ozon_company_id");
  if (cached) return cached;
  
  // 2. 从Cookie获取
  const cookies = await db("https://seller.ozon.ru/");
  const companyCookie = cookies.find(c => c.name === "sc_company_id");
  const companyId = companyCookie?.value;
  
  // 3. 缓存到localStorage
  if (companyId) {
    localStorage.setItem("ozon_company_id", companyId);
  }
  
  return companyId || "";
};

// 清除公司ID缓存（API失败时调用）
const gb = () => {
  localStorage.removeItem("ozon_company_id");
};
```

---

## 5. 核心模块二：佣金计算（rFBS/FBP）

### 5.1 佣金数据结构

```javascript
// MaoziERP API返回的佣金数据结构
{
  "category_commission": {
    "rfbs_leq_1500": 12,    // rFBS佣金率 ≤1500₽
    "rfbs_leq_5000": 17,    // rFBS佣金率 ≤5000₽
    "rfbs_gt_5000": 17,     // rFBS佣金率 >5000₽
    "fbp_leq_1500": 11,     // FBP佣金率 ≤1500₽
    "fbp_leq_5000": 16,     // FBP佣金率 ≤5000₽
    "fbp_gt_5000": 16       // FBP佣金率 >5000₽
  }
}
```

### 5.2 佣金率分档显示逻辑

```javascript
// rFBS佣金率处理
if (field === "rfbs_rate") {
  value = {
    rfbs_leq_1500: commission.rfbs_leq_1500 || 0,  // 12%
    rfbs_leq_5000: commission.rfbs_leq_5000 || 0,  // 17%
    rfbs_gt_5000: commission.rfbs_gt_5000 || 0     // 17%
  };
}

// FBP佣金率处理
if (field === "fbp_rate") {
  value = {
    fbp_leq_1500: commission.fbp_leq_1500 || 0,  // 11%
    fbp_leq_5000: commission.fbp_leq_5000 || 0,  // 16%
    fbp_gt_5000: commission.fbp_gt_5000 || 0     // 16%
  };
}
```

### 5.3 佣金率说明

| 佣金类型 | 价格区间 | 佣金率 | 说明 |
|----------|----------|--------|------|
| rFBS | ≤1500₽ | 12% | 卖家自发货，低价商品 |
| rFBS | ≤5000₽ | 17% | 卖家自发货，中价商品 |
| rFBS | >5000₽ | 17% | 卖家自发货，高价商品 |
| FBP | ≤1500₽ | 11% | OZON仓发货，低价商品 |
| FBP | ≤5000₽ | 16% | OZON仓发货，中价商品 |
| FBP | >5000₽ | 16% | OZON仓发货，高价商品 |

**数据来源**: MaoziERP后端API `/api.chrome/sku3`，基于商品类目从OZON官方佣金表获取。

### 5.4 佣金率在UI中的展示

```javascript
// rfbs_rate 显示为三个 Tag：
// - 售价 ≤ 1500₽ → processing 蓝色
// - 1500₽ < 售价 ≤ 5000₽ → volcano 橙色
// - 售价 > 5000₽ → magenta 紫红色
```

---

## 6. 核心模块三：销量与销售额分析

### 6.1 数据来源

| 指标 | 数据来源 | API | 说明 |
|------|----------|-----|------|
| 月销量 | OZON Seller API | `what_to_sell/data/v3` | `soldSum` 字段 |
| 月销售额 | OZON Seller API | `what_to_sell/data/v3` | `soldSum` 格式化显示 |
| 日销售额(RUB) | MaoziERP API | `/api.chrome/sku3` | `avgGmvOnAccDaysRub` |
| 日销售额(CNY) | MaoziERP API | `/api.chrome/sku3` | `avgGmvOnAccDaysCny` |
| 月周转动态 | MaoziERP API | `/api.chrome/sku3` | `salesDynamics` |

### 6.2 OZON Seller API请求详情

```javascript
// 获取销售数据的API请求
const url = "https://seller.ozon.ru/api/site/seller-analytics/what_to_sell/data/v3";
const body = {
  limit: "50",
  offset: "0",
  filter: {
    stock: "any_stock",       // 任意库存状态
    period: "monthly",        // 月度数据
    categories: [],           // 不限类目
    sku: sku                  // 指定SKU
  },
  sort: {
    key: "sum_gmv_desc"       // 按GMV降序
  }
};

// 请求头
const headers = {
  "Content-Type": "application/json",
  "x-o3-company-id": companyId,  // 公司ID
  "x-o3-language": "zh-Hans"     // 中文响应
};
```

### 6.3 数据计算逻辑

```javascript
// 月销量显示
const soldCount = data.soldSum || "--";  // 直接取值

// 月销售额显示（带货币符号）
const soldSum = data.soldSum ? `₽${data.soldSum}` : "--";

// 日销售额（从MaoziERP获取，已计算好平均值）
const avgGmvOnAccDaysRub = data.avgGmvOnAccDaysRub;  // 卢布
const avgGmvOnAccDaysCny = data.avgGmvOnAccDaysCny;  // 人民币

// 月周转动态（百分比）
const salesDynamics = data.salesDynamics;  // 如 "+930.4%"
```

---

## 7. 核心模块四：跟卖数据获取与展示

### 7.1 跟卖数据结构

```javascript
// 跟卖数据（从MaoziERP API获取）
{
  "follow_info": "COSTCO S...等207个卖家",  // 跟卖列表摘要
  "follow_min_price": 186.00,               // 跟卖最低价(RUB)
  "follow_max_price": 3595.00               // 跟卖最高价(RUB)
}
```

### 7.2 跟卖数据获取与展示

```javascript
// 从MaoziERP API获取跟卖数据
const ke = await pb(sku);  // POST /api.chrome/sku3?sku={sku}

if (ke.code === 1 && ke.data?.data) {
  const Ae = ke.data.data;
  
  // 跟卖列表
  followInfoValue = Ae.follow_info || "暂无数据";
  
  // 跟卖最低价（带汇率转换和颜色标记 #ff4d4f）
  followMinPrice = Ae.follow_min_price;  // 显示为: ₽186.00 ≈ ¥16.13
  
  // 跟卖最高价
  followMaxPrice = Ae.follow_max_price;  // 显示为: ₽3595.00 ≈ ¥311.69
}
```

---

## 8. 核心模块五：商品上架功能（FollowProductModal）

### 8.1 组件定义与Props

```javascript
const FollowProductModal = {
  __name: "FollowProductModal",
  props: {
    open: { type: Boolean },
    tableData: {},              // SKU表格数据
    shopList: {},               // 店铺列表
    watermarkList: {},          // 水印列表
    selectedCurrency: {},       // 选中币种
    importAllSku: { type: Boolean },
    isLoadingVariants: { type: Boolean },
    exchangeRateList: {},       // 汇率列表
    ozonUserCurrency: {},       // OZON用户币种
    currentCurrencySymbol: {},  // 当前币种符号
    ozonUserCurrencySymbol: {}, // OZON用户币种符号
    getContainer: { type: Function }
  },
  emits: ["update:open", "update:selectedCurrency", "update:importAllSku"],
  setup(e, { emit: t }) {
    // ...
  }
};
```

### 8.2 表单数据结构

```javascript
// 表单数据
const formData = ref({
  scene: "plugin",                    // 固定值，标识来源
  shop_ids: [],                       // 选中的店铺ID列表
  brand: "none",                      // 品牌: "copy"(复制) | "none"(无品牌)
  image_order: "none",                // 图片顺序: "none"|"shuffle"|"main_fixed"
  follow_type: "hand",                // 上架方式: "hand"(防侵权) | "api"(强制)
  source_price: "",                   // 源价格
  source_url: "",                     // 源URL
  source_remark: "",                  // 备注
  watermark_id: 0,                    // 水印ID
  model_id: "",                       // 模型ID（格式: mz-随机字符串）
  floating_price: undefined,          // 浮动价格（随机加价上限）
  rows: []                            // SKU列表
});
```

### 8.3 SKU行数据结构

```javascript
const skuRow = {
  index: 0,                    // 序号
  cover_image: "",             // 主图URL
  title: "",                   // 变体名称
  searchable_text: "",         // 搜索文本
  sku: "",                     // SKU编码
  offer_id: "",                // 货号（需生成）
  sell_price: 0,               // 原售价
  price: "",                   // 我的售价
  old_price: "",               // 我的划线价
  custom_weight: 0,            // 自定义重量(g)
  custom_dimensions: "",       // 包装尺寸(mm)
  custom_barcode: "",          // 条形码(FBP)
  custom_depth: 0,             // 深度
  custom_width: 0,             // 宽度
  custom_height: 0             // 高度
};
```

### 8.4 表格列定义

```javascript
const columns = [
  { title: "序号", key: "index", width: 60, align: "center", dataIndex: "index" },
  { title: "主图", dataIndex: "cover_image", width: 100, key: "cover_image", align: "center" },
  { title: "变体", dataIndex: "title", width: 150, key: "searchable_text", align: "center" },
  { title: "SKU", dataIndex: "sku", width: 120, key: "sku", align: "center" },
  { title: "货号", dataIndex: "offer_id", width: 200, key: "offer_id", align: "center" },
  { title: "原售价", dataIndex: "sell_price", width: 100, key: "sell_price", align: "center" },
  { title: "我的售价", dataIndex: "price", width: 130, key: "price", align: "center" },
  { title: "我的划线价", dataIndex: "old_price", width: 130, key: "old_price", align: "center" },
  { title: "自定义重量(g)", dataIndex: "custom_weight", width: 110, key: "custom_weight", align: "center" },
  { title: "包装尺寸(mm)(选填)", dataIndex: "custom_dimensions", width: 220, key: "custom_dimensions", align: "center" },
  { title: "条形码(FBP)(选填)", dataIndex: "custom_barcode", width: 150, key: "custom_barcode", align: "center" },
  { title: "操作", dataIndex: "action", width: 80, align: "center" }
];
```

### 8.5 表单选项定义

```javascript
// 品牌选项
const brandOptions = [
  { label: "复制当前品牌", value: "copy" },
  { label: "无品牌", value: "none" }
];

// 图片顺序选项
const imageOrderOptions = [
  { label: "不处理", value: "none" },
  { label: "随机打乱", value: "shuffle" },
  { label: "主图不变,其余打乱", value: "main_fixed" }
];

// 上架方式选项
const followTypeOptions = [
  { label: "防侵权跟卖", value: "hand" },
  { label: "强制跟卖", value: "api" }
];

// 货币选项
const currencyOptions = [
  { label: "[¥]人民币", value: "CNY" },
  { label: "[₽]俄罗斯卢布", value: "RUB" },
  { label: "[$]美元", value: "USD" },
  { label: "[€]欧元", value: "EUR" },
  { label: "[Br]白俄罗斯卢布", value: "BYN" },
  { label: "[₸]哈萨克斯坦坚戈", value: "KZT" }
];
```

### 8.6 货号生成逻辑

```javascript
// offer_id 生成规则选项
// F.value: "system" | "custom_prefix" | "source_sku" | "prefix_sku"
// k.value: 自定义前缀（默认 "mz"）

const N = () => {
  const ee = new Date;
  const q = String(ee.getFullYear()).slice(-2);           // 年份后两位
  const G = (ee.getMonth() + 1).toString().padStart(2, "0");
  const oe = ee.getDate().toString().padStart(2, "0");
  const _e = ee.getHours().toString().padStart(2, "0");
  const qe = `${q}${G}${oe}${_e}`;  // 时间戳：YYMMDDHH
  
  tableData.forEach(Ge => {
    const it = Math.floor(1e5 + Math.random() * 9e5);  // 6位随机数
    
    switch (F.value) {
      case "system":
        Ge.offer_id = `mz-${qe}-${it}`;
        break;
      case "custom_prefix":
        Ge.offer_id = `${k.value}-${qe}-${it}`;
        break;
      case "source_sku":
        Ge.offer_id = Ge.sku
          ? `${Ge.sku}-${it}`
          : `${k.value}-${qe}-${it}`;
        break;
      case "prefix_sku":
        Ge.offer_id = `${k.value}-${Ge.sku || qe + "-" + it}`;
        break;
      default:
        Ge.offer_id = `mz-${qe}-${it}`;
    }
  });
  
  ge.success("货号已批量生成");
  // 触发表单验证
  qt(() => {
    formData.value.rows.forEach((Ge, it) => {
      formRef.value.validateFields([["rows", it, "offer_id"]]);
    });
  });
};

// 随机生成 model_id
const generateModelId = () => {
  const ee = Math.random().toString(36).substring(2, 15);
  formData.value.model_id = "mz-" + ee;
};
```

### 8.7 批量操作功能

#### 8.7.1 批量设置售价

```javascript
// 两种定价模式: "fixed"(固定) | "multiple"(倍数)
const D = async () => {
  if (H.value === "fixed") {
    // 固定金额模式
    tableData.forEach(ee => ee.price = M.value);
  } else if (H.value === "multiple") {
    // 倍数模式: 原售价 × 汇率 × 倍数
    if (typeof M.value === "number") {
      let ee = 1;
      exchangeRateList[ozonUserCurrency + targetCurrency] &&
        (ee = exchangeRateList[ozonUserCurrency + targetCurrency].value);
      tableData.forEach(q => {
        q.price = q.sell_price
          ? (q.sell_price * ee * M.value).toFixed(2)
          : "";
      });
    } else {
      ge.warning("请输入有效倍数");
    }
  }
  
  // 自动计算划线价（如果划线价模式也是倍数）
  z.value === "multiple" && K.value !== undefined && typeof K.value === "number" &&
    tableData.forEach(ee => {
      ee.price && (ee.old_price = (Number(ee.price) * K.value).toFixed(2));
    });
  
  // 保存设置到localStorage
  H.value === "multiple" && M.value !== undefined &&
    await Mn("maozierp-batch-price-value", M.value.toString());
  
  B();  // 触发表单验证
  ge.success("批量设置成功");
};
```

#### 8.7.2 批量设置划线价

```javascript
const ue = async () => {
  if (z.value === "fixed") {
    tableData.forEach(ee => ee.old_price = K.value);
  } else if (z.value === "multiple") {
    if (typeof K.value === "number") {
      let ee = 1;
      exchangeRateList[ozonUserCurrency + targetCurrency] &&
        (ee = exchangeRateList[ozonUserCurrency + targetCurrency].value);
      tableData.forEach(q => {
        q.old_price = q.sell_price
          ? (q.sell_price * ee * K.value).toFixed(2)
          : "";
      });
    } else {
      ge.warning("请输入有效倍数");
    }
  }
  
  z.value === "multiple" && K.value !== undefined &&
    await Mn("maozierp-batch-old-price-value", K.value.toString());
  
  ge.success("批量设置成功");
};
```

#### 8.7.3 批量设置重量/尺寸

```javascript
// 应用首行重量到所有行
const applyFirstRowWeight = () => {
  if (tableData.length === 0) { ge.warning("没有数据"); return; }
  const firstWeight = tableData[0].custom_weight;
  tableData.forEach((q, G) => {
    G > 0 && (q.custom_weight = firstWeight);
  });
  ge.success("已应用首行重量");
};

// 应用首行尺寸到所有行
const applyFirstRowDimensions = () => {
  if (tableData.length === 0) { ge.warning("没有数据"); return; }
  const first = tableData[0];
  tableData.forEach((q, G) => {
    G > 0 && (
      q.custom_depth = first.custom_depth,
      q.custom_width = first.custom_width,
      q.custom_height = first.custom_height
    );
  });
  ge.success("已应用首行尺寸");
};
```

#### 8.7.4 批量生成条形码

```javascript
// 条形码生成算法：12位日期时间 + 6位随机数 = 18位
const x = () => {
  const ee = new Date;
  const q = oe => oe.toString().padStart(2, "0");
  return `${
    `${ee.getFullYear().toString().slice(2)}${q(ee.getMonth() + 1)}${q(ee.getDate())}${q(ee.getHours())}${q(ee.getMinutes())}${q(ee.getSeconds())}`
  }${Math.floor(Math.random() * 1e6).toString().padStart(6, "0")}`;
};

// 批量生成所有条形码
const generateAllBarcodes = () => {
  if (tableData.length === 0) { ge.warning("没有数据"); return; }
  tableData.forEach(ee => {
    ee.custom_barcode = x();
  });
  ge.success("已生成所有条形码");
};
```

### 8.8 表单验证规则

```javascript
// 划线价验证 - 必须大于售价
const validateOldPrice = (ee, q) => {
  const G = Number(q.price);
  const oe = Number(q.old_price);
  return isNaN(G) || isNaN(oe)
    ? Promise.reject("请输入有效的价格")
    : oe <= G
      ? Promise.reject("划线价必须大于售价")
      : Promise.resolve();
};

// 表单验证规则
// 店铺 - 必填
rules: [{ required: true, message: "请选择店铺" }]
// 品牌 - 必填
rules: [{ required: true, message: "请选择品牌" }]
// 图片顺序 - 必填
rules: [{ required: true, message: "请选择图片顺序" }]
// 上架方式 - 必填
rules: [{ required: true, message: "请选择上架方式" }]
// 货号 - 必填
rules: [{ required: true, message: "货号不能为空" }]
// 售价 - 必填
rules: [{ required: true, message: "售价不能为空" }]
```

### 8.9 表单记忆功能

```javascript
// localStorage键名
const STORAGE_KEYS = {
  FOLLOW_FORM_MEMORY: "followProductFormMemory",
  OFFERID_GENERATION_RULE: "maozierp-offerid-generation-rule",
  OFFERID_CUSTOM_PREFIX: "maozierp-offerid-custom-prefix",
  BATCH_PRICE_VALUE: "maozierp-batch-price-value"
};

// 保存表单记忆
const saveFormMemory = () => {
  const memory = {
    shop_ids: formData.shop_ids,
    brand: formData.brand,
    image_order: formData.image_order,
    follow_type: formData.follow_type,
    watermark_id: formData.watermark_id
  };
  Mn("followProductFormMemory", JSON.stringify(memory));
};

// 恢复表单记忆
const restoreFormMemory = async() => {
  const memory = await Wn("followProductFormMemory");
  if (!memory) return;
  
  const saved = JSON.parse(memory);
  
  // 恢复静态选项
  if (saved.brand && brandOptions.some(o => o.value === saved.brand)) {
    formData.brand = saved.brand;
  }
  if (saved.image_order && imageOrderOptions.some(o => o.value === saved.image_order)) {
    formData.image_order = saved.image_order;
  }
  if (saved.follow_type && followTypeOptions.some(o => o.value === saved.follow_type)) {
    formData.follow_type = saved.follow_type;
  }
  
  // 恢复店铺选择（验证店铺是否仍然有效）
  if (saved.shop_ids && Array.isArray(saved.shop_ids)) {
    const validShops = saved.shop_ids.filter(
      id => shopList.some(shop => shop.id === id)
    );
    if (validShops.length > 0) {
      formData.shop_ids = validShops;
    }
  }
  
  // 恢复水印（验证水印是否仍然有效）
  if (saved.watermark_id !== undefined) {
    if (saved.watermark_id === 0 || 
        watermarkList.some(w => w.id === saved.watermark_id)) {
      formData.watermark_id = saved.watermark_id;
    } else {
      // 水印已失效，从记忆中删除
      const updated = { ...saved };
      delete updated.watermark_id;
      Mn("followProductFormMemory", JSON.stringify(updated));
    }
  }
};
```

### 8.10 店铺列表与水印列表获取

```javascript
// 获取店铺列表
const So = async() => {
  try {
    const res = await sn({
      path: "/api.chrome/shop/list",
      method: "GET"
    });
    if (res.code === 1 && Array.isArray(res.data)) {
      return res.data.map(shop => ({
        id: shop.id,
        name: shop.name,
        platform: shop.platform,
        status: shop.status
      }));
    }
    return [];
  } catch (error) {
    console.error("获取店铺列表失败:", error);
    return [];
  }
};

// 获取水印列表
const Go = async() => {
  try {
    const res = await sn({
      path: "/api.chrome/watermark/list",
      method: "GET"
    });
    if (res.code === 1 && Array.isArray(res.data)) {
      return [
        { id: 0, name: "无水印" },  // 默认选项
        ...res.data.map(wm => ({
          id: wm.id,
          name: wm.name,
          preview_url: wm.preview_url
        }))
      ];
    }
    return [{ id: 0, name: "无水印" }];
  } catch (error) {
    console.error("获取水印列表失败:", error);
    return [{ id: 0, name: "无水印" }];
  }
};
```

---

## 9. 核心模块六：定价与利润计算工具

### 9.1 功能概述

定价与利润计算工具帮助卖家快速计算商品利润，支持多种成本参数配置，包括采购成本、物流费用、平台佣金、广告费用等。

### 9.2 核心实现

```javascript
// 利润计算器URL构建函数
const eb = (ie = "calculate2") => {
  // 提取商品数据
  const Ve = document.querySelector("[data-sell-price]")?.dataset.sellPrice || "";
  const Ce = document.querySelector("[data-package-weight]")?.dataset.packageWeight || "";
  const ke = document.querySelector("[data-package-length]")?.dataset.packageLength || "";
  const Ae = document.querySelector("[data-package-width]")?.dataset.packageWidth || "";
  const $e = document.querySelector("[data-package-height]")?.dataset.packageHeight || "";
  
  // 获取RFBS费率
  const We = {};
  document.querySelectorAll("[data-rfbs-rate]").forEach(el => {
    const category = el.dataset.category;
    const rate = el.dataset.rfbsRate;
    if (category && rate) {
      We[category] = parseFloat(rate);
    }
  });
  
  // 获取分类ID
  const Ne = [];
  document.querySelectorAll("[data-category-id]").forEach(el => {
    const id = el.dataset.categoryId;
    if (id) Ne.push(parseInt(id));
  });
  
  // 构建URL参数
  const dt = new URLSearchParams({
    sell_price: Ve,
    package_weight: Ce,
    package_length: ke,
    package_width: Ae,
    package_height: $e,
    rfbs_rate: JSON.stringify(We),
    category_ids: JSON.stringify(Ne)
  });
  
  // 生成计算器URL
  $r.value = `${o.value}#/${ie}?${dt.toString()}`;
  cr.value = true;  // 显示抽屉
};

// 列表页利润计算器
const Ha = (ie, Ce) => {
  const ke = ie.sell_price || "";
  const Ae = ie.package_weight || "";
  const $e = ie.package_length || "";
  const We = ie.package_width || "";
  const Ne = ie.package_height || "";
  
  const dt = new URLSearchParams({
    sell_price: ke,
    package_weight: Ae,
    package_length: $e,
    package_width: We,
    package_height: Ne,
    rfbs_rate: JSON.stringify(Ce.rfbs_rate || {}),
    category_ids: JSON.stringify(Ce.category_ids || [])
  });
  
  const url = `${o.value}#/calculate2?${dt.toString()}`;
  window.open(url, "_blank");
};
```

### 9.3 利润计算公式

利润计算器内部使用以下公式：

```
毛利润 = 售价 - 采购成本 - 物流费用 - 平台佣金 - 广告费用 - 其他成本
净利润 = 毛利润 - 税费 - 退货损失
利润率 = (净利润 / 售价) × 100%

其中：
- 平台佣金 = 售价 × 佣金率（根据品类不同，通常3%-15%）
- 物流费用 = 重量 × 运费单价 + 包装费
- 广告费用 = 售价 × 广告费率（通常5%-20%）
- 退货损失 = 售价 × 退货率（通常2%-5%）
```

### 9.4 成本参数配置

```javascript
// 成本参数数据结构
const costParameters = {
  // 基础信息
  sell_price: 0,           // 售价
  purchase_price: 0,       // 采购价
  package_weight: 0,       // 包装重量(g)
  package_length: 0,       // 包装长度(cm)
  package_width: 0,        // 包装宽度(cm)
  package_height: 0,       // 包装高度(cm)
  
  // 物流成本
  shipping_fee: 0,         // 运费单价(元/kg)
  packaging_fee: 0,        // 包装费(元)
  
  // 平台费用
  commission_rate: 0,      // 佣金率(%)
  advertising_rate: 0,     // 广告费率(%)
  
  // 其他成本
  return_rate: 0,          // 退货率(%)
  tax_rate: 0,             // 税率(%)
  other_costs: 0           // 其他成本(元)
};
```

---

## 10. 核心模块七：收藏功能

### 10.1 功能概述

收藏功能允许用户收藏感兴趣的商品，便于后续快速访问和管理。支持批量收藏和自动收藏。

### 10.2 核心API调用

```javascript
// 收藏/取消收藏 API
const q = async(ie, Ce) => {
  try {
    return await sn({
      path: "/api.product.favorite/toggle",
      method: "POST",
      body: { 
        productInfo: ie,  // 商品信息对象
        status: Ce        // 1=收藏, 0=取消
      }
    });
  } catch {
    return { code: 0, msg: "收藏/取消收藏商品失败" };
  }
};

// 获取收藏SKU列表
const oe = async() => {
  try {
    const res = await sn({
      path: "/api.product.favorite/list",
      method: "GET"
    });
    if (res.code === 1 && Array.isArray(res.data)) {
      return res.data.map(item => item.sku);
    }
    return [];
  } catch {
    return [];
  }
};

// 详情页收藏切换
const ab = async(ie) => {
  const isFavorited = await checkFavorite(ie.sku);
  const newStatus = isFavorited ? 0 : 1;
  
  const res = await q(ie, newStatus);
  if (res.code === 1) {
    ge.success(newStatus ? "收藏成功" : "取消收藏成功");
    return true;
  } else {
    ge.error(res.msg || "操作失败");
    return false;
  }
};

// 自动收藏函数（批量）
const ib = async(products) => {
  const results = [];
  for (const product of products) {
    try {
      const res = await q(product, 1);
      results.push({
        sku: product.sku,
        success: res.code === 1,
        msg: res.msg
      });
      // 避免请求过快
      await new Promise(resolve => setTimeout(resolve, 500));
    } catch (error) {
      results.push({
        sku: product.sku,
        success: false,
        msg: error.message
      });
    }
  }
  return results;
};
```

### 10.3 收藏状态管理

```javascript
// 收藏状态响应式管理
const favoriteSkus = ref([]);
const isFavorite = (sku) => favoriteSkus.value.includes(sku);

// 初始化加载收藏列表
onMounted(async () => {
  favoriteSkus.value = await oe();
});

// 收藏按钮UI
const renderFavoriteButton = (product) => {
  const favorited = isFavorite(product.sku);
  return h('div', {
    class: ['favorite-btn', { favorited }],
    onClick: () => ab(product)
  }, [
    h('img', {
      src: favorited 
        ? chrome.runtime.getURL('assets/favorite-filled.png')
        : chrome.runtime.getURL('assets/favorite.png')
    }),
    h('span', favorited ? '已收藏' : '收藏')
  ]);
};
```

---

## 11. 核心模块八：1688搜同款与数据采集

### 11.1 功能概述

1688搜同款功能通过图片搜索技术，帮助用户在1688平台找到相似商品的供应商，支持批量采集商品数据。

### 11.2 核心实现

```javascript
// 1688找同款触发函数
const Qe = (ie) => {
  if (!ie) {
    ge.warning("加载中...请稍候");
    return;
  }
  Be.value = ie;  // Be 存储图片 URL
  fe.value = true; // fe 控制抽屉显示
};

// 构建1688搜同款URL
const build1688SearchUrl = (imageUrl) => {
  const baseUrl = "https://s.1688.com/selloffer/offer_search.htm";
  const params = new URLSearchParams({
    imageId: imageUrl,
    beginPage: "1",
    sortType: "book30"
  });
  return `${baseUrl}?${params.toString()}`;
};

// 打开1688搜同款抽屉
const open1688Drawer = (imageUrl) => {
  const url = build1688SearchUrl(imageUrl);
  
  // 创建iframe嵌入1688页面
  const iframe = document.createElement('iframe');
  iframe.src = url;
  iframe.style.cssText = `
    position: fixed;
    top: 0;
    right: 0;
    width: 500px;
    height: 100vh;
    border: none;
    box-shadow: -2px 0 10px rgba(0,0,0,0.1);
    z-index: 99999;
  `;
  
  document.body.appendChild(iframe);
  
  // 监听iframe加载完成
  iframe.onload = () => {
    console.log("1688搜同款页面加载完成");
  };
};
```

### 11.3 数据采集流程

```javascript
// 从1688页面采集商品数据
const collectFrom1688 = async (url) => {
  try {
    // 通过background.js代理请求
    const response = await sn({
      path: "/api.chrome/collect",
      method: "POST",
      body: {
        url: url,
        platform: "1688",
        collect_type: "full"  // 完整采集
      }
    });
    
    if (response.code === 1) {
      return {
        goods_id: response.data.goods_id,
        goods_name: response.data.goods_name,
        price: response.data.price,
        images: response.data.images,
        skus: response.data.skus,
        attributes: response.data.attributes,
        description: response.data.description,
        productPackInfo: response.data.productPackInfo
      };
    }
    return null;
  } catch (error) {
    console.error("采集1688商品失败:", error);
    return null;
  }
};

// 批量采集多个商品
const batchCollect = async (urls) => {
  const results = [];
  for (const url of urls) {
    const data = await collectFrom1688(url);
    if (data) {
      results.push(data);
    }
    // 避免请求过快
    await new Promise(resolve => setTimeout(resolve, 1000));
  }
  return results;
};
```

---

## 12. 核心模块九：图片数据提取

### 12.1 功能概述

图片数据提取功能从OZON商品页面提取商品图片URL，支持主图、副图、SKU图片等。

### 12.2 OZON API数据提取

```javascript
// 从OZON API提取商品图片
const ce = async (sku) => {
  try {
    // 调用OZON内部API获取商品数据
    const response = await fetch(
      `${window.location.origin}/api/entrypoint-api.bx/page/json/v2?url=/product/${sku}/`
    );
    const data = await response.json();
    
    // 解析图片数据
    const galleryKey = Object.keys(data.widgetStates || {}).find(
      key => key.startsWith("webGallery-")
    );
    
    const galleryData = galleryKey 
      ? JSON.parse(data.widgetStates[galleryKey]) 
      : null;
    
    // 提取图片URL
    const images = galleryData?.images?.map(img => img.src) || [];
    
    // 提取主图
    const mainImage = images[0] || null;
    
    // 提取SKU图片（如果有）
    const skuImages = [];
    if (galleryData?.skuImages) {
      galleryData.skuImages.forEach(skuImg => {
        skuImages.push({
          sku: skuImg.sku,
          url: skuImg.src
        });
      });
    }
    
    return {
      mainImage,
      images,
      skuImages,
      total: images.length
    };
  } catch (error) {
    console.error("提取图片失败:", error);
    return {
      mainImage: null,
      images: [],
      skuImages: [],
      total: 0
    };
  }
};

// 提取商品详情描述图片
const extractDescriptionImages = async (sku) => {
  try {
    const response = await fetch(
      `${window.location.origin}/api/entrypoint-api.bx/page/json/v2?url=/product/${sku}/`
    );
    const data = await response.json();
    
    // 查找描述组件
    const descKey = Object.keys(data.widgetStates || {}).find(
      key => key.startsWith("webDescription-")
    );
    
    const descData = descKey 
      ? JSON.parse(data.widgetStates[descKey]) 
      : null;
    
    // 从HTML中提取图片
    const html = descData?.html || "";
    const imgRegex = /<img[^>]+src="([^"]+)"/g;
    const images = [];
    let match;
    
    while ((match = imgRegex.exec(html)) !== null) {
      images.push(match[1]);
    }
    
    return images;
  } catch (error) {
    console.error("提取描述图片失败:", error);
    return [];
  }
};
```

### 12.3 图片数据缓存

```javascript
// 图片数据缓存管理
const imageCache = new Map();
const CACHE_TTL = 5 * 60 * 1000; // 5分钟

const getCachedImages = async (sku) => {
  const cached = imageCache.get(sku);
  if (cached && Date.now() - cached.timestamp < CACHE_TTL) {
    return cached.data;
  }
  
  const data = await ce(sku);
  imageCache.set(sku, {
    data,
    timestamp: Date.now()
  });
  
  return data;
};

// 清理过期缓存
const clearExpiredCache = () => {
  const now = Date.now();
  for (const [sku, cached] of imageCache.entries()) {
    if (now - cached.timestamp > CACHE_TTL) {
      imageCache.delete(sku);
    }
  }
};
```

---

## 13. 核心模块十：汇率转换与货币显示

### 13.1 功能概述

汇率转换功能支持多种货币显示和自动转换，包括人民币(CNY)、卢布(RUB)、美元(USD)、欧元(EUR)等。

### 13.2 汇率数据获取

```javascript
// 获取汇率列表
const fetchExchangeRates = async () => {
  try {
    const res = await sn({
      path: "/api.chrome/exchange_rate/list",
      method: "GET"
    });
    
    if (res.code === 1 && Array.isArray(res.data)) {
      return res.data.map(rate => ({
        from: rate.from_currency,
        to: rate.to_currency,
        rate: parseFloat(rate.exchange_rate),
        updated_at: rate.updated_at
      }));
    }
    return [];
  } catch (error) {
    console.error("获取汇率失败:", error);
    return [];
  }
};

// 汇率缓存
let exchangeRateCache = null;
let cacheTimestamp = 0;
const CACHE_DURATION = 60 * 60 * 1000; // 1小时

const getExchangeRate = async (from, to) => {
  // 检查缓存
  if (exchangeRateCache && Date.now() - cacheTimestamp < CACHE_DURATION) {
    const rate = exchangeRateCache.find(
      r => r.from === from && r.to === to
    );
    if (rate) return rate.rate;
  }
  
  // 重新获取
  exchangeRateCache = await fetchExchangeRates();
  cacheTimestamp = Date.now();
  
  const rate = exchangeRateCache.find(
    r => r.from === from && r.to === to
  );
  
  return rate ? rate.rate : null;
};
```

### 13.3 货币转换函数

```javascript
// 货币转换
const convertCurrency = async (amount, from, to) => {
  const rate = await getExchangeRate(from, to);
  if (!rate) {
    console.warn(`无法获取 ${from} 到 ${to} 的汇率`);
    return amount;
  }
  return amount * rate;
};

// 格式化货币显示
const formatCurrency = (amount, currency) => {
  const symbols = {
    CNY: "¥",
    RUB: "₽",
    USD: "$",
    EUR: "€",
    BYN: "Br",
    KZT: "₸"
  };
  
  const symbol = symbols[currency] || currency;
  const formatted = amount.toFixed(2).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  
  return `${symbol}${formatted}`;
};

// 响应式货币显示组件
const CurrencyDisplay = (props) => {
  const { amount, currency, showOriginal } = props;
  const [convertedAmount, setConvertedAmount] = useState(null);
  
  useEffect(() => {
    if (showOriginal) {
      setConvertedAmount(amount);
    } else {
      convertCurrency(amount, currency, "CNY").then(setConvertedAmount);
    }
  }, [amount, currency, showOriginal]);
  
  return h('span', { class: 'currency-display' }, [
    h('span', { class: 'amount' }, formatCurrency(convertedAmount, "CNY")),
    showOriginal && h('span', { class: 'original' }, 
      ` (${formatCurrency(amount, currency)})`
    )
  ]);
};
```

### 13.4 用户货币偏好

```javascript
// 获取用户货币偏好
const getUserCurrency = async () => {
  try {
    const currency = await Wn("ozonUserCurrency");
    return currency || "RUB";
  } catch {
    return "RUB";
  }
};

// 设置用户货币偏好
const setUserCurrency = async (currency) => {
  await Mn("ozonUserCurrency", currency);
};

// 货币符号映射
const currencySymbols = {
  CNY: "¥",
  RUB: "₽",
  USD: "$",
  EUR: "€",
  BYN: "Br",
  KZT: "₸"
};
```

---

## 14. 核心模块十一：Cookie绑定与安全机制

### 14.1 功能概述

Cookie绑定功能用于获取和验证OZON卖家的Cookie信息，确保API请求的合法性和安全性。

### 14.2 Cookie获取流程

```javascript
// 获取Cookie主函数
const db = (url) => new Promise((resolve) => {
  Zt.runtime.sendMessage({
    type: "GET_COOKIES",
    url: url
  }, (cookies) => {
    if (Zt.runtime.lastError) {
      console.error("获取cookie错误:", Zt.runtime.lastError);
      resolve([]);
      return;
    }
    resolve(cookies || []);
  });
});

// background.js中的Cookie获取处理
if (request.type === "GET_COOKIES") {
  (async () => {
    try {
      let cookies = await chrome.cookies.getAll({
        url: request.url,
        domain: request.domain,
        name: request.name,
        path: request.path,
        secure: request.secure,
        session: request.session,
        storeId: request.storeId
      });
      
      // 如果没找到abt_data，尝试获取分区Cookie
      if (cookies.length === 0 || !cookies.find(c => c.name === "abt_data")) {
        try {
          const urlObj = new URL(request.url);
          const topLevelSite = `${urlObj.protocol}//${
            urlObj.hostname
              .replace("www.", "")
              .replace("seller.", "")
          }`;
          
          const partitionedCookies = await chrome.cookies.getAll({
            url: request.url,
            name: request.name || "abt_data",
            partitionKey: { topLevelSite }
          });
          
          cookies = [...cookies, ...partitionedCookies];
        } catch (e) {
          console.log("获取分区cookie失败:", e);
        }
      }
      
      sendResponse(cookies);
    } catch (error) {
      console.error("获取cookie失败:", error);
      sendResponse([]);
    }
  })();
  return true;
}
```

### 14.3 公司ID获取与缓存

```javascript
// 获取Ozon公司ID
const mb = async () => {
  // 检查缓存
  const cached = await Wn("ozon_company_id");
  if (cached) {
    return cached;
  }
  
  // 从Cookie中获取
  const cookies = await db("https://seller.ozon.ru");
  const companyCookie = cookies.find(c => c.name === "sc_company_id");
  
  if (companyCookie) {
    const companyId = companyCookie.value;
    // 缓存到localStorage
    await Mn("ozon_company_id", companyId);
    return companyId;
  }
  
  return null;
};

// 清除公司ID缓存
const gb = async () => {
  await bP("ozon_company_id");
};

// 验证公司ID有效性
const validateCompanyId = async (companyId) => {
  try {
    const res = await sn({
      path: "/api.chrome/check_data",
      method: "POST",
      body: { company_id: companyId }
    });
    return res.code === 1;
  } catch {
    return false;
  }
};
```

### 14.4 Cookie安全验证

```javascript
// Cookie完整性检查
const validateCookies = (cookies) => {
  const requiredCookies = [
    "abt_data",      // 认证Token
    "sc_company_id", // 公司ID
    "__Secure-token" // 安全Token
  ];
  
  const cookieNames = cookies.map(c => c.name);
  const missing = requiredCookies.filter(
    name => !cookieNames.includes(name)
  );
  
  if (missing.length > 0) {
    console.warn("缺少必要的Cookie:", missing);
    return false;
  }
  
  return true;
};

// Cookie过期检查
const checkCookieExpiry = (cookies) => {
  const now = Date.now() / 1000;
  
  for (const cookie of cookies) {
    if (cookie.expirationDate && cookie.expirationDate < now) {
      console.warn(`Cookie ${cookie.name} 已过期`);
      return false;
    }
  }
  
  return true;
};
```

---

## 15. 核心模块十二：数据加密与传输安全

### 15.1 功能概述

数据加密模块使用Web Crypto API实现AES-CBC加密和HMAC-SHA256签名，确保数据在传输过程中的安全性。

### 15.2 加密流程

```javascript
// 完整加密流程
const bb = async (data) => {
  try {
    // 1. 生成随机密钥
    const aesKey = await $P();
    const hmacKey = await _P();
    
    // 2. 压缩数据
    const compressed = await PP(JSON.stringify(data));
    
    // 3. AES-CBC加密
    const encrypted = await EP(compressed, aesKey);
    
    // 4. HMAC-SHA256签名
    const signature = await OP(encrypted, hmacKey);
    
    // 5. 返回加密结果
    return {
      encrypted_data: arrayBufferToBase64(encrypted),
      signature: arrayBufferToBase64(signature),
      nonce: arrayBufferToBase64(aesKey.iv),
      compressed_size: compressed.byteLength,
      original_size: JSON.stringify(data).length,
      compression_ratio: (compressed.byteLength / JSON.stringify(data).length * 100).toFixed(2),
      processing_time: Date.now() - startTime
    };
  } catch (error) {
    console.error("加密失败:", error);
    throw new Error("数据加密失败");
  }
};

// 加密并上传数据
const yb = async (data, sku, type) => {
  try {
    const encrypted = await bb(data);
    
    const res = await sn({
      path: "/api.chrome/upload_encrypted",
      method: "POST",
      body: {
        sku: sku,
        type: type,
        ...encrypted
      }
    });
    
    return res.code === 1;
  } catch (error) {
    console.error("加密上传失败:", error);
    return false;
  }
};
```

### 15.3 AES-CBC加密实现

```javascript
// AES-CBC加密
const EP = async (data, keyInfo) => {
  const iv = keyInfo.iv;
  const key = await crypto.subtle.importKey(
    "raw",
    keyInfo.key,
    { name: "AES-CBC" },
    false,
    ["encrypt"]
  );
  
  const encrypted = await crypto.subtle.encrypt(
    { name: "AES-CBC", iv: iv },
    key,
    data
  );
  
  return encrypted;
};

// 生成AES密钥
const $P = async () => {
  const key = await crypto.subtle.generateKey(
    { name: "AES-CBC", length: 256 },
    true,
    ["encrypt", "decrypt"]
  );
  
  const exported = await crypto.subtle.exportKey("raw", key);
  const iv = crypto.getRandomValues(new Uint8Array(16));
  
  return {
    key: exported,
    iv: iv
  };
};
```

### 15.4 HMAC-SHA256签名

```javascript
// HMAC-SHA256签名
const OP = async (data, keyInfo) => {
  const key = await crypto.subtle.importKey(
    "raw",
    keyInfo.key,
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"]
  );
  
  const signature = await crypto.subtle.sign(
    "HMAC",
    key,
    data
  );
  
  return signature;
};

// 生成HMAC密钥
const _P = async () => {
  const key = await crypto.subtle.generateKey(
    { name: "HMAC", hash: "SHA-256", length: 256 },
    true,
    ["sign", "verify"]
  );
  
  const exported = await crypto.subtle.exportKey("raw", key);
  return { key: exported };
};
```

### 15.5 Gzip压缩

```javascript
// Gzip压缩
const PP = async (data) => {
  const stream = new CompressionStream("gzip");
  const writer = stream.writable.getWriter();
  const encoder = new TextEncoder();
  
  writer.write(encoder.encode(data));
  writer.close();
  
  const reader = stream.readable.getReader();
  const chunks = [];
  let totalLength = 0;
  
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks.push(value);
    totalLength += value.length;
  }
  
  const result = new Uint8Array(totalLength);
  let offset = 0;
  for (const chunk of chunks) {
    result.set(chunk, offset);
    offset += chunk.length;
  }
  
  return result;
};
```

### 15.6 辅助函数

```javascript
// ArrayBuffer转Base64
const arrayBufferToBase64 = (buffer) => {
  const bytes = new Uint8Array(buffer);
  let binary = "";
  for (let i = 0; i < bytes.byteLength; i++) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary);
};

// Base64转ArrayBuffer
const base64ToArrayBuffer = (base64) => {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes.buffer;
};
```

---

## 16. 核心模块十三：UI渲染与Shadow DOM隔离

### 16.1 功能概述

使用Shadow DOM技术隔离插件UI与页面样式，确保插件界面不受页面CSS影响。

### 16.2 Shadow DOM注入

```javascript
// 创建Shadow Root
const createShadowRoot = () => {
  // 创建宿主元素
  const host = document.createElement("div");
  host.id = "maozi-erp-host";
  host.style.cssText = `
    position: fixed;
    top: 0;
    left: 0;
    width: 0;
    height: 0;
    z-index: 999999;
    pointer-events: none;
  `;
  
  document.body.appendChild(host);
  
  // 创建Shadow Root
  const shadow = host.attachShadow({ mode: "closed" });
  
  // 注入样式
  const style = document.createElement("style");
  style.textContent = contentCSS; // 从content.css加载
  shadow.appendChild(style);
  
  // 创建UI容器
  const container = document.createElement("div");
  container.id = "maozi-erp-ui";
  container.style.pointerEvents = "auto";
  shadow.appendChild(container);
  
  return { host, shadow, container };
};

// Vue应用挂载
const mountVueApp = (container) => {
  const app = createApp({
    setup() {
      // Vue组件逻辑
      return () => h(AppComponent);
    }
  });
  
  // 注册Ant Design Vue组件
  app.use(Antd);
  
  app.mount(container);
  
  return app;
};
```

### 16.3 MutationObserver监听

```javascript
// 监听DOM变化
const observeDOMChanges = () => {
  const observer = new MutationObserver((mutations) => {
    for (const mutation of mutations) {
      if (mutation.type === "childList") {
        // 检测商品数据变化
        const productData = extractProductData();
        if (productData) {
          updateUI(productData);
        }
      }
    }
  });
  
  observer.observe(document.body, {
    childList: true,
    subtree: true
  });
  
  return observer;
};

// 监听URL变化（SPA路由）
const observeURLChanges = () => {
  let lastUrl = window.location.href;
  
  const checkURL = () => {
    const currentUrl = window.location.href;
    if (currentUrl !== lastUrl) {
      lastUrl = currentUrl;
      onURLChange(currentUrl);
    }
    requestAnimationFrame(checkURL);
  };
  
  requestAnimationFrame(checkURL);
};
```

### 16.4 UI组件示例

```javascript
// 数据面板组件
const DataPanel = {
  setup() {
    const productData = ref(null);
    const loading = ref(false);
    
    onMounted(async () => {
      loading.value = true;
      productData.value = await fetchProductData();
      loading.value = false;
    });
    
    return () => h('div', { class: 'data-panel' }, [
      loading.value 
        ? h('div', { class: 'loading' }, '加载中...')
        : h('div', { class: 'content' }, [
            h('h3', productData.value?.title),
            h('div', { class: 'price' }, 
              formatCurrency(productData.value?.price, "RUB")
            ),
            h('div', { class: 'actions' }, [
              h('button', { 
                onClick: () => followProduct(productData.value)
              }, '一键上架'),
              h('button', {
                onClick: () => search1688(productData.value)
              }, '1688搜同款')
            ])
          ])
    ]);
  }
};
```

---

## 17. 核心模块十四：Popup界面与登录认证

### 17.1 功能概述

Popup界面提供登录入口、用户信息展示、快捷功能等功能。

### 17.2 Popup界面结构

```html
<!-- popup.html -->
<!DOCTYPE html>
<html>
<head>
  <meta charset="UTF-8">
  <link rel="stylesheet" href="assets/popup-FvxDlewW.css">
</head>
<body>
  <div id="app"></div>
  <script type="module" src="chunks/popup-CyigLZrt.js"></script>
</body>
</html>
```

### 17.3 登录认证流程

```javascript
// Popup中的登录逻辑
const login = async (code) => {
  try {
    const res = await sn({
      path: "/api.auth/login",
      method: "POST",
      body: { code: code }
    });
    
    if (res.code === 1) {
      // 保存Token
      await Mn("maozierp-token", res.data.token);
      
      // 更新登录状态
      await Mn("isLogin", true);
      
      // 广播登录状态
      Zt.runtime.sendMessage({
        type: "UPDATE_LOGIN_STATUS",
        status: true
      });
      
      return true;
    }
    return false;
  } catch (error) {
    console.error("登录失败:", error);
    return false;
  }
};

// 检查登录状态
const checkLogin = async () => {
  const token = await Wn("maozierp-token");
  const isLogin = await Wn("isLogin");
  
  if (!token || !isLogin) {
    return false;
  }
  
  // 验证Token有效性
  try {
    const res = await sn({
      path: "/api.auth/check",
      method: "GET"
    });
    return res.code === 1;
  } catch {
    return false;
  }
};

// 登出
const logout = async () => {
  await bP("maozierp-token");
  await bP("isLogin");
  
  Zt.runtime.sendMessage({
    type: "UPDATE_LOGIN_STATUS",
    status: false
  });
};
```

### 17.4 Popup UI组件

```javascript
// Popup主组件
const PopupApp = {
  setup() {
    const isLogin = ref(false);
    const userInfo = ref(null);
    
    onMounted(async () => {
      isLogin.value = await checkLogin();
      if (isLogin.value) {
        userInfo.value = await fetchUserInfo();
      }
    });
    
    const handleLogin = async (code) => {
      const success = await login(code);
      if (success) {
        isLogin.value = true;
        userInfo.value = await fetchUserInfo();
      }
    };
    
    const handleLogout = async () => {
      await logout();
      isLogin.value = false;
      userInfo.value = null;
    };
    
    return () => h('div', { class: 'popup-container' }, [
      isLogin.value
        ? h('div', { class: 'user-info' }, [
            h('img', { src: userInfo.value?.avatar }),
            h('span', userInfo.value?.username),
            h('button', { onClick: handleLogout }, '登出')
          ])
        : h('div', { class: 'login-form' }, [
            h('input', { 
              placeholder: '请输入验证码',
              onInput: (e) => { code = e.target.value }
            }),
            h('button', { onClick: () => handleLogin(code) }, '登录')
          ])
    ]);
  }
};
```

---

## 18. 错误处理与重试机制

### 18.1 全局错误处理

```javascript
// 全局错误捕获
window.addEventListener('error', (event) => {
  console.error('全局错误:', event.error);
  reportError({
    type: 'uncaught_error',
    message: event.error?.message,
    stack: event.error?.stack,
    url: window.location.href
  });
});

window.addEventListener('unhandledrejection', (event) => {
  console.error('未处理的Promise拒绝:', event.reason);
  reportError({
    type: 'unhandled_rejection',
    message: event.reason?.message,
    stack: event.reason?.stack
  });
});

// 错误上报
const reportError = async (errorInfo) => {
  try {
    await sn({
      path: "/api.chrome/error/report",
      method: "POST",
      body: {
        ...errorInfo,
        timestamp: Date.now(),
        userAgent: navigator.userAgent,
        pluginVersion: "3.0.9"
      }
    });
  } catch (e) {
    console.error("上报错误失败:", e);
  }
};
```

### 18.2 API请求重试机制

```javascript
// 带重试的API请求
const requestWithRetry = async (config, maxRetries = 3) => {
  let lastError;
  
  for (let i = 0; i < maxRetries; i++) {
    try {
      const res = await sn(config);
      
      // 成功
      if (res.code === 1) {
        return res;
      }
      
      // Token失效，不重试
      if (res.code === -1) {
        throw new Error("TOKEN_EXPIRED");
      }
      
      // 其他错误，记录并重试
      lastError = new Error(res.msg || "请求失败");
      
      // 指数退避
      if (i < maxRetries - 1) {
        await new Promise(resolve => 
          setTimeout(resolve, Math.pow(2, i) * 1000)
        );
      }
    } catch (error) {
      lastError = error;
      
      // 网络错误，重试
      if (error.message.includes("network") || 
          error.message.includes("fetch")) {
        if (i < maxRetries - 1) {
          await new Promise(resolve => 
            setTimeout(resolve, Math.pow(2, i) * 1000)
          );
          continue;
        }
      }
      
      // 其他错误，抛出
      throw error;
    }
  }
  
  throw lastError;
};
```

### 18.3 跨Tab通信错误处理

```javascript
// 跨Tab请求错误处理
const crossTabRequestWithErrorHandling = async (sku, apiType) => {
  try {
    // 检查seller Tab
    const sellerCheck = await hb();
    if (!sellerCheck.hasSellerTab) {
      throw new Error("NO_SELLER_TAB");
    }
    
    // 检查公司ID
    const companyId = await mb();
    if (!companyId) {
      throw new Error("NO_COMPANY_ID");
    }
    
    // 发送请求
    const result = await Zc(sku, apiType);
    
    if (!result.success) {
      if (result.error === "NO_SELLER_TAB") {
        throw new Error("SELLER_TAB_CLOSED");
      }
      if (result.error === "TAB_COMMUNICATION_FAILED") {
        throw new Error("COMMUNICATION_ERROR");
      }
      throw new Error(result.error || "请求失败");
    }
    
    return result;
  } catch (error) {
    // 根据错误类型提供不同提示
    if (error.message === "NO_SELLER_TAB") {
      ge.warning("请先打开 seller.ozon.ru 页面");
    } else if (error.message === "NO_COMPANY_ID") {
      ge.warning("无法获取Ozon公司ID，请刷新seller.ozon.ru页面");
    } else if (error.message === "SELLER_TAB_CLOSED") {
      ge.warning("seller.ozon.ru页面已关闭，请重新打开");
    } else if (error.message === "COMMUNICATION_ERROR") {
      ge.warning("与seller.ozon.ru通信失败，请刷新该页面后重试");
    } else {
      ge.error(error.message || "请求失败");
    }
    
    throw error;
  }
};
```

### 18.4 数据验证与容错

```javascript
// 数据验证
const validateProductData = (data) => {
  const required = ['sku', 'title', 'price'];
  const missing = required.filter(key => !data[key]);
  
  if (missing.length > 0) {
    console.warn("缺少必要字段:", missing);
    return false;
  }
  
  // 价格验证
  if (isNaN(parseFloat(data.price))) {
    console.warn("价格格式无效:", data.price);
    return false;
  }
  
  return true;
};

// 容错处理
const safeParseJSON = (str, defaultValue = null) => {
  try {
    return JSON.parse(str);
  } catch {
    return defaultValue;
  }
};

const safeGetNested = (obj, path, defaultValue = undefined) => {
  try {
    return path.split('.').reduce((o, key) => o?.[key], obj) ?? defaultValue;
  } catch {
    return defaultValue;
  }
};
```

---

## 19. 性能优化策略与缓存机制

### 19.1 数据缓存策略

```javascript
// 多级缓存系统
class CacheManager {
  constructor() {
    this.memoryCache = new Map();
    this.storageCache = new Map();
    this.ttl = new Map();
  }
  
  // 内存缓存（5分钟）
  setMemory(key, value, ttl = 5 * 60 * 1000) {
    this.memoryCache.set(key, value);
    this.ttl.set(key, Date.now() + ttl);
  }
  
  getMemory(key) {
    const expiry = this.ttl.get(key);
    if (expiry && Date.now() > expiry) {
      this.memoryCache.delete(key);
      this.ttl.delete(key);
      return null;
    }
    return this.memoryCache.get(key);
  }
  
  // 持久化缓存（1小时）
  async setStorage(key, value, ttl = 60 * 60 * 1000) {
    await Mn(`cache_${key}`, {
      data: value,
      expiry: Date.now() + ttl
    });
  }
  
  async getStorage(key) {
    const cached = await Wn(`cache_${key}`);
    if (!cached) return null;
    
    if (Date.now() > cached.expiry) {
      await bP(`cache_${key}`);
      return null;
    }
    
    return cached.data;
  }
  
  // 清理过期缓存
  async cleanup() {
    const now = Date.now();
    
    // 清理内存缓存
    for (const [key, expiry] of this.ttl.entries()) {
      if (now > expiry) {
        this.memoryCache.delete(key);
        this.ttl.delete(key);
      }
    }
  }
}

const cacheManager = new CacheManager();
```

### 19.2 请求优化

```javascript
// 请求去重
const pendingRequests = new Map();

const deduplicatedRequest = async (key, requestFn) => {
  // 如果已有相同请求在进行中，等待其结果
  if (pendingRequests.has(key)) {
    return pendingRequests.get(key);
  }
  
  const promise = requestFn().finally(() => {
    pendingRequests.delete(key);
  });
  
  pendingRequests.set(key, promise);
  return promise;
};

// 请求节流
const throttleRequest = (fn, delay = 1000) => {
  let lastCall = 0;
  
  return async (...args) => {
    const now = Date.now();
    if (now - lastCall < delay) {
      await new Promise(resolve => 
        setTimeout(resolve, delay - (now - lastCall))
      );
    }
    lastCall = Date.now();
    return fn(...args);
  };
};
```

### 19.3 DOM渲染优化

```javascript
// 虚拟滚动（大数据列表）
const VirtualList = {
  props: ['items', 'itemHeight'],
  setup(props) {
    const containerHeight = 400;
    const scrollTop = ref(0);
    
    const visibleRange = computed(() => {
      const start = Math.floor(scrollTop.value / props.itemHeight);
      const end = Math.ceil(
        (scrollTop.value + containerHeight) / props.itemHeight
      );
      return { start, end };
    });
    
    const visibleItems = computed(() => {
      const { start, end } = visibleRange.value;
      return props.items.slice(start, end);
    });
    
    const totalHeight = computed(() => 
      props.items.length * props.itemHeight
    );
    
    const offsetY = computed(() => 
      visibleRange.value.start * props.itemHeight
    );
    
    return () => h('div', {
      class: 'virtual-list',
      style: { height: `${containerHeight}px`, overflow: 'auto' },
      onScroll: (e) => { scrollTop.value = e.target.scrollTop }
    }, [
      h('div', {
        style: { 
          height: `${totalHeight.value}px`,
          position: 'relative'
        }
      }, [
        h('div', {
          style: {
            transform: `translateY(${offsetY.value}px)`
          }
        }, visibleItems.value.map(item => 
          h('div', {
            class: 'list-item',
            style: { height: `${props.itemHeight}px` }
          }, item.title)
        ))
      ])
    ]);
  }
};
```

### 19.4 图片懒加载

```javascript
// 图片懒加载
const lazyLoadImages = () => {
  const observer = new IntersectionObserver((entries) => {
    entries.forEach(entry => {
      if (entry.isIntersecting) {
        const img = entry.target;
        const src = img.dataset.src;
        
        if (src) {
          img.src = src;
          img.removeAttribute('data-src');
          observer.unobserve(img);
        }
      }
    });
  }, {
    rootMargin: '50px 0px',
    threshold: 0.01
  });
  
  document.querySelectorAll('img[data-src]').forEach(img => {
    observer.observe(img);
  });
};
```

### 19.5 数据压缩

```javascript
// 大数据压缩传输
const compressData = async (data) => {
  const json = JSON.stringify(data);
  const encoder = new TextEncoder();
  const encoded = encoder.encode(json);
  
  // 使用CompressionStream压缩
  const stream = new CompressionStream('gzip');
  const writer = stream.writable.getWriter();
  writer.write(encoded);
  writer.close();
  
  const reader = stream.readable.getReader();
  const chunks = [];
  let totalLength = 0;
  
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks.push(value);
    totalLength += value.length;
  }
  
  const compressed = new Uint8Array(totalLength);
  let offset = 0;
  for (const chunk of chunks) {
    compressed.set(chunk, offset);
    offset += chunk.length;
  }
  
  return {
    data: compressed,
    originalSize: json.length,
    compressedSize: totalLength,
    ratio: (totalLength / json.length * 100).toFixed(2)
  };
};
```

---

## 20. API接口完整清单

### 20.1 MaoziERP API

| 接口路径 | 方法 | 功能 | 参数 |
|---------|------|------|------|
| `/api.auth/login` | POST | 登录 | `{code}` |
| `/api.auth/check` | GET | 检查登录状态 | - |
| `/api.product.favorite/toggle` | POST | 收藏/取消收藏 | `{productInfo, status}` |
| `/api.product.favorite/list` | GET | 获取收藏列表 | - |
| `/api.chrome/shop/list` | GET | 获取店铺列表 | - |
| `/api.chrome/watermark/list` | GET | 获取水印列表 | - |
| `/api.chrome/sku3` | GET | 获取商品基础数据 | `{sku}` |
| `/api.chrome/collect` | POST | 采集商品数据 | `{url, platform, collect_type}` |
| `/api.chrome/check_data` | POST | 验证公司ID | `{company_id}` |
| `/api.chrome/exchange_rate/list` | GET | 获取汇率列表 | - |
| `/api.chrome/upload_encrypted` | POST | 上传加密数据 | `{sku, type, encrypted_data, signature, ...}` |
| `/api.chrome/error/report` | POST | 上报错误 | `{type, message, stack, ...}` |
| `/api.selection.follow/import` | POST | 批量导入跟卖 | `{products}` |
| `/api.product.follow/create` | POST | 创建上架任务 | `{formData}` |
| `/api.product.follow/edit` | POST | 编辑上架任务 | `{taskId, formData}` |

### 20.2 OZON Seller API（跨Tab调用）

| 接口路径 | 方法 | 功能 |
|---------|------|------|
| `/api/seller-analytics/what_to_sell` | POST | 获取商品分析数据 |
| `/api/v1/search-variant-model` | POST | 搜索变体模型 |
| `/api/v1/create-bundle-by-variant-id` | POST | 创建捆绑销售 |
| `/api/v1/search-sku-base` | POST | 搜索SKU基础信息 |
| `/api/entrypoint-api.bx/page/json/v2` | GET | 获取商品页面数据 |
| `/api/site/seller-prototype` | GET | 获取卖家原型数据 |

---

## 21. Chrome Extension API使用清单

| API | 用途 | 所在文件 |
|-----|------|----------|
| `runtime.sendMessage` | 跨进程通信 | content.js, background.js |
| `runtime.onMessage` | 监听消息 | background.js |
| `runtime.getURL` | 获取扩展资源URL | content.js |
| `tabs.query` | 查询标签页 | background.js |
| `tabs.sendMessage` | 向标签页发送消息 | background.js |
| `tabs.create` | 创建新标签页 | background.js |
| `tabs.reload` | 刷新标签页 | background.js |
| `cookies.getAll` | 获取Cookie | background.js |
| `storage.local.get` | 读取本地存储 | content.js, background.js |
| `storage.local.set` | 写入本地存储 | content.js, background.js |
| `storage.local.remove` | 删除本地存储 | content.js, background.js |
| `scripting.executeScript` | 执行脚本 | background.js |
| `declarativeNetRequest.updateDynamicRules` | 更新网络规则 | background.js |

---

## 22. 数据模型完整定义

### 22.1 商品数据模型

```javascript
// 商品基础信息
const ProductInfo = {
  sku: String,              // SKU编号
  title: String,            // 商品标题
  price: Number,            // 售价
  old_price: Number,        // 划线价
  brand: String,            // 品牌
  category: String,         // 分类
  images: Array<String>,    // 图片URL列表
  main_image: String,       // 主图URL
  description: String,      // 描述
  package_weight: Number,   // 包装重量(g)
  package_length: Number,   // 包装长度(cm)
  package_width: Number,    // 包装宽度(cm)
  package_height: Number    // 包装高度(cm)
};

// 商品分析数据
const ProductAnalytics = {
  sku: String,
  soldSum: Number,              // 总销量
  sum_gmv: Number,              // 总销售额
  qtyViewPdp: Number,           // 详情页浏览量
  custom_click_rate: Number,    // 点击率
  nullableRedemptionRate: Number, // 赎回率
  nullableCreateDate: String,   // 创建日期
  category1Id: Number,          // 一级分类ID
  category2Id: Number,          // 二级分类ID
  category3Id: Number,          // 三级分类ID
  brand: String                 // 品牌
};
```

### 22.2 上架表单数据模型

```javascript
const FollowProductForm = {
  shop_ids: Array<Number>,      // 店铺ID列表
  brand: String,                // 品牌
  image_order: String,          // 图片顺序
  follow_type: String,          // 上架方式
  watermark_id: Number,         // 水印ID
  offer_id: String,             // 货号
  sell_price: Number,           // 售价
  old_price: Number,            // 划线价
  package_weight: Number,       // 包装重量
  package_length: Number,       // 包装长度
  package_width: Number,        // 包装宽度
  package_height: Number,       // 包装高度
  custom_barcode: String,       // 自定义条形码
  searchable_text: String,      // 搜索文本
  floating_price: Number,       // 浮动价格
  custom_dimensions: Boolean    // 自定义尺寸
};
```

### 22.3 加密数据模型

```javascript
const EncryptedData = {
  encrypted_data: String,       // Base64编码的加密数据
  signature: String,            // Base64编码的签名
  nonce: String,                // Base64编码的IV
  compressed_size: Number,      // 压缩后大小
  original_size: Number,        // 原始大小
  compression_ratio: String,    // 压缩率
  processing_time: Number       // 处理时间(ms)
};
```

---

## 23. 关键流程图

### 23.1 商品数据获取流程

```
用户访问OZON商品页
        ↓
content.js检测URL
        ↓
注入Shadow DOM UI
        ↓
跨Tab通信检查seller.ozon.ru
        ↓
发送API请求到seller.ozon.ru
        ↓
seller.ozon.ru执行OZON API
        ↓
返回商品数据
        ↓
content.js处理数据
        ↓
渲染到数据面板
```

### 23.2 一键上架流程

```
用户点击"一键上架"
        ↓
弹出FollowProductModal
        ↓
恢复表单记忆
        ↓
用户填写表单
        ↓
表单验证
        ↓
提交到MaoziERP API
        ↓
创建上架任务
        ↓
显示成功提示
        ↓
保存表单记忆
```

### 23.3 数据加密上传流程

```
获取商品数据
        ↓
Gzip压缩
        ↓
生成AES密钥
        ↓
AES-CBC加密
        ↓
生成HMAC密钥
        ↓
HMAC-SHA256签名
        ↓
Base64编码
        ↓
上传到MaoziERP
        ↓
缓存到本地
```

---

## 24. 附录

### 24.1 常用工具函数

```javascript
// 格式化数字
const formatNumber = (num) => {
  return num.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
};

// 防抖
const debounce = (fn, delay = 300) => {
  let timer;
  return (...args) => {
    clearTimeout(timer);
    timer = setTimeout(() => fn(...args), delay);
  };
};

// 节流
const throttle = (fn, delay = 300) => {
  let lastCall = 0;
  return (...args) => {
    const now = Date.now();
    if (now - lastCall >= delay) {
      lastCall = now;
      return fn(...args);
    }
  };
};

// 深拷贝
const deepClone = (obj) => {
  return JSON.parse(JSON.stringify(obj));
};

// 生成UUID
const generateUUID = () => {
  return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, c => {
    const r = Math.random() * 16 | 0;
    const v = c === 'x' ? r : (r & 0x3 | 0x8);
    return v.toString(16);
  });
};
```

### 24.2 常见问题与解决方案

| 问题 | 原因 | 解决方案 |
|------|------|----------|
| 跨Tab通信失败 | seller.ozon.ru未打开或已关闭 | 提示用户打开seller.ozon.ru页面 |
| 获取公司ID失败 | Cookie失效或未登录 | 提示用户刷新seller.ozon.ru页面 |
| 图片加载失败 | CORS限制或图片URL失效 | 使用background.js代理请求 |
| 数据面板不显示 | Shadow DOM注入失败 | 检查CSP设置和DOM结构 |
| 登录状态丢失 | Token过期或存储失败 | 重新登录并检查storage权限 |

### 24.3 开发调试技巧

```javascript
// 启用调试模式
const DEBUG = true;

// 调试日志
const debugLog = (...args) => {
  if (DEBUG) {
    console.log('[毛子ERP]', ...args);
  }
};

// 查看扩展存储
chrome.storage.local.get(null, data => {
  console.table(data);
});

// 测试跨Tab通信
chrome.runtime.sendMessage({
  type: "TEST_SELLER_TAB_COMMUNICATION"
}, response => {
  console.log('通信测试结果:', response);
});
```

---

**文档完成日期**: 2026-07-19  
**分析版本**: 3.0.9  
**文档状态**: 完整版

本文档涵盖了毛子ERP插件的所有核心功能实现细节，可作为完整复刻该插件的技术依据。
