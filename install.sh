#!/usr/bin/env bash
# PVESail · 轻舟 — install a trusted local Linux amd64/arm64 build.
set -euo pipefail

version='v0.2.0'
dest=/usr/local/bin/pvesail
die() { printf 'PVESail: %s\n' "$*" >&2; exit 1; }

case "$(uname -m)" in
  x86_64) arch=amd64 ;;
  aarch64|arm64) arch=arm64 ;;
  *) die "需要 Linux amd64 或 arm64" ;;
esac
binary="pvesail-linux-$arch"

case "${1:-}" in
  -h|--help)
    echo "用法：bash install.sh [本地程序路径 | --offline]"
    echo "默认安装 target/release/pvesail。--offline 使用脚本旁的 $binary 和 SHA256SUMS。"
    exit 0 ;;
esac
(( $# <= 1 )) || die "请使用 --help 查看用法"
dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
src=${1:-"$dir/target/release/pvesail"}
if [[ $src == --offline ]]; then
  src=$dir/$binary
elif [[ $src == -* ]]; then
  die "未知参数，请使用 --help 查看用法"
fi
(( EUID == 0 )) || die "请在 PVE 9.x 宿主机上以 root 执行"
[[ $(uname -s) == 'Linux' && $(dpkg --print-architecture) == "$arch" ]] || die "需要 Linux $arch"
[[ $(dpkg-query -W -f='${Version}' pve-manager) == 9.* ]] || die "需要 PVE 9.x"
[[ -f $src && ! -L $src ]] || die "找不到本地普通文件 $src"
[[ ! -L $dest && ( ! -e $dest || -f $dest ) ]] || die "安装目标异常"
tmp=$(mktemp "$dest.new.XXXXXXXX")
trap 'rm -f -- "$tmp"' EXIT
cat -- "$src" > "$tmp"
if [[ ${1:-} == --offline ]]; then
  expected=$(awk -v f="$binary" '$2 == f || $2 == "*" f {print $1; exit}' "$dir/SHA256SUMS")
  [[ $expected =~ ^[[:xdigit:]]{64}$ ]] || die "清单缺少 $binary"
  printf '%s  %s\n' "$expected" "$tmp" | sha256sum -c - || die "校验失败"
fi
chmod 0755 "$tmp"
[[ $("$tmp" --version) == "PVESail $version" ]] || die "程序与安装脚本版本不一致"
if [[ -f $dest ]]; then
  saved=$(mktemp -d /usr/local/pvesail-previous-XXXXXXXX)
  cp -p -- "$dest" "$saved/pvesail"
  cmp -s "$dest" "$saved/pvesail" || die "旧程序备份校验失败"
  echo "旧程序备份 $saved/pvesail"
fi
mv -T -- "$tmp" "$dest"
echo "PVESail $version 已安装到 ${dest}。运行 pvesail --help 查看用法。"
