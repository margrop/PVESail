#!/usr/bin/env bash
# PVESail official installer. The Linux build inserts per-architecture SHA-256 before deployment.
set -euo pipefail
digest_amd64=NOT_BUILT
digest_arm64=NOT_BUILT
base=https://pvesail.margrop.net
dest=/usr/local/bin/pvesail
version=v0.1.0
fail() { echo "PVESail: $*" >&2; exit 1; }
case "$(uname -m)" in
  x86_64) arch=amd64; digest=$digest_amd64 ;;
  aarch64|arm64) arch=arm64; digest=$digest_arm64 ;;
  *) fail '需要 Linux amd64 或 arm64' ;;
esac
case "${1:-}" in
  --help|-h) echo '用法：bash install.sh [--report]；默认不发送统计。--report 仅提交本次安装结果及程序版本。'; exit 0 ;;
  ''|--report) ;;
  *) fail '未知参数，请使用 --help' ;;
esac
(( $# <= 1 )) || fail '参数过多'
(( EUID == 0 )) || fail '请使用 root 在 PVE 9.x 节点运行'
[[ $(uname -s) == 'Linux' && $(dpkg --print-architecture) == "$arch" ]] || fail "需要 Linux $arch"
[[ $(dpkg-query -W -f='${Version}' pve-manager) == 9.* ]] || fail '仅适用于 PVE 9.x'
[[ $digest =~ ^[a-f0-9]{64}$ ]] || fail '请使用官网已构建的安装脚本'
[[ ! -L $dest && ( ! -e $dest || -f $dest ) ]] || fail '目标路径异常'
event=install
if [[ -f $dest ]]; then event=update; fi
report=${1:-}
tmp=$(mktemp "$dest.new.XXXXXXXX")
finish() {
  local status=$?
  rm -f -- "$tmp"
  if [[ $report == --report ]]; then
    if (( status != 0 )); then event=failure; fi
    curl -qfsS --max-time 4 -H 'Content-Type: application/json' \
      -d "{\"version\":\"$version\",\"event\":\"$event\"}" \
      https://pvesail-telemetry.margrop.net/api/events >/dev/null 2>&1 || echo '统计未送达，不影响安装结果。' >&2
  fi
  exit "$status"
}
trap finish EXIT
curl -qfS --proto '=https' --connect-timeout 12 --max-time 180 --retry 2 "$base/pvesail-linux-$arch" -o "$tmp"
printf '%s  %s\n' "$digest" "$tmp" | sha256sum -c - || fail '程序校验失败，原文件未改动'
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
