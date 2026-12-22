# 架构支持、文件布局与安全机制

[手册首页](Home.md) · [完整功能图解](Guide.md) · [安装与更新](Installation.md) · [命令行参考](CLI.md) · [故障恢复](Recovery.md)

本页汇总 PVESail 的 **amd64 / arm64 架构支持矩阵**、宿主机文件与目录布局、托管 systemd 服务以及内置安全机制，便于管理员在生产或测试节点变更前进行审计与核对。

---

## 1. amd64 与 arm64（PVE 9.2+）功能支持矩阵

PVESail 同时构建并提供 `pvesail-linux-amd64` 与 `pvesail-linux-arm64`（静态 musl 二进制）。`arm64` 需 **Proxmox VE 9.2+**（目前主要面向 NVIDIA Grace 等 UEFI ARMv9 平台），程序运行期通过 `dpkg --print-architecture` 自动识别宿主架构并调整行为：

| 功能模块 | `amd64`（x86_64） | `arm64`（aarch64，PVE 9.2+） |
| --- | --- | --- |
| 在线 / 离线安装脚本 | 自动匹配 `pvesail-linux-amd64` 与对应 SHA-256 | 自动匹配 `pvesail-linux-arm64` 与对应 SHA-256 |
| 菜单 `1` 换源与升级 | 写入 DNS、中科大 Debian / PVE / **Ceph** 源并升级 | 写入 DNS、中科大 Debian / PVE 源并升级；**自动跳过 Ceph 源**（Proxmox Ceph 仓库不提供 arm64 包） |
| 菜单 `2` 去订阅与仓库提示 | 完整支持 | 完整支持 |
| 菜单 `3` 概要页增强与 UPS | 完整支持（功耗依赖 `turbostat` / `powercap`） | 支持界面与标准传感器/UPS；封装功耗取决于平台硬件接口 |
| 菜单 `4 → 1 → 8` 基础 IOMMU | Intel 写 `intel_iommu=on iommu=pt`，AMD 写 `amd_iommu=on iommu=pt`，清理旧 i915 SR-IOV 参数 | 写 `iommu.passthrough=1`（arm64 SMMU 由固件/ACPI 启用，无需 `intel_iommu`/`amd_iommu`） |
| 菜单 `4 → 1 → 1..7` Intel 整卡 / SR-IOV | 完整支持（需对应硬件与内核） | **禁止执行**（`require_amd64` 拦截，提示使用通用入口或手动配置） |
| 菜单 `4 → 3` Intel 核显固件 | 完整支持 | **禁止执行**（仅支持 amd64） |
| 菜单 `4 → 4 → 1..3` VM GPU/SR-IOV 分配 | 完整支持 | **禁止执行**（`4 → 4 → 4/5` 卸载与只读清单仍可用） |
| 菜单 `5` AMD P-State 模式 | 适用于 x86 AMD CPU | **禁止执行**（提示改用菜单 `6` 调整 governor/频率） |
| 菜单 `6` CPU 工作模式 | Intel / AMD 展示 4 档 EPP 预设 + 手动 Governor + 主频限制 | 识别为 `ARM`，展示简化菜单（`2` 手动 Governor、`3` 自动推荐、`4` 主频限制、`p`/`r` 开机策略） |
| 菜单 `7 → 8/9` LXC 镜像与诊断 | 自动优先探测 `debian-13-standard_*_amd64.tar.*` | 自动优先探测 `debian-13-standard_*_arm64.tar.*` |
| 菜单 `7` / `8` / `9` / `10` / `12` | 完整支持 | 完整支持（注意 `8` 的已知预检限制见[存储文档](Storage.md)） |

---

## 2. PVESail 自有目录与文件

| 路径 | 权限/归属 | 用途说明 |
| --- | --- | --- |
| `/usr/local/bin/pvesail` | `root:root` `0755` | 主程序二进制（开机策略与功耗采样服务依赖此固定路径） |
| `/usr/local/pvesail-previous-*` | `root` | 安装脚本覆盖旧版时自动保留的旧二进制备份 |
| `/usr/local/lib/pvesail/overview-baseline-cache.sh` | `0755` | 概要页基线最大值缓存脚本 |
| `/usr/local/lib/pvesail/disk-smart-cache.sh` | `0755` | 磁盘 SMART 与温度缓存脚本 |
| `/var/lib/pvesail/` | 状态根目录 | 存放配置、备份、隔离源、导出的附件与事件记录 |
| `/var/lib/pvesail/backups/` | 备份目录 | 按时间戳与用途命名的文件与 `snapshot.json` 备份 |
| `/var/lib/pvesail/quarantined-sources/` | 隔离目录 | 换源时隔离的错误或重复 APT 源文件及 `manifest.tsv` |
| `/var/lib/pvesail/overview.conf` | `0644`（`www-data` 可读） | 概要页 13 项显示字段开关与对齐布局（`left`/`right`/`center`/`tile`） |
| `/var/lib/pvesail/nut-target` | `0644`（`www-data` 可读） | 远程 NUT UPS 目标地址（不含账号密码） |
| `/var/lib/pvesail/cpu-settings.json` | `0644` | CPU 开机自动应用的 Governor 与 EPP 配置（Schema v1） |
| `/var/lib/pvesail/passthrough-state.json` | `0644` | 直通模式（整卡 / SR-IOV）、VM 变更记录与群晖托管 USB 参数段状态 |
| `/var/lib/pvesail/assets/` | `0644` | 菜单 `4 → 8` 导出的第三方驱动源码、Windows 工具及 `manifest.json` |
| `/run/pvesail-power/package-power-cache` | 运行时内存目录 | CPU 封装功耗实时缓存（`www-data` 可读，30 秒内有效） |

---

## 3. 托管的 systemd 服务与定时器

以下 7 个单元在对应功能启用时创建，在完整卸载（`--uninstall`）时按内容校验后自动停止、禁用、归档并移除：

| 单元名称 | 类型 | 触发周期 / 时机 | 执行命令 |
| --- | --- | --- | --- |
| `pvesail-cpu-settings.service` | `oneshot` | 开机（`multi-user.target`，在模块与 sysctl 之后） | `/usr/local/bin/pvesail --apply-cpu-settings` |
| `pvesail-package-power.timer` | `timer` | 开机 5 秒后启动，非活动 5 秒后重启 | 触发 `pvesail-package-power.service` |
| `pvesail-package-power.service` | `exec` | 常驻（每 5 秒刷新功耗缓存） | `ExecStartPre`: `--cache-package-power`；`ExecStart`: `--watch-package-power` |
| `pvesail-overview-baseline-cache.timer` | `timer` | 开机 20 秒后，每 10 分钟 | 触发 `pvesail-overview-baseline-cache.service` |
| `pvesail-overview-baseline-cache.service` | `oneshot` | 由 timer 触发 | `/usr/local/lib/pvesail/overview-baseline-cache.sh` |
| `pvesail-disk-smart-cache.timer` | `timer` | 开机 30 秒后，每 5 分钟 | 触发 `pvesail-disk-smart-cache.service` |
| `pvesail-disk-smart-cache.service` | `oneshot` | 由 timer 触发 | `/usr/local/lib/pvesail/disk-smart-cache.sh` |

---

## 4. 可能写入或修改的系统文件

- **PVE Web 与组件**：`/usr/share/perl5/PVE/API2/Nodes.pm`、`/usr/share/pve-manager/js/pvemanagerlib.js`、`/usr/share/pve-manager/index.html.tpl`、`/usr/share/javascript/proxmox-widget-toolkit/proxmoxlib.js`、`/usr/share/perl5/PVE/APLInfo.pm`、`/usr/share/perl5/PVE/CLI/pveceph.pm`
- **软件源、网络与校时**：`/etc/resolv.conf`、`/etc/apt/sources.list`、`/etc/apt/sources.list.d/{proxmox,ceph}.sources`、`/etc/sysctl.d/99-pvesail-ipv6-slaac.conf`、`/etc/chrony/chrony.conf` 或 `/etc/systemd/timesyncd.conf`
- **启动、直通与存储**：`/etc/default/grub`、`/etc/kernel/cmdline`、`/etc/modules`、`/etc/initramfs-tools/modules`、`/etc/modprobe.d/99-pvesail-whole-gpu.conf`、`/etc/sysfs.d/99-pvesail-i915-sriov.conf`、`/etc/udev/rules.d/99-pvesail-i915-vf-vfio.rules`、`/etc/pve/qemu-server/<VMID>.conf`、`/etc/pve/storage.cfg`

---

## 5. 内置安全与可靠性机制

1. **原子写入与符号链接检查**：关键配置经临时文件原子替换（`write_file_atomic`）；对配置文件、隔离源文件与卸载目标均执行 `symlink_metadata` 校验，拒绝跟随异常符号链接。
2. **快照事务与自动回滚**：LXC 换源、NTP 配置、CPU 调频、启动参数、直通配置均在修改前捕获 `snapshot.json`；校验失败或服务刷新失败时自动恢复原文件。
3. **保护外部定制**：概要补丁检测到旧版标记或未知定制时拒绝叠加；托管 systemd 单元若被手工修改或存在 drop-in（`*.d/*.conf`），程序拒绝覆盖并在卸载计划中标记阻塞。
4. **低权限 Web 隔离**：概要配置、远程 NUT 目标与功耗缓存均与 Web 进程权限隔离，`--diagnose-overview` 会以 `runuser -u www-data` 模拟低权限验证可读性。
5. **Web Shell 断连防护**：`3 → 1` 检测到运行于 PVE Web Shell 时自动后台延迟重启 Web 服务；`--uninstall` 直接拒绝在 Web Shell 中执行，强制通过 SSH 或本地控制台操作。
6. **严禁不安全的硬件探测**：不直接读写原始 EC I/O 端口，不自动编译或加载 Super I/O 驱动；内置驱动源码仅通过 `4 → 8` 显式导出供管理员自行评估。
