#!/usr/bin/env python3
"""验证更新后的 logistics.json 语法和关键数据项。"""

import json
from pathlib import Path

JSON_PATH = Path('/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/server/data/logistics.json')


def main():
    with JSON_PATH.open('r', encoding='utf-8') as f:
        cfg = json.load(f)

    print('JSON 解析成功')
    print(f'carriers 数量: {len(cfg.get("carriers", []))}')
    print(f'tail 配置存在: {"tail" in cfg}')
    print()

    zero_rate_methods = []
    key_checks = [
        ('atc', 'atc_standard_small'),
        ('atc', 'atc_express_extra_small'),
        ('guoo', 'guoo_standard_big'),
        ('guoo', 'guoo_economy_premium_big'),
        ('rets', 'all_methods'),
        ('cel', 'all_methods'),
    ]

    for cid, mid in key_checks:
        carrier = next((c for c in cfg['carriers'] if c['id'] == cid), None)
        if carrier:
            method = next((m for m in carrier.get('methods', []) if m['id'] == mid), None)
            if method:
                fixed = method.get('fixed_fee_rmb', 0.0)
                per_kg = method.get('per_kg_rate_rmb', 0.0)
                print(f'{cid}.{mid}: fixed={fixed}, per_kg={per_kg}')
                if fixed == 0.0 and per_kg == 0.0:
                    zero_rate_methods.append(f'{cid}.{mid}')
            else:
                print(f'{cid}.{mid}: method 不存在')
        else:
            print(f'{cid}: carrier 不存在')

    # 检查所有 method 是否还有全零费率
    for c in cfg['carriers']:
        for m in c.get('methods', []):
            if m.get('fixed_fee_rmb', 0.0) == 0.0 and m.get('per_kg_rate_rmb', 0.0) == 0.0:
                zero_rate_methods.append(f'{c["id"]}.{m["id"]}')

    print()
    if zero_rate_methods:
        print(f'仍有全零费率的 method（{len(zero_rate_methods)} 个）:')
        for item in zero_rate_methods[:20]:
            print(f'  {item}')
    else:
        print('没有全零费率的 method')


if __name__ == '__main__':
    main()
