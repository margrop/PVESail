# 构建、安装与更新

[手册首页](Home.md) · [命令参考](CLI.md) · [恢复与卸载](Recovery.md)

## 官网安装

访问 [PVESail 官网](https://pvesail.margrop.net/#install) 选择在线或离线安装。在线安装脚本自动从 GitHub Releases 获取最新正式版本的 tar.gz 压缩包与 SHA256SUMS，校验压缩包完整性，并按节点架构提取与校验 Linux amd64 或 arm64 程序及版本。它不会启动菜单或安装依赖。勾选自愿统计时，命令会追加 `--report`，只对本次执行生效。[查看统计说明](https://pvesail-telemetry.margrop.net/)。

无外网的节点可以从其他电脑下载[离线包](https://pvesail.margrop.net/pvesail-offline.tar.gz)和[校验清单](https://pvesail.margrop.net/SHA256SUMS)，按官网离线选项中的命令验证并安装。哈希可用于检查下载完整性，无法独立验证发布者身份。

## 1. 构建 Linux 程序

在与目标节点架构兼容的 Linux 环境中构建。建议使用 Debian 13，准备 Rust stable、Cargo、C 链接器及标准构建工具。首次构建通常需要联网获取依赖。源码需要包含 Cargo.lock、src/templates 和 assets 下的全部构建输入。

```sh
rustc --version
cargo test --locked
cargo build --release --locked
./target/release/pvesail -v
sha256sum target/release/pvesail
```

预期输出包含 `PVESail v0.1.0`。保留源码提交号和 SHA-256，使用受信任的渠道传输文件。macOS 原生构建产物不能直接在 PVE 上运行。

## 2. 在节点上检查冲突

将文件放入仅管理员可写的目录，以 root 执行。将第一行结果与构建机记录逐字比对，再运行程序。

```sh
sha256sum ./pvesail
pveversion
dpkg --print-architecture
type -a pvesail pve-assist
ls -ld /usr/local/bin/pvesail /var/lib/pvesail
systemctl list-unit-files 'pvesail*' 'pve-assist*'
```

全新节点可能提示命令或目录不存在。如果已有安装，先保存旧程序、状态目录和相关 systemd 单元到节点外，检查正在运行的服务及其启动路径。PVESail 使用 /var/lib/pvesail 和 pvesail-* 服务，不会迁移 /var/lib/pve-assist。不要直接复制旧状态目录。两套程序仍会修改相同的 PVE 文件，切换前请用原工具恢复界面，核对启动参数、VM hook、直通绑定与旧服务，避免同时运行。PVESail 检测到旧界面标记时会拒绝叠加补丁。

## 3. 安装并运行

以下命令仅在目标路径不存在时安装，避免直接覆盖原程序或写入符号链接。开机设置及功耗采样服务使用这个固定路径。

```sh
dest=/usr/local/bin/pvesail
if [ -e "$dest" ] || [ -L "$dest" ]; then
  echo "目标已存在，请先核对旧安装"
else
  install -o root -g root -m 0755 ./pvesail "$dest" && "$dest" -v
fi
```

手动复制不会安装系统依赖。根据功能检查 `curl`、`gzip`、`bash`、`systemctl`、`apt-get`、`qm`、`pvesh` 等命令。先执行 `/usr/local/bin/pvesail --diagnose-cpu`。确认允许自动修复 Deb822 软件源并创建状态目录后，再运行 `/usr/local/bin/pvesail`。主菜单输入 0 退出。

## 更新与外部请求

更新时重新构建并验证，备份旧文件，选维护窗口停止相关采样服务，核对目标是预期的普通文件，再替换程序并恢复原先启用的服务。对比更新前后的诊断结果。

- 在可信源码目录构建后，可以用 `bash install.sh` 安装本地 target/release/pvesail，或用 `bash install.sh ./pvesail` 指定已验证的程序。安装器以 root 执行程序检查版本，请先独立核对哈希与来源。已有程序备份到 /usr/local/pvesail-previous-*。
- 离线安装时，把 install.sh、与节点架构匹配的 pvesail-linux-amd64 或 pvesail-linux-arm64 和可信的 SHA256SUMS 放在同一目录，执行 `bash install.sh --offline`。清单需包含对应程序文件的 SHA-256。
- 仓库根目录和离线包中的安装脚本不会下载程序、上报事件、修复软件源或自动进入菜单。菜单 10 → 3 仅显示更新说明。
- 网络诊断、模板检查、换源、固件下载和部分恢复操作也可能联网。隔离环境中先按[命令参考](CLI.md)选择入口。
