#!/usr/bin/env python3
"""列出 Excel 中所有 3PL 的配送方式组合。"""

import re
from pathlib import Path
import pandas as pd

EXCEL_PATH = Path('/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/China_scoring_ENG_CN_24_07_26_1784197567.xlsx')


def main():
    df = pd.read_excel(EXCEL_PATH, sheet_name='CHINA rFBS', header=None)
    df_data = df.iloc[5:].copy()
    cols = [0, 1, 2, 3, 6]
    df_sub = df_data[cols].copy()
    df_sub.columns = ['scoring_group', 'service_level', 'tpl', 'delivery_method', 'rate']

    df_sub['tpl'] = df_sub['tpl'].astype(str).str.strip()
    df_sub['service_level'] = df_sub['service_level'].astype(str).str.strip()
    df_sub['scoring_group'] = df_sub['scoring_group'].astype(str).str.strip()
    df_sub = df_sub[df_sub['tpl'] != 'переход'].copy()

    df_sub['carrier_id'] = df_sub['tpl'].str.lower().str.replace(r'\s+', '', regex=True)
    df_sub['sg_key'] = df_sub['scoring_group'].str.lower().str.replace(' ', '_')
    df_sub['sl_key'] = df_sub['service_level'].str.lower()
    df_sub['method_id'] = df_sub['carrier_id'] + '_' + df_sub['sl_key'] + '_' + df_sub['sg_key']

    for cid in sorted(df_sub['carrier_id'].unique()):
        rows = df_sub[df_sub['carrier_id'] == cid]
        print(f'\n=== {cid.upper()} ({len(rows)} methods) ===')
        for _, row in rows.iterrows():
            print(f'  {row["method_id"]}  <-  {row["delivery_method"]}  |  {row["rate"]}')


if __name__ == '__main__':
    main()
