# Ozon 卖家后台（Lotmi seller-ui）登录态发布接口探测

> 路线 B 前置产出 · 探测日期 2026-12-14 · 状态：**部分完成（浏览器链路已验证，写接口请求体待抓包）**

## 一、浏览器链路（已实测验证）

| 项 | 结论 | 证据 |
|---|---|---|
| ego-browser CLI | 可用，v0.6.4.33，chromium 158 | `ego-browser --version` |
| SDK `taskSpace` | 可用，新版 API（`ego.createTaskSpace` / `listProfiles`） | stdin 注入探测 |
| 后端服务 | 运行中，`127.0.0.1:8000` | lsof PID 39742 |
| 登录 profile | **Profile 1（Marvin，isDefault=true）已登录卖家后台**；Default/Profile 2/3/4 均未登录（跳 `registration/signin`） | 逐 profile 打开 add 页 + 等待 3.5s 读 URL/表单/正文 |
| 当前配置 | `browser.egolite_profile_id=""`（空→用默认 Profile 1，正好已登录）；`ozon_catalog_sync` 无配置→走代码默认 `seller_url=https://seller.lotmi-market.com/app/products/add/general-info`、`company_id=6191197` | app_config 表 + service.rs:66-67 |
| Seller API 凭证 | 全部为空（has_api_key/client_id/session_cookie=false）——**印证 cookie 路线必要性** | `/api/config` |

**结论**：ego-lite 用 Profile 1 可稳定打开已登录卖家后台，具备在页面内 fetch 后台接口的登录态前提。

## 二、创建商品接口族（从前端 bundle 静态提取，已定位）

前端 bundle（gzip，需解压）来源：
- `https://st-20.ozonstatic.cn/s3/seller-ui-static/products/releases/release-vwc-1571-3aa93e77/app.js`（2.19MB，商品模块）
- `https://st-20.ozonstatic.cn/s3/seller-ui-static/seller-ui/releases/release-slr-9030-151ae406/js/app.37cf1771.js`（0.74MB，主应用）

请求封装统一为 `(0,o.RE)({...e, method:"POST", url:"<路径>"}, t)`，`e` 为额外配置（含 headers），`t` 为请求体；路径由运行时拼 `/api/` 前缀（已知 `v1/seller-tree/...` 实际请求为 `/api/v1/seller-tree/...`）。

### 候选接口（按相关度）

| 接口路径 | 推断用途 | 相关度 |
|---|---|---|
| `site/product-import/task/create` | 创建商品导入任务 | ★★★ 最接近批量创建 |
| `site/product-import/product-offers` | 提交商品 offers（导入明细） | ★★★ |
| `site/seller-product-grid/grid/v1/draft/create/by-category` | 按类目创建商品草稿 | ★★★ 单条创建主路径 |
| `site/seller-product-grid/draft/create/by-task-id` / `by-template` | 由任务/模板创建草稿 | ★★ |
| `site/seller-product-grid/draft/update-items` | 更新草稿商品项（填标题/价格/属性/图片） | ★★★ |
| `site/seller-product-grid/draft/validate` | 校验草稿 | ★★ |
| `site/seller-product-grid/v1/draft/upload` | 上传草稿（发布） | ★★★ |
| `site/seller-product-grid/template/create/by-draft-id` | 草稿转模板 | ★ |
| `site/products-xls-parser/parse` / `upload-form/product-xls` / `conversion/convert-to-ozon-table` | XLS 上传解析链路 | ★★（与现有模板思路契合） |
| `product-service/category/attributes/with-dictionary-value(/v2)` | 类目属性+字典值 | ★★（替代 Seller API schema） |
| `product-service/desc-category/dictionary-values/search` | 字典值搜索 | ★★ |

### 鉴权头（从已知可工作探针反推）

```
content-type: application/json
x-o3-company-id: 6191197
x-o3-app-name: seller-ui
x-o3-language: ru | zh-CN
x-o3-page-type: products-other
x-app-type: lotmi_sc
```
（来源：`fetch_seller_tree.js` / `fetch_ozon_attrs.js`，已生产验证）

## 三、仍缺的关键信息（需抓包）

写接口的**请求体 schema** 无法靠静态 bundle 分析 100% 还原（构造函数在 vendor chunk，字段由页面状态拼装）。需抓取一次真实请求确认：

1. `grid/v1/draft/create/by-category` 的请求体（类目 id/type_id 怎么传）
2. `draft/update-items` 的请求体（标题/价格/条码/尺寸/属性/图片字段结构）
3. `v1/draft/upload` 的请求体与响应（是否返回 product_id/sku）
4. 图片：外链直传还是需先上传到后台图床接口
5. 是否有额外签名/防重放头

## 四、下一步（Phase 0 收尾）

在 Profile 1 的已登录页面注入网络 hook（`window.fetch` + XHR），由用户手动创建一件测试商品，读取 `window.__APT_NET_LOG__` 补齐上述请求体契约。完成后本探测转为「已完成」，进入 Phase 1。
