# AI 选品工具（Ozon 跨境选品 · 个人版）

面向跨境卖家（Ozon / Wildberries 俄罗斯市场）的个人选品 - 上架工具。复刻「毛子 ERP」视频中的
AI 选品全流程：**创建任务 → 采集箱（抓 Ozon 商品 + 1688 货源）→ 选货源 / 调定价 → 批量上架**。

> 纯本地运行，数据全部存于本地 `data/app.db`，不上传任何云端。

## 技术栈

| 层 | 技术 | 说明 |
| --- | --- | --- |
| 后端 | **Rust + Axum** | 真实 REST 服务，Tauri 原生，零 mock |
| 数据 | **SQLite（rusqlite）** | 任务 / 采集商品 / 货源 / 店铺 |
| 采集 | **reqwest + scraper** | 真实抓取 Ozon composer API 与 1688 搜索页 |
| 前端 | **React 18 + Vite** | 调用后端 `/api`，复用 premium 设计系统 |
| AI | **云端 LLM（DeepSeek 等）** | 标题俄文化，走第三方 API，非本地模型 |
| 打包 | **Tauri（规划中）** | 未来产出 macOS dmg，复用同一后端二进制 |

## 真实实现，零 mock

- 所有采集、定价、上架逻辑都是**真实网络请求 + 真实本地计算**。
- 未配置密钥（Ozon Client-Id/Api-Key、LLM Key）时，接口会**如实返回错误提示**，
  而**不会**伪造成功响应或返回假数据。
- 1688 解析依赖真实页面结构；若页面改版或无 Cookie，会返回空结果并告警，不编造。

## 目录结构

```
ai-product-tool/
├── server/            # Rust 后端（Axum REST + 真实采集/上架/定价）
│   ├── Cargo.toml
│   └── src/
│       ├── main.rs        # HTTP 服务入口（127.0.0.1:8000）
│       ├── lib.rs         # 业务编排（任务/采集箱/上架/店铺/配置）
│       ├── db.rs          # SQLite 真实读写
│       ├── profit.rs      # 利润引擎（按 PRD 公式）
│       ├── collectors.rs  # Ozon / 1688 真实抓取
│       ├── ozon.rs        # Ozon Seller API 上架
│       ├── llm.rs         # 云端 LLM 调用
│       └── config.rs      # 本地配置读写
├── frontend/          # React + Vite 前端
│   ├── src/
│   ├── styles.css     # premium 设计系统（亮/暗主题）
│   └── vite.config.js
└── src-tauri/         # Tauri 桌面打包配置（未来 dmg）
```

## 环境准备（本机构建必读）

本机网络**直连 crates.io 与 static.rust-lang.org 均被封**，构建前须做两件事：

### 1. 配置 cargo 国内镜像（rsproxy）

`~/.cargo/config.toml`：

```toml
[source.crates-io]
replace-with = "rsproxy-sparse"

[source.rsproxy]
registry = "https://rsproxy.cn/crates.io-index"

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"

[registries.rsproxy]
index = "https://rsproxy.cn/crates.io-index"

[net]
git-fetch-with-cli = true
```

### 2. Rust 工具链（已手动拼装，直接用）

本项目依赖的最新版 crate（icu、getrandom、ring 等）要求 **Rust ≥ 1.86 / edition2024**。
本机 `rustup` 自带的下载器在此网络下会卡死，因此已将 **Rust 1.97.1** 独立工具链手动拼装于：

```
/Users/marvin/.rustup/toolchains/my-1.97/bin/   # 含 cargo、rustc、rust-std
```

构建时请直接用该路径下的 cargo（已验证可编译通过）：

```bash
export PATH="/Users/marvin/.rustup/toolchains/my-1.97/bin:$PATH"
cd server && cargo build
```

> 若换机器重装：从 `https://rsproxy.cn/dist/<日期>/` 下载
> `rustc` / `rust-std` / `cargo` 三个 `.tar.xz` 组件包，分别 `--strip-components=2`
> 解压到同一目录即可，无需 rustup 联网。

## 运行方式

### 方式一：本地 Web（当前 MVP）

终端 1 — 启动 Rust 后端：
```bash
cd server
cargo run            # 监听 http://127.0.0.1:8000
```

终端 2 — 启动前端（开发热更新）：
```bash
cd frontend
npm install
npm run dev          # 打开 http://localhost:5173
```
Vite 已将 `/api` 代理到 `127.0.0.1:8000`，开发时无需单独托管前端。

### 方式二：单进程（后端托管前端）

先构建前端，再由后端同源托管：
```bash
cd frontend && npm install && npm run build   # 产出 frontend/dist
cd ../server && cargo run                       # 直接访问 http://127.0.0.1:8000
```
`main.rs` 的 `static_dir()` 会优先使用 `../frontend/dist`，因此访问根路径即前端。

## 需要你提供的真实凭据

| 凭据 | 用途 | 缺失时的行为 |
| --- | --- | --- |
| **Ozon Client-Id + Api-Key** | 真实上架到 Ozon 店铺 | 返回「店铺未配置密钥」错误，**不会**伪造成功 |
| **1688 Cookie（可选，环境变量 `A1688_COOKIE`）** | 提升 1688 货源解析成功率 | 无 Cookie 仍可尝试抓取公开搜索页 |
| **LLM API Key（DeepSeek 等）** | 标题俄文化 / AI 选品 | 返回「未配置 LLM Key」错误，采集与上架不受影响 |

Ozon 密钥在卖家后台「API 设置」生成；填入前端「店铺配置」页。
LLM Key 在「LLM 配置」页填写。

## 利润引擎（按 PRD）

```
成本固定 = 货源价 + 国内物流 + 国际物流 + 代采费 + 其他费
售价     = 成本固定 / (1 - 类目佣金率 - 广告费率 - 目标利润率)
利润     = 售价 - 成本固定 - 售价×佣金率 - 售价×广告费率
利润率   = 利润 / 售价
```
当「佣金率 + 广告率 + 目标利润率 ≥ 100%」时判定为不可定价，如实提示。

## 桌面打包（规划中 · Tauri）

`src-tauri/` 已配置好：Tauri 窗口加载 `http://127.0.0.1:8000`，启动时会拉起随应用分发的
`ai-tool-server` 二进制。完整打包步骤（需本机安装 Xcode Command Line Tools 与 Tauri CLI）：

```bash
# 构建后端二进制
cd server && cargo build --release
# 构建前端
cd ../frontend && npm install && npm run build
# 桌面打包（产物为 .dmg / .app）
cd ../src-tauri && cargo tauri build
```

> 注：Tauri 打包需要图标资源（见 `src-tauri/tauri.conf.json` 的 `bundle.icon`），
> 首次打包前请放置 `src-tauri/icons/` 下的图标文件。

## 新增功能与修复

### 1. 新建任务页面改造
- **自定义选品规则**：从 JSON 文本改为可视化表单（最低价、最高价、关键词、排除词、最小月销量、最小评分）。任务运行时按规则真实过滤 Ozon 商品。
- **国际物流**：改为选择物流商（GUOO / Unitrade / 西邮物流）和运输方式，输入商品重量（kg）后自动按真实计费规则计算运费。
- **类目佣金率**：保留手动输入，并提供「自动获取」按钮。会根据目标 URL 中的 Ozon 类目 ID 调用 Ozon Seller API 尝试获取佣金率。

### 2. 1688 货源配置模块
新增「1688货源」页面：
- 添加货源链接、供应商、同步开关、同步间隔、Cookie。
- 手动「同步价格」会真实抓取 1688 商品详情页并更新最新价格。
- 所有货源配置保存在本地 SQLite。

### 3. 任务运行状态反馈
任务运行改为**异步执行**：
- 启动后立即返回 `running` 状态。
- 任务列表显示实时进度条、已处理/总数。
- 完成后提示成功；失败时显示「查看错误」按钮，展示完整执行日志。

### 4. LLM 配置保存 Bug 修复
- 前后端配置契约统一为 `{ llm: { provider, base_url, model, has_key }, ozon: {...} }`。
- 保存时若未修改 API Key，空字符串会保留旧 Key，避免误删。
- 刷新页面后 LLM 配置能正确回显。

## 关于 Ozon 类目佣金接口的说明

Ozon Seller API 的公开接口中**没有直接返回类目佣金率**的 endpoint（如 `/v1/category/commission-rate` 会返回 404）。
因此「自动获取」功能会：
1. 尝试从 URL 解析 `category_id`；
2. 用已配置的店铺密钥调用 Ozon 接口；
3. **如实返回结果**（成功则更新佣金率；失败则提示原因，不会伪造数值）。

如自动获取失败，请在 Ozon 后台「Category Commissions」查看后手动填写，后续会继续寻找更稳定的接口方案。

## API 速览

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/health` | 健康检查 |
| GET/POST | `/api/config` | 读取 / 保存 LLM 配置 |
| GET/POST | `/api/tasks` | 任务列表 / 创建 |
| GET/DELETE | `/api/tasks/:id` | 任务详情 / 删除 |
| POST | `/api/tasks/:id/run` | 真实采集（异步执行） |
| POST | `/api/tasks/:id/copy` | 复制任务 |
| GET | `/api/products?task_id=&status=` | 采集箱商品 |
| DELETE | `/api/products/:id` | 删除商品 |
| GET | `/api/products/:id/sources` | 该商品 1688 货源 |
| POST | `/api/products/:id/select-source` | 选用货源并重算定价 |
| POST | `/api/products/:id/pricing` | 调整目标利润率 |
| POST | `/api/products/:id/list` | 上架单个商品到 Ozon |
| POST | `/api/products/batch-list` | 批量上架 |
| GET/POST | `/api/shops` | 店铺列表 / 添加 |
| DELETE | `/api/shops/:id` | 删除店铺 |
| GET/POST | `/api/source-configs` | 1688 货源配置列表 / 添加 |
| DELETE | `/api/source-configs/:id` | 删除货源配置 |
| POST | `/api/source-configs/:id/sync` | 同步该货源价格 |
| GET | `/api/logistics/providers` | 物流商与运输方式列表 |
| POST | `/api/logistics/calculate` | 按物流商/方式/重量计算运费 |
| POST | `/api/ozon/commission-rate` | 尝试获取 Ozon 类目佣金率 |
| POST | `/api/llm/optimize` | 调用 LLM 优化标题 |
