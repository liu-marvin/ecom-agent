#!/usr/bin/env python3
"""分析 Excel 物流数据与现有 logistics.json 的匹配关系。"""

import json
import re
from pathlib import Path
import pandas as pd

EXCEL_PATH = Path('/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/China_scoring_ENG_CN_24_07_26_1784197567.xlsx')
JSON_PATH = Path('/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/server/data/logistics.json')


def parse_rate(rate_str: str) -> tuple[float, float]:
    """解析 '¥ 3.37 + ¥ 0.0505/1 g' -> (fixed_fee_rmb, per_kg_rate_rmb)"""
    s = rate_str.strip().replace('\t', ' ')
    # 统一小数点（处理逗号作为小数点的情况，但避免误删千位逗号；这里费率较小，可视为小数点）
    s = re.sub(r'\s+', ' ', s)
    # 先尝试匹配 ¥X + ¥Y/1 g 结构
    pattern = r'[¥￥]\s*([\d\.,]+)\s*\+\s*[¥￥]\s*([\d\.,]+)\s*/\s*1\s*g'
    m = re.search(pattern, s, re.IGNORECASE)
    if not m:
        raise ValueError(f'无法解析费率: {rate_str!r}')
    fixed_s, per_g_s = m.group(1), m.group(2)
    # 如果数字中只有一个小数逗号，视为小数点
    def to_float(v: str) -> float:
        v = v.strip()
        if ',' in v and '.' not in v:
            v = v.replace(',', '.')
        elif ',' in v and '.' in v:
            # 形如 1,234.56 或 1.234,56；这里数字小，按欧陆格式处理逗号为小数点
            # 简单处理：若逗号在最后一个小数点之后，则逗号是小数点
            last_dot = v.rfind('.')
            last_comma = v.rfind(',')
            if last_comma > last_dot:
                v = v.replace('.', '').replace(',', '.')
            else:
                v = v.replace(',', '')
        return float(v)
    fixed = to_float(fixed_s)
    per_g = to_float(per_g_s)
    return fixed, per_g * 1000.0


def main():
    # 读取 Excel
    df = pd.read_excel(EXCEL_PATH, sheet_name='CHINA rFBS', header=None)
    df_data = df.iloc[5:].copy()
    cols = [0, 1, 2, 3, 6, 16, 17]
    df_sub = df_data[cols].copy()
    df_sub.columns = ['scoring_group', 'service_level', 'tpl', 'delivery_method', 'rate', 'tarification', 'volume_weight']

    df_sub['tpl'] = df_sub['tpl'].astype(str).str.strip()
    df_sub['service_level'] = df_sub['service_level'].astype(str).str.strip()
    df_sub['scoring_group'] = df_sub['scoring_group'].astype(str).str.strip()
    df_sub['rate'] = df_sub['rate'].astype(str).str.strip()
    df_sub = df_sub[df_sub['tpl'] != 'переход'].copy()

    df_sub['carrier_id'] = df_sub['tpl'].str.lower().str.replace(r'\s+', '', regex=True)
    df_sub['sg_key'] = df_sub['scoring_group'].str.lower().str.replace(' ', '_')
    df_sub['sl_key'] = df_sub['service_level'].str.lower()
    df_sub['method_id_excel'] = df_sub['carrier_id'] + '_' + df_sub['sl_key'] + '_' + df_sub['sg_key']

    # 解析费率
    parsed = df_sub['rate'].apply(parse_rate)
    df_sub['fixed_fee_rmb'] = [x[0] for x in parsed]
    df_sub['per_kg_rate_rmb'] = [x[1] for x in parsed]

    # 读取现有 JSON
    with JSON_PATH.open('r', encoding='utf-8') as f:
        cfg = json.load(f)

    existing_methods = {}
    for c in cfg['carriers']:
        existing_methods[c['id']] = {m['id']: m for m in c.get('methods', [])}

    out_lines = []
    out_lines.append('=== Excel 数据概览 ===')
    out_lines.append(f'有效行数: {len(df_sub)}')
    out_lines.append('Carrier 分布:')
    out_lines.append(df_sub['carrier_id'].value_counts().to_string())
    out_lines.append('')

    out_lines.append('=== 费率解析示例 ===')
    out_lines.append(df_sub[['carrier_id', 'sl_key', 'sg_key', 'rate', 'fixed_fee_rmb', 'per_kg_rate_rmb']].head(20).to_string())
    out_lines.append('')

    out_lines.append('=== 与现有 logistics.json 匹配情况 ===')
    matched = 0
    unmatched = []
    for _, row in df_sub.iterrows():
        cid = row['carrier_id']
        mid = row['method_id_excel']
        if cid in existing_methods and mid in existing_methods[cid]:
            matched += 1
            out_lines.append(f'  MATCH: {cid}.{mid} -> fixed={row["fixed_fee_rmb"]:.2f}, per_kg={row["per_kg_rate_rmb"]:.2f}')
        else:
            unmatched.append((cid, mid, row['rate']))

    out_lines.append('')
    out_lines.append(f'匹配数: {matched}, 未匹配数: {len(unmatched)}')
    if unmatched:
        out_lines.append('未匹配项（前 30）:')
        for cid, mid, rate in unmatched[:30]:
            existing = list(existing_methods.get(cid, {}).keys())[:5]
            out_lines.append(f'  {cid}.{mid} (rate={rate}), 现有 methods: {existing}')

    report = '\n'.join(out_lines)
    print(report)
    out_file = Path('/tmp/analyze_excel_logistics_report.txt')
    with out_file.open('w', encoding='utf-8') as f:
        f.write(report)
    print(f'\n完整报告已保存: {out_file}')


if __name__ == '__main__':
    main()
