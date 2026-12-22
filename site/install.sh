#!/usr/bin/env bash
# PVESail official installer. Downloads and verifies the latest official release archive.
set -euo pipefail
repo='margrop/PVESail'
archive='pvesail-offline.tar.gz'
dest=/usr/local/bin/pvesail
version=''
fail() { echo "PVESail: $*" >&2; exit 1; }
case "${1:-}" in
  --help|-h) echo '用法：bash install.sh [--report]；默认不发送统计。--report 仅提交本次安装结果及程序版本。'; exit 0 ;;
  ''|--report) ;;
  *) fail '未知参数，请使用 --help' ;;
esac
(( $# <= 1 )) || fail '参数过多'
case "$(uname -m)" in
  x86_64) arch=amd64 ;;
  aarch64|arm64) arch=arm64 ;;
  *) fail '需要 Linux amd64 或 arm64' ;;
esac
bin="pvesail-linux-$arch"
(( EUID == 0 )) || fail '请使用 root 在 PVE 9.x 节点运行'
[[ $(uname -s) == 'Linux' && $(dpkg --print-architecture) == "$arch" ]] || fail "需要 Linux $arch"
[[ $(dpkg-query -W -f='${Version}' pve-manager) == 9.* ]] || fail '仅适用于 PVE 9.x'
for cmd in curl tar sha256sum awk mktemp; do
  command -v "$cmd" >/dev/null 2>&1 || fail "缺少依赖命令：$cmd"
done
[[ ! -L $dest && ( ! -e $dest || -f $dest ) ]] || fail '目标路径异常'
event=install
if [[ -f $dest ]]; then event=update; fi
report=${1:-}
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
latest_url=$(curl -qfsSLI --proto '=https' --proto-redir '=https' --connect-timeout 12 --max-time 30 --retry 2 \
  -o /dev/null -w '%{url_effective}' "https://github.com/$repo/releases/latest") || fail '无法获取最新正式版本信息'
version=${latest_url##*/}
[[ $latest_url == "https://github.com/$repo/releases/tag/"* && $version =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail '无法解析最新正式版本号'
release_base="https://github.com/$repo/releases/download/$version"
curl -qfsSL --proto '=https' --proto-redir '=https' --connect-timeout 12 --max-time 30 --retry 2 \
  "$release_base/SHA256SUMS" -o "$workdir/SHA256SUMS" || fail '下载校验清单失败'
curl -qfSL --proto '=https' --proto-redir '=https' --connect-timeout 12 --max-time 180 --retry 2 \
  "$release_base/$archive" -o "$workdir/$archive" || fail "下载 $archive 失败"
expected_archive=$(awk -v name="$archive" '$2 == name || $2 == "*" name {print $1; exit}' "$workdir/SHA256SUMS")
[[ $expected_archive =~ ^[[:xdigit:]]{64}$ ]] || fail "校验清单缺少 $archive"
printf '%s  %s\n' "$expected_archive" "$workdir/$archive" | sha256sum -c - >/dev/null || fail '压缩包 SHA-256 校验失败，原文件未改动'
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
echo "PVESail $version 已安装。运行 pvesail --help 查看命令，运行 pvesail 打开菜单。"
