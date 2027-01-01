#!/usr/bin/env bash
# Mirror the plugin update index and packages to R2 so clients without GitHub
# access can still receive plugin updates (base: https://cdn.dengcb.net/reader).
# 与 release 镜像分离：plugins 变更一进 main 就同步，保证插件更新时效。
set -euo pipefail
: "${R2_BUCKET:?}" "${R2_ENDPOINT:?}"
root=$(cd "$(dirname "$0")/.." && pwd)
index="$root/plugins/index.json"
[[ -f "$index" ]] || { echo "missing plugins/index.json" >&2; exit 1; }
s3() { aws --endpoint-url "$R2_ENDPOINT" s3api "$@"; }

# 索引是“指针”：先传全部包、最后传索引，客户端按索引拿到的包必然已在 R2 上。
while IFS= read -r atrd_path; do
  [[ "$atrd_path" == /* && "$atrd_path" != *..* ]] || {
    echo "invalid atrd path: $atrd_path" >&2
    exit 1
  }
  file="$root${atrd_path}"
  [[ -f "$file" ]] || { echo "missing package for index entry: $atrd_path" >&2; exit 1; }
  key="reader${atrd_path}"
  s3 put-object --bucket "$R2_BUCKET" --key "$key" --body "$file" >/dev/null
  s3 get-object --bucket "$R2_BUCKET" --key "$key" readback >/dev/null
  cmp "$file" readback
done < <(jq -er 'to_entries[].value.atrd' "$index")

s3 put-object --bucket "$R2_BUCKET" --key reader/plugins/index.json --body "$index" \
  --content-type application/json --cache-control 'no-cache' >/dev/null
s3 get-object --bucket "$R2_BUCKET" --key reader/plugins/index.json readback >/dev/null
cmp "$index" readback
echo "Mirrored plugin index and packages to R2"
