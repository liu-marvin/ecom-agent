#!/usr/bin/env python3
"""批量为 logistics.json 中的物流商配送方式填充示例非零费率。

说明：
- Ozon 官方揽收点清单本身不带商业合约价，所有 carrier.method 的 fixed_fee_rmb / per_kg_rate_rmb
  初始均为 0.0，导致国际/尾程运费计算结果恒为 0。
- 本脚本仅用于在开发/测试环境生成一组合理的「示例费率」，让运费链路能跑通。
- 正式商用前，请替换为你与物流商签订的真实合约价。
"""

import json
from pathlib import Path

JSON_PATH = Path(__file__).resolve().parent.parent / "data" / "logistics.json"

# 按 method id 中的关键词映射示例费率（固定费 ¥，每公斤 ¥）。
# 键越具体（越长）优先级越高，用于匹配如 standard_extra_small 等复合名称。
RATE_TIERS = {
    # 复合类型
    "express_premium": (20.0, 45.0),
    "economy_premium": (15.0, 30.0),
    "economy_extra_small": (6.0, 16.0),
    "economy_small": (7.0, 18.0),
    "economy_big": (9.0, 22.0),
    "economy_budget": (5.0, 14.0),
    "standard_extra_small": (9.0, 24.0),
    "standard_small": (10.0, 26.0),
    "standard_big": (14.0, 32.0),
    "standard_premium": (16.0, 36.0),
    "standard_budget": (8.0, 20.0),
    # 单类型
    "express": (18.0, 42.0),
    "premium": (16.0, 36.0),
    "economy": (7.0, 18.0),
    "budget": (6.0, 16.0),
    "standard": (12.0, 28.0),
    "extra_small": (8.0, 22.0),
    "small": (10.0, 26.0),
    "big": (14.0, 32.0),
}

DEFAULT_TIER = (12.0, 28.0)  # 兜底：all_methods 等


def resolve_rate(method_id: str) -> tuple[float, float]:
    """根据 method id 中的关键词选择示例费率，优先匹配更长的关键词。"""
    lid = method_id.lower()
    # 按关键词长度降序，优先命中更具体的复合类型
    for key in sorted(RATE_TIERS.keys(), key=len, reverse=True):
        if key in lid:
            return RATE_TIERS[key]
    return DEFAULT_TIER


def main() -> None:
    if not JSON_PATH.exists():
        raise SystemExit(f"未找到物流配置文件: {JSON_PATH}")

    with JSON_PATH.open("r", encoding="utf-8") as f:
        cfg = json.load(f)

    carriers = cfg.get("carriers", [])
    updated_methods = 0
    for carrier in carriers:
        methods = carrier.get("methods", [])
        for method in methods:
            mid = method.get("id", "")
            fixed, per_kg = resolve_rate(mid)
            # 若原值已为非零，保留原值；否则写入示例值
            if method.get("fixed_fee_rmb", 0.0) == 0.0:
                method["fixed_fee_rmb"] = fixed
            if method.get("per_kg_rate_rmb", 0.0) == 0.0:
                method["per_kg_rate_rmb"] = per_kg
            updated_methods += 1

    # 添加尾程（俄罗斯境内末端配送）示例配置
    if "tail" not in cfg:
        cfg["tail"] = {
            "note": "尾程（俄罗斯境内末端配送，如 CDEK/邮政/自提点）费率。请按你的真实合约价填写。",
            "default_region": "Москва",
            "regions": {
                "Москва": {
                    "fixed_fee_rmb": 8.0,
                    "per_kg_rate_rmb": 18.0,
                    "volumetric_coeff": 12000
                },
                "Санкт-Петербург": {
                    "fixed_fee_rmb": 9.0,
                    "per_kg_rate_rmb": 20.0,
                    "volumetric_coeff": 12000
                },
                "Екатеринбург": {
                    "fixed_fee_rmb": 12.0,
                    "per_kg_rate_rmb": 24.0,
                    "volumetric_coeff": 12000
                }
            }
        }
        print("已添加 tail 尾程配置（默认区域：Москва）")

    with JSON_PATH.open("w", encoding="utf-8") as f:
        json.dump(cfg, f, ensure_ascii=False, indent=1)

    print(f"已更新 {len(carriers)} 个物流商的 {updated_methods} 个配送方式费率")
    print(f"配置文件已保存: {JSON_PATH}")


if __name__ == "__main__":
    main()
