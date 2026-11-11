# server/shared/js — 页面内探针单一真源（Single Source of Truth）

> 本目录是 **所有页面内探针（in-page probe）的唯一真源**。任何探针的新增、修改、删除
> **只允许在本目录进行**，禁止在其它位置复制 / 粘贴探针副本。

## 为什么是单一真源

Rust 后端在编译期通过 `include_str!` 把 6 个生产探针**内联进二进制**，
运行期不再从磁盘读取 `shared/js`，因此不存在「打包后文件缺失 → 采集空转 → 闪退」的风险。

单一真源纪律保证：**改一处即全量生效**，避免散落副本导致行为漂移、难追溯。

## 探针清单

| 文件 | 用途 | 消费方 | 是否进生产包 |
| --- | --- | --- | --- |
| `stage1_collect.js` | 阶段1 采集：抽取当前 DOM 已渲染的商品卡片（sku/title/url/image/price…） | `CdpCollector` | ✅ 生产 |
| `stage1_scroll.js` | 阶段1 滚动：定位真实滚动容器并平滑下滚一屏 | `CdpCollector` | ✅ 生产 |
| `maozi_panel_extract.js` | 提取页面内毛子 ERP 插件面板的 label:value 数据 | `CdpCollector` | ✅ 生产 |
| `extract_detail.js` | 1688 详情页抽取（标题/主图/采购价/运费/尺寸/重量） | `SourceCollector` | ✅ 生产（约 56KB） |
| `check_1688_login.js` | 1688 图搜结果页是否跳登录页（登录态判定） | `SourceCollector` | ✅ 生产（约 344B） |
| `parse_result.js` | 1688 图片搜同款结果卡片解析 | `SourceCollector` | ✅ 生产（约 7.9KB） |
| `debug_price.js` | `[debug]` 仅调试用途，不进生产包 | — | ❌ 调试 |
| `test_image_extract.js` | `[debug]` 仅调试用途，不进生产包 | — | ❌ 调试 |

### 生产探针的 `include_str!` 证据（编译期内联）

| 探针 | 常量 | 内联位置 |
| --- | --- | --- |
| `stage1_collect.js` | `STAGE1_COLLECT_JS` | `server/src/collectors.rs:144` |
| `stage1_scroll.js` | `STAGE1_SCROLL_JS` | `server/src/collectors.rs:159` |
| `maozi_panel_extract.js` | `MAOZI_PANEL_EXTRACT_JS` | `server/src/collectors.rs:470` |
| `extract_detail.js` | `EXTRACT_DETAIL_JS` | `server/src/source_collector.rs:49` |
| `check_1688_login.js` | `CHECK_1688_LOGIN_JS` | `server/src/source_collector.rs:53` |
| `parse_result.js` | `PARSE_RESULT_JS` | `server/src/source_collector.rs:63` |

> `debug_price.js` / `test_image_extract.js` 标注 `[debug]`，**不参与** `include_str!`，
> 不进生产包，仅供本地调试。

## 版本纪律（Versioning Discipline）

1. **只改这里**：探针内容的任何变更只在 `server/shared/js/` 一处进行。
2. **禁止副本**：不得在 `server/src`、`extension/`、`electron-app/` 或其它路径复制 / 粘贴探针文件。
3. **扩展按需构建期拷贝**（决策点 4）：如果浏览器扩展在构建期需要共享脚本，
   由其独立构建步骤负责拷贝，**不要**在本仓库运行时路径里再放一份同源副本。
4. 改动后请同步更新上方清单的「用途 / 大小」备注，保持文档与代码一致。
