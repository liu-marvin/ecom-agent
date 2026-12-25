# ADR-0004：声明式 JSON 策略包（`SelectionPolicy`）与插件注册表

- **状态**：已采纳（Accepted）
- **日期**：2026-12-16
- **关联蓝图**：[系统演进架构蓝图-DDD与平台化演进指南.md](../系统演进架构蓝图-DDD与平台化演进指南.md#L252-L319)

## 背景与问题
1. 选品策略需要支持「保守 / 均衡 / 激进」开箱即用档位，同时也必须支持业务方自定义策略参数、导出备份、跨团队/跨账号导入分享，以及未来为不同平台（Ozon、Wildberries、TikTok Shop、Noon）热插拔专属门禁和评分插件。
2. 将策略硬编码为 Rust 枚举（`enum StrategyTier`）无法满足导入导出与平台化动态扩展；而在服务端引入任意表达式脚本引擎则会带来注入与安全沙箱风险。

## 决策
采用 **「版本化声明式 JSON 策略包 + 确定性安全算子引擎 + Rust Trait 插件注册表」**：
1. `crates/selection-core` 定义带 `schema_version` 的 `SelectionPolicy` 强类型模型（包含 `pricing_basis_chain`、声明式 `gates[]`、5 维 `scoring` 权重与分级线）。
2. 简单阈值规则通过确定性安全算子（`gt/gte/lt/lte/eq/neq/between/in/exists`）引用标准指标路径表达；复杂复合逻辑（如 `zero_source_breakeven_floor`、`red_ocean_price_squeeze`）通过命名 `plugin` 绑定到后端编译注册的 Rust Trait 插件。
3. 官方预设的「保守 / 均衡 / 激进」只是 3 份内置只读 JSON 模板，UI 支持一键导出 JSON、导入校验、克隆修改；创建任务时将合并高级覆盖后的最终策略快照固化在任务记录中。

## 后果与约束
- **正向后果**：兼具商业化导入导出灵活性、强类型校验安全性与多平台扩展性；历史上“只靠改文档/写死分支”扩展策略的路径被彻底终结。
- **约束**：策略包参数与指标值在核心域统一采用 `platform_spi::MetricValue` 强类型枚举表示，严禁使用无约束 `serde_json::Value`。

## 校验方式
- `crates/selection-core` 内置 `SelectionPolicy::validate()` 单元测试，验证合法 JSON 序列化与非法版本/非法权重拦截。
