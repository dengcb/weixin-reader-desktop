#!/usr/bin/env bash
# 镜像发布资产，随后把 latest.json 平台 URL 重写为公共 CDN（签名只覆盖安装包本身，URL 可安全替换）。
set -euo pipefail
: "${R2_BUCKET:?}" "${R2_ENDPOINT:?}" "${GITHUB_REPOSITORY:?}" "${RELEASE_TAG:?}"
CDN_BASE='https://cdn.dengcb.net/reader'
[[ "$RELEASE_TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

release() { gh release "$@" --repo "$GITHUB_REPOSITORY"; }
s3() { aws --endpoint-url "$R2_ENDPOINT" s3api "$@"; }
asset_suffix() {
  case "$1" in
    darwin-aarch64) printf '%s' 'macos-aarch64.app.tar.gz' ;;
    darwin-x86_64) printf '%s' 'macos-x86_64.app.tar.gz' ;;
    windows-x86_64) printf '%s' 'windows-x86_64-setup.exe' ;;
    windows-aarch64) printf '%s' 'windows-aarch64-setup.exe' ;;
    *) return 1 ;;
  esac
}
allowed_asset() {
  [[ "$1" =~ ^weixin-reader-[A-Za-z0-9._-]+$ ]] && return 0
  [[ "$1" == "release-metadata.json" ]] && return 0
  [[ "$1" =~ ^(windows|linux)-[A-Za-z0-9_-]+-release-info\.json$ ]] && return 0
  return 1
}

release view "$RELEASE_TAG" --json tagName,isDraft,isPrerelease,assets > release.json
jq -e --arg tag "$RELEASE_TAG" '.tagName == $tag and (.isDraft or .isPrerelease | not)' release.json >/dev/null
mkdir assets
release download "$RELEASE_TAG" -D assets
index=assets/latest.json
version="${RELEASE_TAG#v}"
jq -e --arg version "$version" '
  .version == $version
  and ((.platforms | keys | sort) == ["darwin-aarch64","darwin-x86_64","windows-aarch64","windows-x86_64"])
' "$index" >/dev/null
jq -r '.plugins.updater.pubkey' "$root/src-tauri/tauri.conf.json" | base64 -d > updater.pub

for platform in darwin-aarch64 darwin-x86_64 windows-aarch64 windows-x86_64; do
  suffix=$(asset_suffix "$platform")
  name="weixin-reader-${version}-${suffix}"
  expected="https://github.com/${GITHUB_REPOSITORY}/releases/download/${RELEASE_TAG}/${name}"
  jq -e --arg platform "$platform" --arg expected "$expected" \
    '.platforms[$platform].url == $expected' "$index" >/dev/null
  signature=$(jq -er --arg platform "$platform" '.platforms[$platform].signature' "$index")
  file_signature=$(tr -d '\n' < "assets/${name}.sig")
  [[ "$signature" == "$file_signature" ]]
  printf '%s' "$signature" | base64 -d > "${name}.minisig"
  minisign -Vm "assets/${name}" -p updater.pub -x "${name}.minisig"
done

for sums in assets/*SHA256SUMS.txt; do
  [[ -f "$sums" ]] || continue
  (cd assets && sha256sum --check "${sums##*/}")
done
for file in assets/*; do
  name=${file##*/}
  [[ "$name" == "latest.json" ]] && continue
  allowed_asset "$name" || {
    echo "unexpected asset: $name" >&2
    exit 1
  }
done

for file in assets/*; do
  name=${file##*/}
  [[ "$name" == "latest.json" ]] && continue
  key="reader/$RELEASE_TAG/$name"
  s3 put-object --bucket "$R2_BUCKET" --key "$key" --body "$file" >/dev/null
  s3 get-object --bucket "$R2_BUCKET" --key "$key" readback >/dev/null
  cmp "$file" readback
done

latest=$(release view --json tagName --jq .tagName)
if [[ "$latest" == "$RELEASE_TAG" ]]; then
  # 上游 manifest 指向 GitHub，改写为上方已镜像的 CDN 路径
  jq --arg from "https://github.com/${GITHUB_REPOSITORY}/releases/download/${RELEASE_TAG}/" \
     --arg to "${CDN_BASE}/${RELEASE_TAG}/" \
     '(.platforms[].url) |= (if startswith($from) then ($to + .[($from | length):]) else . end)' \
     "$index" > latest-cdn.json
  jq -e --arg prefix "${CDN_BASE}/${RELEASE_TAG}/" \
     'all(.platforms[]; (.url | startswith($prefix)))' latest-cdn.json >/dev/null
  s3 put-object --bucket "$R2_BUCKET" --key reader/latest.json --body latest-cdn.json \
    --content-type application/json --cache-control 'no-cache' >/dev/null
  s3 get-object --bucket "$R2_BUCKET" --key reader/latest.json readback >/dev/null
  cmp latest-cdn.json readback
  echo "Published reader/latest.json for $RELEASE_TAG (CDN URLs)"
else
  echo "Mirrored $RELEASE_TAG. GitHub latest is $latest."
fi
