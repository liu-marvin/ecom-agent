#!/bin/bash
# Ozon Seller API 凭证自检
#
# 用途：判断"上架/类目同步失败"到底卡在哪一层，避免把账户权限问题误判成代码 bug。
#   - 401 + code 16 → Client-Id/Api-Key 填错或已失效（改配置）
#   - 403 + code 7  → 凭证有效，但该卖家账户的 Seller API 被平台禁用（找 Ozon 开通）
#   - 200           → 凭证正常
#
# 用法：
#   bash scripts/ozon_api_check.sh                # 默认强制直连（与应用运行时同出口）
#   bash scripts/ozon_api_check.sh 3              # 指定 shop id
#   PROXY=http://127.0.0.1:7890 bash scripts/ozon_api_check.sh   # 仅回滚时显式走代理
#
# 2026-11-11：默认不再经任何代理。此前硬编码 PROXY=127.0.0.1:7890，
# 会让「凭证自检」从代理出口打 Seller API，与应用运行时的住宅 IP 出口不一致，
# 排查 403 code 7 时反而制造额外出口记录。
# 注意：凭证只在本地 curl 调用中使用，不打印、不落盘、不外传。

set -u

DB="${DB:-server/data/app.db}"
PROXY="${PROXY:-}"
SHOP_ID="${1:-}"

# 默认强制直连：--noproxy '*' 同时屏蔽 shell 继承的 HTTP_PROXY/HTTPS_PROXY。
# 只有显式设置 PROXY 时才走代理（默认关闭的回滚开关）。
ozon_curl() {
  if [ -n "$PROXY" ]; then
    echo "    (显式回滚代理: $PROXY)" >&2
    curl -s -x "$PROXY" "$@"
  else
    curl -s --noproxy '*' "$@"
  fi
}

if [ ! -f "$DB" ]; then
  echo "找不到数据库: $DB（可在项目根目录运行，或用 DB=<path> 指定）"
  exit 1
fi

if [ -n "$SHOP_ID" ]; then
  ROW=$(sqlite3 "$DB" "SELECT id || '|' || COALESCE(name,'') || '|' || client_id || '|' || api_key FROM shops WHERE id=$SHOP_ID;")
else
  ROW=$(sqlite3 "$DB" "SELECT id || '|' || COALESCE(name,'') || '|' || client_id || '|' || api_key FROM shops WHERE client_id != '' AND api_key != '' ORDER BY id ASC LIMIT 1;")
fi

if [ -z "$ROW" ]; then
  echo "shops 表里没有配置 client_id + api_key 的店铺"
  exit 1
fi

IFS='|' read -r SID SNAME CID KEY <<< "$ROW"
echo "店铺: #$SID ${SNAME:-（无名）}  Client-Id 长度=${#CID}  Api-Key 长度=${#KEY}"
if [ -n "$PROXY" ]; then
  echo "出站: 显式回滚代理 $PROXY（默认应为强制直连）"
else
  echo "出站: 强制直连（不走任何代理，--noproxy '*'）"
fi

call() {
  local path="$1" body="$2" label="$3"
  local out code http
  out=$(ozon_curl -o /tmp/ozon_check_body -w '%{http_code}' \
    -X POST "https://api-seller.ozon.ru${path}" \
    -H "Client-Id: $CID" -H "Api-Key: $KEY" -H "Content-Type: application/json" \
    -d "$body" --max-time 60)
  http="$out"
  body_txt=$(head -c 200 /tmp/ozon_check_body)
  code=$(python3 -c "
import json,sys
try:
    print(json.load(open('/tmp/ozon_check_body')).get('code','-'))
except Exception:
    print('-')
")
  printf '%-34s HTTP %s  code=%s\n' "$label" "$http" "$code"
  echo "    $body_txt"
  case "$http$code" in
    200*) ;;
    40116) echo "    → 凭证无效：Client-Id / Api-Key 填错或已失效，重新生成密钥。";;
    4037)  echo "    → API 访问被禁用：凭证本身有效（错误 key 会返回 401/16），但 Ozon 关闭了该账户的 Seller API 权限。到 seller.ozon.ru → 设置 → API 检查，或提交工单申请开通。改代码无效。";;
    *)     echo "    → 见上方响应体（非凭证问题时按具体 code 排查）。";;
  esac
  echo
}

rm -f /tmp/ozon_check_body
echo "--- 只读探测：类目树 ---"
call "/v1/description-category/tree" '{"language":"DEFAULT"}' "description-category/tree"

echo "--- 权限探测：商品导入（空 items，不会创建商品）---"
call "/v3/product/import" '{"items":[]}' "v3/product/import"

echo "--- 对照：故意用无效 Api-Key（用于确认「401/16 ≠ 403/7」）---"
OUT=$(ozon_curl -o /tmp/ozon_check_body -w '%{http_code}' \
  -X POST "https://api-seller.ozon.ru/v1/description-category/tree" \
  -H "Client-Id: $CID" -H "Api-Key: 00000000-0000-0000-0000-000000000000" \
  -H "Content-Type: application/json" -d '{"language":"DEFAULT"}' --max-time 60)
echo "invalid-key 对照        HTTP $OUT  $(head -c 120 /tmp/ozon_check_body)"
rm -f /tmp/ozon_check_body
