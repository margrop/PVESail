#!/usr/bin/env bash
# PVESail official installer. Downloads and verifies the latest official release archive.
set -euo pipefail
repo='margrop/PVESail'
cnb_repo='margrop/PVESail'
archive='pvesail-offline.tar.gz'
dest=/usr/local/bin/pvesail
version=''
source_mode="${PVESAIL_SOURCE:-auto}"
report=''
fail() { echo "PVESail: $*" >&2; exit 1; }
usage() {
  cat <<'EOF'
用法：bash install.sh [--source auto|cnb|github|ghfast|ghproxy|llkk] [--report]
  --source <线路>  指定下载线路（也可通过环境变量 PVESAIL_SOURCE 设置），默认 auto
                   cnb=CNB 国内加速，github=GitHub 原版，ghfast/ghproxy/llkk=第三方加速
  --report         自愿上报本次安装结果及程序版本（默认关闭）
EOF
}
while (( $# > 0 )); do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --report) report='--report'; shift ;;
    --source|--mirror)
      (( $# >= 2 )) || fail "参数 $1 缺少线路名称"
      source_mode="$2"; shift 2 ;;
    --source=*|--mirror=*)
      source_mode="${1#*=}"; shift ;;
    *) fail "未知参数：${1}，请使用 --help 查看用法" ;;
  esac
done
case "$source_mode" in
  auto|cnb|github|ghfast|ghproxy|llkk) ;;
  *) fail "不支持的下载线路：${source_mode}（可选：auto、cnb、github、ghfast、ghproxy、llkk）" ;;
esac
case "$(uname -m)" in
  x86_64) arch=amd64 ;;
  aarch64|arm64) arch=arm64 ;;
  *) fail '需要 Linux amd64 或 arm64' ;;
esac
bin="pvesail-linux-$arch"
(( EUID == 0 )) || fail '请使用 root 在 PVE 9.x 节点运行'
[[ $(uname -s) == 'Linux' && $(dpkg --print-architecture) == "$arch" ]] || fail "需要 Linux $arch"
[[ $(dpkg-query -W -f='${Version}' pve-manager) == 9.* ]] || fail '仅适用于 PVE 9.x'
for cmd in curl tar sha256sum awk sed mktemp; do
  command -v "$cmd" >/dev/null 2>&1 || fail "缺少依赖命令：$cmd"
done
[[ ! -L $dest && ( ! -e $dest || -f $dest ) ]] || fail '目标路径异常'
event=install
if [[ -f $dest ]]; then event=update; fi
workdir=$(mktemp -d /tmp/pvesail-install-XXXXXXXX)
tmp=''
finish() {
  local status=$?
  rm -rf -- "$workdir"
  [[ -n $tmp ]] && rm -f -- "$tmp"
  if [[ $report == --report && -n $version ]]; then
    if (( status != 0 )); then event=failure; fi
    curl -qfsS --max-time 4 -H 'Content-Type: application/json' \
      -d "{\"version\":\"$version\",\"event\":\"$event\"}" \
      https://pvesail-telemetry.margrop.net/api/events >/dev/null 2>&1 || echo '统计未送达，不影响安装结果。' >&2
  fi
  exit "$status"
}
trap finish EXIT

source_label() {
  case "$1" in
    cnb) echo 'CNB 国内加速' ;;
    github) echo 'GitHub 原版' ;;
    ghfast) echo 'ghfast.top' ;;
    ghproxy) echo 'gh-proxy.net' ;;
    llkk) echo 'gs.llkk.cc' ;;
    *) echo "$1" ;;
  esac
}

source_release_base() {
  local src=$1 ver=$2
  case "$src" in
    cnb) echo "https://cnb.cool/$cnb_repo/-/releases/download/$ver" ;;
    github) echo "https://github.com/$repo/releases/download/$ver" ;;
    ghfast) echo "https://ghfast.top/https://github.com/$repo/releases/download/$ver" ;;
    ghproxy) echo "https://gh-proxy.net/https://github.com/$repo/releases/download/$ver" ;;
    llkk) echo "https://gs.llkk.cc/https://github.com/$repo/releases/download/$ver" ;;
    *) return 1 ;;
  esac
}

resolve_version_from_redirect() {
  local url=$1 prefix=$2 effective tag
  effective=$(curl -qfsSLI --proto '=https' --proto-redir '=https' --connect-timeout 8 --max-time 20 --retry 1 \
    -o /dev/null -w '%{url_effective}' "$url" 2>/dev/null) || return 1
  tag=${effective##*/}
  [[ $effective == "$prefix"* && $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || return 1
  printf '%s\n' "$tag"
}

resolve_version_from_latest_json() {
  local body tag
  body=$(curl -qfsSL --proto '=https' --proto-redir '=https' --connect-timeout 8 --max-time 15 \
    'https://pvesail.margrop.net/latest.json' 2>/dev/null) || return 1
  tag=$(printf '%s' "$body" | sed -n 's/.*"tag"[[:space:]]*:[[:space:]]*"\(v[0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)".*/\1/p' | head -n 1)
  [[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || return 1
  printf '%s\n' "$tag"
}

resolve_version() {
  local mode=$1 tag=''
  case "$mode" in
    github)
      tag=$(resolve_version_from_redirect "https://github.com/$repo/releases/latest" "https://github.com/$repo/releases/tag/") || return 1
      ;;
    cnb)
      tag=$(resolve_version_from_redirect "https://cnb.cool/$cnb_repo/-/releases/latest" "https://cnb.cool/$cnb_repo/-/releases/tag/") \
        || tag=$(resolve_version_from_latest_json) \
        || tag=$(resolve_version_from_redirect "https://github.com/$repo/releases/latest" "https://github.com/$repo/releases/tag/") \
        || return 1
      ;;
    ghfast|ghproxy|llkk)
      tag=$(resolve_version_from_latest_json) \
        || tag=$(resolve_version_from_redirect "https://cnb.cool/$cnb_repo/-/releases/latest" "https://cnb.cool/$cnb_repo/-/releases/tag/") \
        || tag=$(resolve_version_from_redirect "https://github.com/$repo/releases/latest" "https://github.com/$repo/releases/tag/") \
        || return 1
      ;;
    auto)
      tag=$(resolve_version_from_redirect "https://github.com/$repo/releases/latest" "https://github.com/$repo/releases/tag/") \
        || tag=$(resolve_version_from_redirect "https://cnb.cool/$cnb_repo/-/releases/latest" "https://cnb.cool/$cnb_repo/-/releases/tag/") \
        || tag=$(resolve_version_from_latest_json) \
        || return 1
      ;;
  esac
  printf '%s\n' "$tag"
}

case "$source_mode" in
  github) candidates=(github) ;;
  cnb) candidates=(cnb ghfast ghproxy llkk github) ;;
  ghfast) candidates=(ghfast cnb ghproxy llkk github) ;;
  ghproxy) candidates=(ghproxy cnb ghfast llkk github) ;;
  llkk) candidates=(llkk cnb ghfast ghproxy github) ;;
  auto) candidates=(github cnb ghfast ghproxy llkk) ;;
esac

version=$(resolve_version "$source_mode") || fail '无法获取最新正式版本信息'

downloaded_source=''
for src in "${candidates[@]}"; do
  release_base=$(source_release_base "$src" "$version")
  label=$(source_label "$src")
  rm -f -- "$workdir/SHA256SUMS" "$workdir/$archive"
  echo "PVESail: 正在通过 ${label} 下载 ${version}..."
  if ! curl -qfsSL --proto '=https' --proto-redir '=https' --connect-timeout 10 --max-time 30 --retry 1 \
      "$release_base/SHA256SUMS" -o "$workdir/SHA256SUMS"; then
    echo "PVESail: ${label} 下载校验清单失败，尝试下一线路..." >&2
    continue
  fi
  expected_archive=$(awk -v name="$archive" '$2 == name || $2 == "*" name {print $1; exit}' "$workdir/SHA256SUMS")
  if [[ ! $expected_archive =~ ^[[:xdigit:]]{64}$ ]]; then
    echo "PVESail: ${label} 校验清单异常，尝试下一线路..." >&2
    continue
  fi
  if ! curl -qfSL --proto '=https' --proto-redir '=https' --connect-timeout 10 --max-time 180 --retry 1 \
      "$release_base/$archive" -o "$workdir/$archive"; then
    echo "PVESail: ${label} 下载 $archive 失败，尝试下一线路..." >&2
    continue
  fi
  if ! printf '%s  %s\n' "$expected_archive" "$workdir/$archive" | sha256sum -c - >/dev/null 2>&1; then
    echo "PVESail: ${label} 压缩包 SHA-256 校验失败，尝试下一线路..." >&2
    continue
  fi
  downloaded_source="$src"
  break
done

[[ -n $downloaded_source ]] || fail "所有可用线路均未能下载并通过校验 $archive，原文件未改动"

tar -tzf "$workdir/$archive" >/dev/null || fail '压缩包完整性校验失败，原文件未改动'
extract_dir="$workdir/extract"
mkdir -p "$extract_dir"
tar -xzf "$workdir/$archive" --no-same-owner --no-same-permissions -C "$extract_dir" "$bin" SHA256SUMS || fail "解压安装包失败（缺少 $bin 或 SHA256SUMS），原文件未改动"
[[ -f $extract_dir/$bin && ! -L $extract_dir/$bin ]] || fail "压缩包缺少 $bin"
expected_bin=$(awk -v name="$bin" '$2 == name || $2 == "*" name {print $1; exit}' "$workdir/SHA256SUMS")
[[ $expected_bin =~ ^[[:xdigit:]]{64}$ ]] || fail "校验清单缺少 $bin"
printf '%s  %s\n' "$expected_bin" "$extract_dir/$bin" | sha256sum -c - >/dev/null || fail '程序校验失败，原文件未改动'
expected_inner=$(awk -v name="$bin" '$2 == name || $2 == "*" name {print $1; exit}' "$extract_dir/SHA256SUMS")
[[ $expected_inner =~ ^[[:xdigit:]]{64}$ ]] || fail "包内校验清单缺少 $bin"
printf '%s  %s\n' "$expected_inner" "$extract_dir/$bin" | sha256sum -c - >/dev/null || fail '包内程序校验失败，原文件未改动'
tmp=$(mktemp "$dest.new.XXXXXXXX")
cat -- "$extract_dir/$bin" > "$tmp"
chmod 0755 "$tmp"
[[ $("$tmp" --version) == "PVESail $version" ]] || fail '程序版本不匹配'
if [[ -f $dest ]]; then
  backup=$(mktemp -d /usr/local/pvesail-previous-XXXXXXXX)
  cp -p -- "$dest" "$backup/pvesail"
  cmp -s "$dest" "$backup/pvesail" || fail '备份校验失败'
  echo "已备份至 $backup/pvesail"
fi
mv -T -- "$tmp" "$dest"
echo "PVESail $version 已安装（线路：$(source_label "$downloaded_source")）。运行 pvesail --help 查看命令，运行 pvesail 打开菜单。"
