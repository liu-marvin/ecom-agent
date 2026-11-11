#!/usr/bin/env python3
"""用 China_scoring Excel 中的 Ozon 物流费率完整更新 data/logistics.json。

策略：
1. 为所有 Excel 中出现的 3PL 按 `{carrier}_{service_level}_{scoring_group}` 创建/更新细分 method，
   不再合并到 all_methods。
2. 对 atc / guoo 等已有 method 的 carrier，补充 Excel 中有但 JSON 中缺失的 method。
3. 保留 all_methods 作为兼容兜底，并将其更新为该 carrier 所有细分 method 的平均费率。
4. 保留原有 drop_off_points、tail 等字段；Excel 中新增 carrier 的 drop_off_points 为空列表。
"""

import json
import re
from pathlib import Path
from collections import defaultdict
import pandas as pd

EXCEL_PATH = Path('/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/China_scoring_ENG_CN_24_07_26_1784197567.xlsx')
JSON_PATH = Path('/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/server/data/logistics.json')
DEFAULT_VOLUMETRIC_COEFF = 12000


def parse_rate(rate_str: str) -> tuple[float, float]:
    """解析 '¥ 3.37 + ¥ 0.0505/1 g' -> (fixed_fee_rmb, per_kg_rate_rmb)。"""
    s = rate_str.strip().replace('\t', ' ')
    s = re.sub(r'\s+', ' ', s)
    pattern = r'[¥￥]\s*([\d\.,]+)\s*\+\s*[¥￥]\s*([\d\.,]+)\s*/\s*1\s*g'
    m = re.search(pattern, s, re.IGNORECASE)
    if not m:
        raise ValueError(f'无法解析费率: {rate_str!r}')

    def to_float(v: str) -> float:
        v = v.strip()
        if ',' in v and '.' not in v:
            v = v.replace(',', '.')
        elif ',' in v and '.' in v:
            last_dot = v.rfind('.')
            last_comma = v.rfind(',')
            if last_comma > last_dot:
                v = v.replace('.', '').replace(',', '.')
            else:
                v = v.replace(',', '')
        return float(v)

    fixed = to_float(m.group(1))
    per_g = to_float(m.group(2))
    return fixed, per_g * 1000.0


def load_excel_methods() -> dict[str, list[dict]]:
    """读取 Excel，返回 {carrier_id: [method_dict, ...]}。"""
    df = pd.read_excel(EXCEL_PATH, sheet_name='CHINA rFBS', header=None)
    df_data = df.iloc[5:].copy()
    cols = [0, 1, 2, 3, 6, 16, 17]
    df_sub = df_data[cols].copy()
    df_sub.columns = ['scoring_group', 'service_level', 'tpl', 'delivery_method',
                      'rate', 'tarification', 'volume_weight']

    df_sub['tpl'] = df_sub['tpl'].astype(str).str.strip()
    df_sub['service_level'] = df_sub['service_level'].astype(str).str.strip()
    df_sub['scoring_group'] = df_sub['scoring_group'].astype(str).str.strip()
    df_sub['rate'] = df_sub['rate'].astype(str).str.strip()
    df_sub = df_sub[df_sub['tpl'] != 'переход'].copy()

    df_sub['carrier_id'] = df_sub['tpl'].str.lower().str.replace(r'\s+', '', regex=True)
    df_sub['sg_key'] = df_sub['scoring_group'].str.lower().str.replace(' ', '_')
    df_sub['sl_key'] = df_sub['service_level'].str.lower()
    df_sub['method_id'] = df_sub['carrier_id'] + '_' + df_sub['sl_key'] + '_' + df_sub['sg_key']

    parsed = df_sub['rate'].apply(parse_rate)
    df_sub['fixed_fee_rmb'] = [x[0] for x in parsed]
    df_sub['per_kg_rate_rmb'] = [x[1] for x in parsed]

    grouped = defaultdict(list)
    for _, row in df_sub.iterrows():
        grouped[row['carrier_id']].append({
            'id': row['method_id'],
            'name': row['delivery_method'],
            'fixed_fee_rmb': round(row['fixed_fee_rmb'], 2),
            'per_kg_rate_rmb': round(row['per_kg_rate_rmb'], 2),
            'volumetric_coeff': DEFAULT_VOLUMETRIC_COEFF,
            'service_level': row['service_level'],
            'scoring_group': row['scoring_group'],
        })
    return dict(grouped)


def ensure_tail_config(cfg: dict) -> None:
    """若配置中缺少 tail，补充默认俄罗斯尾程示例。"""
    if 'tail' not in cfg:
        cfg['tail'] = {
            'note': '尾程（俄罗斯境内末端配送，如 CDEK/邮政/自提点）费率。请按你的真实合约价填写。',
            'default_region': 'Москва',
            'regions': {
                'Москва': {
                    'fixed_fee_rmb': 8.0,
                    'per_kg_rate_rmb': 18.0,
                    'volumetric_coeff': 12000
                },
                'Санкт-Петербург': {
                    'fixed_fee_rmb': 9.0,
                    'per_kg_rate_rmb': 20.0,
                    'volumetric_coeff': 12000
                },
                'Екатеринбург': {
                    'fixed_fee_rmb': 12.0,
                    'per_kg_rate_rmb': 24.0,
                    'volumetric_coeff': 12000
                }
            }
        }


def main() -> None:
    excel_methods_by_carrier = load_excel_methods()
    print(f'Excel 中 3PL 数量: {len(excel_methods_by_carrier)}')
    print(f'Excel method 总数: {sum(len(v) for v in excel_methods_by_carrier.values())}')

    with JSON_PATH.open('r', encoding='utf-8') as f:
        cfg = json.load(f)

    ensure_tail_config(cfg)

    # 用 id 索引现有 carrier
    existing_carriers = {c['id']: c for c in cfg['carriers']}

    added_methods = []
    updated_methods = []
    added_carriers = []
    updated_all_methods = []

    for cid, methods in excel_methods_by_carrier.items():
        if cid in existing_carriers:
            carrier = existing_carriers[cid]
        else:
            # 新增 carrier
            carrier = {
                'id': cid,
                'name': methods[0]['name'].split()[0],  # 取 delivery_method 第一个单词作为 name
                'methods': [],
                'drop_off_points': []
            }
            existing_carriers[cid] = carrier
            cfg['carriers'].append(carrier)
            added_carriers.append(cid)

        existing_methods = {m['id']: m for m in carrier.get('methods', [])}
        carrier.setdefault('methods', [])
        carrier.setdefault('drop_off_points', [])

        fixed_sum = 0.0
        per_kg_sum = 0.0

        for m in methods:
            mid = m['id']
            fixed_sum += m['fixed_fee_rmb']
            per_kg_sum += m['per_kg_rate_rmb']

            if mid in existing_methods:
                existing_methods[mid]['fixed_fee_rmb'] = m['fixed_fee_rmb']
                existing_methods[mid]['per_kg_rate_rmb'] = m['per_kg_rate_rmb']
                # 确保字段完整
                existing_methods[mid].setdefault('volumetric_coeff', DEFAULT_VOLUMETRIC_COEFF)
                updated_methods.append((cid, mid))
            else:
                new_method = {
                    'id': m['id'],
                    'name': m['name'],
                    'fixed_fee_rmb': m['fixed_fee_rmb'],
                    'per_kg_rate_rmb': m['per_kg_rate_rmb'],
                    'volumetric_coeff': DEFAULT_VOLUMETRIC_COEFF,
                }
                carrier['methods'].append(new_method)
                existing_methods[mid] = new_method
                added_methods.append((cid, mid))

        # 更新 all_methods 为平均值
        if methods:
            avg_fixed = round(fixed_sum / len(methods), 2)
            avg_per_kg = round(per_kg_sum / len(methods), 2)
            if 'all_methods' in existing_methods:
                existing_methods['all_methods']['fixed_fee_rmb'] = avg_fixed
                existing_methods['all_methods']['per_kg_rate_rmb'] = avg_per_kg
                existing_methods['all_methods'].setdefault('volumetric_coeff', DEFAULT_VOLUMETRIC_COEFF)
                updated_all_methods.append((cid, avg_fixed, avg_per_kg))
            else:
                # 若不存在 all_methods，添加一个作为兜底
                all_m = {
                    'id': 'all_methods',
                    'name': '所有配送方式 (All Methods)',
                    'fixed_fee_rmb': avg_fixed,
                    'per_kg_rate_rmb': avg_per_kg,
                    'volumetric_coeff': DEFAULT_VOLUMETRIC_COEFF,
                }
                carrier['methods'].append(all_m)
                existing_methods['all_methods'] = all_m
                updated_all_methods.append((cid, avg_fixed, avg_per_kg))

    # 保存
    with JSON_PATH.open('w', encoding='utf-8') as f:
        json.dump(cfg, f, ensure_ascii=False, indent=1)

    # 报告
    print(f'\n新增 carrier: {len(added_carriers)}')
    for cid in added_carriers:
        print(f'  + {cid}')
    print(f'\n新增 method: {len(added_methods)}')
    for cid, mid in added_methods[:20]:
        print(f'  + {cid}.{mid}')
    if len(added_methods) > 20:
        print(f'  ... 等共 {len(added_methods)} 项')
    print(f'\n更新 method: {len(updated_methods)}')
    for cid, mid in updated_methods[:20]:
        print(f'  ~ {cid}.{mid}')
    if len(updated_methods) > 20:
        print(f'  ... 等共 {len(updated_methods)} 项')
    print(f'\n更新 all_methods: {len(updated_all_methods)}')
    for cid, fixed, per_kg in updated_all_methods:
        print(f'  = {cid}: fixed={fixed:.2f}, per_kg={per_kg:.2f}')


if __name__ == '__main__':
    main()
