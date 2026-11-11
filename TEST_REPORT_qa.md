# QA 回归验证报告 — 1688 TopX 采集 + Tauri 外链修复

**验证人**：software-qa-engineer (Edward)
**日期**：2026-07-23
**环境限制**：Rust 服务可编译/单测；Tauri / React 无法在本环境打包或运行（无 cargo-tauri / 无前端构建链），仅做静态逻辑复核。

---

## 一、后端编译 + 测试

### 1. 编译（`cargo test --no-run`）
- 结果：**0 error**，全部 test binary 编译通过（lib / main / 两个 bin / integration_test）。
- Warning：1 条 **预存** warning
  - `src/source_collector.rs:738` `test_parse_price_multiplePrices` 应为 snake_case。
  - 该 warning 来自**既有测试**（非本次两项改动新增），且为测试命名风格类 warning，**非**"未使用变量"类，不影响正确性。本报告记为「已知、非新增」。

### 2. 全量 lib 单测（`cargo test --lib`）
- **94 passed / 1 failed**。
- 唯一失败：`browser::tests::smoke_browser_launches`
  - 失败原因：本沙箱 Chrome 无法开启开发者模式 / 通过 CDP 加载毛子 ERP 扩展（`/json/list` 请求失败、CDP 连接关闭）。
  - **与本次两项改动无关**（改动仅涉及 1688 采集 TopX 与 Tauri 外链，未触碰 `browser.rs` 扩展加载链路）。属**环境能力限制**，任何改动在此环境都会失败。
  - 结论：非回归、非源码 bug，路由判定为「环境已知问题」，不阻塞本次验收。

### 3. 新增单元测试（config.rs，3 条，全部通过）
| 测试 | 断言 | 结果 |
|---|---|---|
| `source_top_x_zero_or_missing_returns_one` | `top_x=0 → 1`；缺失 `source` 键 → `1` | ✅ pass |
| `source_top_x_positive_passthrough` | `top_x=5 → 5`（正确透传） | ✅ pass |
| `withdrawal_fee_rate_invariant_ge_zero` | 提现费率不变量 `>= 0`（上轮函数未回归） | ✅ pass |

测试实现采用"临时改写 data/config.json + 互斥锁串行化 + 断言前还原"策略，避免脏文件与并行干扰。

---

## 二、两项改动 — 源码逻辑复核（Read 确认）

### A. 1688 采集前 X 条
| 位置 | 预期 | 实测 | 结论 |
|---|---|---|---|
| `config.rs::default_cfg()` | `"source":{"top_x":1}` | L38-40 存在 | ✅ |
| `config.rs::source_top_x()` | 读 `config.json[source][top_x]`，`<1`/缺失 → `1` | L80-87 实现一致 | ✅ |
| `source_collector.rs::search_and_extract_by_url` | 签名含 `top_x: usize`，取 `first_few_hrefs.iter().take(top_x)` | L267 / L376-382 一致 | ✅ |
| `lib.rs::run_source_collection` | `let top_x = config::source_top_x();` → `collector.search_and_extract_by_url(&image_url, top_x).await` | L1652 / L1708 一致 | ✅ |
| `lib.rs` 入库 selected | `rank==0 → selected=1`，其余 `0`（**未反置**） | L1716 `if rank==0 {1} else {0}` | ✅ |
| `db.rs` product_name 列 | 幂等 `ALTER TABLE product_sources ADD COLUMN product_name TEXT DEFAULT ''` | L114-117 存在 | ✅ |
| `frontend/Settings.jsx` | state `source:{top_x:1}`、load、`setSource`、save payload、UI min=1 且 `<1→1` | L19/32/51-52/78/249-257 一致 | ✅ |

### B. Tauri 外链打开
| 位置 | 预期 | 实测 | 结论 |
|---|---|---|---|
| `src-tauri/src/main.rs` | `.plugin(tauri_plugin_shell::init())` + `.invoke_handler(tauri::generate_handler![])` | L222 / L227 一致 | ✅ |
| `src-tauri/capabilities/default.json` | windows `["main"]`，permissions `core:default` + `shell:allow-open` | L5-8 一致 | ✅ |
| `src-tauri/tauri.conf.json` | 窗口 label `"main"`（与 capability 匹配） | L15 一致 | ✅ |
| `frontend/src/api.js::openExternal` | 空 url 早返回；Tauri 分支 `try/catch` 兜底 `window.open` | L24-38 一致 | ✅ |
| `frontend/src/views/Collection.jsx` | 5 处外链（L428/L557 `p.ozon_url`、L781 `s.link`、L1032 `detail.ozon_url`、L1045 `detail.seo_url`）均为 `<a href onClick={e.preventDefault(); openExternal(url)}>` | 5 处全部确认 | ✅ |
| 依赖声明 | JS `@tauri-apps/plugin-shell@^2` + Rust `tauri-plugin-shell v2` | `package.json` / `Cargo.toml` 均声明 | ✅ |

---

## 三、智能路由判定

- **未发现源码逻辑 bug**（selected 赋值正确、top_x 已透传、外链均经 `openExternal` + `preventDefault`、Tauri 权限链完整）。
- **未引入测试代码 bug**（新增 3 条单测全部通过）。
- **唯一失败用例为环境能力限制**（Chrome 扩展加载），非本改动回归。
- **路由判定：NoOne**（两项改动均通过，无需 Engineer 介入）。

---

## 四、IS_PASS

**IS_PASS: YES**（针对本次两项改动）

> 说明：全量 `cargo test --lib` 为 94 passed / 1 failed，其中 1 failed 为 `smoke_browser_launches` 环境失败，与本次改动无关，不计入本次验收缺陷。

---

## 五、无法在本环境验证的项（需用户打包环境复核）

1. **Tauri 实际打包**：`npm install` + `tauri build` 在本环境无法执行。需在用户 macOS 打包机运行，确认 `.app` 可启动、后端随 Tauri 拉起、外链点击行为正常。
2. **真机点击外链行为**：`openExternal` 在打包后是否由系统默认浏览器打开 `https://*.ozon.com` 等外链（已由 `shell:allow-open` 授权），需在打包 app 中人工点击 5 处外链验证。
3. **Chrome 扩展加载冒烟测试**：`browser::tests::smoke_browser_launches` 依赖本机 Chrome 可加载毛子 ERP 扩展，沙箱环境不满足；该测试与生产打包机环境解耦，建议在生产/CI 真机环境单独跑。
4. **端到端 1688 TopX 采集**：需真实 1688 cookie 与可联网浏览器，无法在此环境验证；逻辑层（take(top_x)、rank→selected）已通过代码复核与单测覆盖。
