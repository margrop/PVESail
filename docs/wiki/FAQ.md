# 常见问题与排查（FAQ）

[手册首页](Home.md) · [完整功能图解](Guide.md) · [命令行参考](CLI.md) · [故障恢复](Recovery.md)

---

### Q1：PVESail 支持哪些系统和 CPU 架构？
支持 **Proxmox VE 9.x（Debian 13 `trixie`）** 的 **`amd64`** 与 **`arm64`** 宿主机：
- **`amd64`**：完整支持全部功能；
- **`arm64`**：需 **PVE 9.2+**（主要面向 NVIDIA Grace 等 UEFI ARMv9 平台）；换源时自动跳过 Ceph 源，IOMMU 写入 `iommu.passthrough=1`，LXC 自动匹配 `arm64` 模板；Intel 核显 VFIO/SR-IOV/固件、VM GPU 分配向导及 AMD P-State 仅支持 `amd64`。详见[架构支持矩阵](Architecture-and-Files.md#1-amd64-与-arm64pve-92功能支持矩阵)。
- 不支持 Proxmox VE 8.x 及更早版本。

### Q2：为什么直接运行 `pvesail` 还没选菜单就提示修改了文件？
进入交互菜单前，程序会自动执行两项初始化：
1. 修复 `/etc/apt/sources.list.d/*.sources` 中误写为 `Component:` 的畸形 Deb822 字段；
2. 初始化 `/var/lib/pvesail` 状态目录。

若仅需只读查看节点状态，请使用[命令行诊断入口](CLI.md)（如 `pvesail --diagnose-cpu`、`pvesail --diagnose-overview`、`pvesail --diagnose-network`、`pvesail --diagnose-lxc`）。

### Q3：之前装过 PVE Assist，能直接覆盖安装 PVESail 吗？
不建议直接叠加。PVESail 使用独立的 `/var/lib/pvesail` 与 `pvesail-*` 服务，不会自动迁移 `/var/lib/pve-assist`，但两套工具会修改相同的 PVE Web 文件与启动配置。请先备份节点、用原工具还原原版界面并停用旧服务，再安装 PVESail（详见[安装与更新](Installation.md)）。

### Q4：PVE 系统升级后，概要页增强或去订阅提示失效了怎么办？
`pve-manager` 或 `proxmox-widget-toolkit` 升级后会覆盖原文件，属正常现象。建议步骤：
1. 运行 `pvesail --diagnose-overview` 核对补丁状态；
2. 无冲突时运行 `pvesail --repair-overview-if-stale` 与 `pvesail --repair-subscription-if-stale`（或在菜单重新执行 `3 → 1` 与 `2`）；
3. 强制刷新浏览器缓存（`Ctrl+Shift+R`）。

### Q5：概要页上看不到风扇转速，如何排查？
PVESail 出于硬件安全考虑，**只读取内核标准 `hwmon` 和 `IPMI` 暴露的风扇读数**，不会探测原始 EC 端口，也不会自动加载第三方传感器驱动。
- 先在 **3 → 3** 或终端运行 `sensors` / `ipmitool sensor` 确认内核是否已识别风扇；
- 如主板芯片（如 IT87 / NCT6687D）需要额外驱动，可通过 **4 → 8** 导出内置 DKMS 源码归档后自行评估编译。

### Q6：为什么 `pvesail --sample-package-power` 有读数，概要页却不显示功耗？
请按以下顺序定位：
1. `pvesail --overview-package-power`：检查能否读取缓存；
2. `systemctl status pvesail-package-power.service pvesail-package-power.timer`：确认 5 秒后台缓存服务处于 `active`；
3. `pvesail --diagnose-overview`：核对 `/run/pvesail-power/package-power-cache` 对 `www-data` 是否可读、缓存年龄是否超过 30 秒，以及 `overview.conf` 中字段 `5`（`show_power`）是否开启。

### Q7：配置远程 NUT UPS 后，本地 USB UPS 还会显示吗？
不会。通过 **3 → 8** 保存远程目标后，它将成为概要页**唯一**的 UPS 来源；远程离线时明确显示不可用，不会静默切回本地设备。如需恢复本地自动检测或改用 **3 → 5**（APC USB），请先在 **3 → 8** 输入 `off`。

### Q8：整卡核显直通（VFIO）和 Intel 核显 SR-IOV 该怎么选？
- **整卡 VFIO（`4 → 1 → 1`）**：整张核显独占直通给单台 VM，兼容性最佳，但宿主机失去本地显示和宿主机硬解；
- **Intel SR-IOV（`4 → 1 → 3`）**：保留宿主机 PF，切分 `1–7` 个 VF 分配给多台 VM，但依赖对应代际 Intel 核显、BIOS SR-IOV 支持及匹配内核版本的 `i915-sriov-dkms`。先用 **4 → 1 → 2** 确认硬件与内核状态，看到 `NOT READY` 即停止分配 VF。

### Q9：菜单 `8`（合并 `local-lvm`）为什么在单节点上也提示失败？
除了正常的集群/引用/非空薄池拦截外，v0.1.0 在实机测试中已确认存在两处解析限制（详见[存储文档](Storage.md#8-合并-local-lvm-到-local)）：
- `pvesh get /cluster/status --output-format json` 返回顶层 JSON 数组时，v0.1.0 检查顶层 `nodes` 字段会报“缺少 nodes”；
- `storage.cfg` 使用 `vgname` 时，本版解析器匹配 `vg ` 会显示 `vg=not detected`。

遇到预检停止时程序不会删除任何卷；**切勿**为绕过检查去改写 `storage.cfg`。

### Q10：为什么执行 `pvesail --uninstall` 被拒绝或阻塞？
常见原因：
1. **在 PVE Web Shell 中运行**：卸载会还原界面并重启 Web 服务，强制要求在 SSH 或本地控制台执行；
2. **托管文件被手工修改或存在 systemd drop-in（`*.d/*.conf`）**：请先运行 `pvesail --uninstall-preview` 查看具体阻塞项；
3. **概要补丁存在未知定制或损坏**：请先在 **3 → 2** 核对原文件归属。

### Q11：离线 / 内网隔离节点能使用哪些功能？
使用 `bash install.sh --offline` 安装后，本地诊断、CPU 调频与持久化、概要字段调整、内核卸载/锁定、IPv6 SLAAC、NTP 配置、基础 IOMMU 与 VM 向导、存储查询、内置附件导出（`4 → 8`）及本地备份恢复均可离线运行；仅换源、LXC 在线诊断/换源、补装缺失 APT 包、`update-pciids` 及无匹配本地备份时的原版 UI 下载需要联网。
