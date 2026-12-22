# 按任务使用菜单

[手册首页](Home.md) · [完整功能图解](Guide.md) · [命令参考](CLI.md) · [架构与安全](Architecture-and-Files.md) · [恢复指南](Recovery.md)

编号来自当前主菜单。例如 **3 → 2** 表示先选“修改 PVE 概要信息”，再选“查看概要增强状态和依赖”。只做诊断时优先使用命令行，菜单启动会检查并可能修改畸形 Deb822 软件源。

## 在概要页显示温度、风扇和功耗（详见[概要增强图解](Monitoring.md)）

1. 用 `pvesail --diagnose-overview` 查看现有补丁、依赖及备份。用 **3 → 3** 检查标准 hwmon/IPMI 是否提供风扇数据。没有读数时先核实硬件支持。
2. 准备 SSH 或本地控制台。在维护窗口选择 **3 → 1** 安装或修复。该功能修改 `Nodes.pm`、`pvemanagerlib.js` 和 `index.html.tpl`，并部署后台缓存定时器。重启 `pveproxy`、`pvedaemon` 时网页终端可能断开（检测到 PVE Web Shell 时会延迟后台重启）。
3. 在 **3 → 7** 调整 13 项字段及对齐方式（`left`/`right`/`center`/`tile`），设置保存在 `/var/lib/pvesail/overview.conf`。需要 UPS 时分别用 **3 → 5** 配置 APC USB 或 **3 → 8** 测试远程 NUT（二者互斥）。
4. 强制刷新浏览器，复查 **3 → 2**。只有功耗缺失时，用 `pvesail --overview-package-power` 与 `--sample-package-power` 区分采样问题和缓存/页面显示问题。

**2** 单独修改 `proxmoxlib.js` 中的提示显示，不改变订阅状态或软件仓库访问权限。

## 软件源与模板（详见[软件源与系统维护图解](System.md)）

- **7 → 5** 查看当前软件源。**1** 会处理 DNS、中科大 Debian、PVE、Ceph 源（**arm64 平台自动跳过 Ceph 源**），隔离错误或重复源文件到 `/var/lib/pvesail/quarantined-sources`，随后执行 `dpkg --configure -a`、`apt-get update` 和 `dist-upgrade -y`。先核对集群升级计划、软件源授权和可用空间。
- 只有容器模板下载失败时，先用 **7 → 9**（自动按本机 `amd64`/`arm64` 架构匹配 Debian 13 模板）检查模板名、镜像与存储，再按需用 **7 → 8** 切换镜像、刷新索引，之后重复诊断。无需为了模板下载执行整机升级。
- **10 → 1** 查看主机健康报告，**10 → 4** 检查外部站点，**10 → 3** 显示本地更新方法（不联网下载），请参阅[更新说明](Installation.md)。

## 调频与设备直通（详见[CPU 调频](Monitoring.md) · [直通图解](Passthrough.md)）

- **5** 调整 AMD x86 P-State 驱动模式（arm64 不可用），**6** 选择 governor、EPP 预设或频率上下限（ARM 平台展示 `2` 手动、`3` 自动、`4` 频率限制）。变更前后分别运行 `pvesail --diagnose-cpu`。若通过 **6 → p** 设置开机应用，重启后检查 `systemctl status pvesail-cpu-settings.service`。
- **4 → 1** 配置 IOMMU 和核显模式：
  - **amd64**：显式分流整卡 VFIO（`4 → 1 → 1`，可能使宿主机显示、转码失效）与 Intel SR-IOV（`4 → 1 → 3`，需核对内核、驱动与硬件支持）；重启后用 `lspci -nnk` 与 `4 → 1 → 6` / `4 → 1 → 2` 验证，再进入 **4 → 4** 分配设备。
  - **arm64**：仅使用 **4 → 1 → 8** 写入 `iommu.passthrough=1` 与基础 VFIO 模块（SMMU 由固件/ACPI 启用）；Intel 整卡/SR-IOV/固件与 `4 → 4 → 1..3` 分配向导均限制为 `amd64` 专用。
- **4 → 5** 编辑 VM 的 raw args，**4 → 6** 管理群晖虚拟 USB 引导。先保存原 VM 配置。通过 `qm showcmd` 只能确认命令能生成，还要验证来宾启动与关机。
- **4 → 7** 的 AMD GPU 重置 hook 尚未完成真实硬件验证，可能导致主机卡死。**4 → 8** 导出内置附件与 `manifest.json`，导出不会自动安装驱动。项目不内嵌 AMD GOP vBIOS ROM；需要时自行准备与平台匹配的可信 ROM，参考来源见仓库根目录的 [`THIRD_PARTY.md`](../../THIRD_PARTY.md)。

## 启动、网络与存储（详见[系统维护](System.md) · [存储与共享图解](Storage.md)）

- **7** 管理 IPv6 SLAAC、内核卸载/启动锁定和 NTP/时区。删除内核前保留一个验证可启动的备用内核。**9** 改变下次启动的网卡命名（`net.ifnames=0 biosdevname=0`），先核对网桥和管理网口映射，并准备带外登录。
- **12** 查看存储、ZFS 和共享设置，或安装 Samba / NFS 服务。**8** 会移除 `local-lvm` 薄池并扩容 `local`（最终确认框为 `[Y/n]`，默认继续）。先核对所有 VM、容器及快照引用，把数据迁出并验证独立备份；任何引用或备份情况不明时停止操作（v0.1.0 预检限制见[存储文档](Storage.md#8-合并-local-lvm-到-local)）。
- **11** 在总确认后依次执行换源升级（`1`）、提示修改（`2`）、概要增强（`3 → 1`）和基础 IOMMU/VFIO 配置（实际调用 `enable_iommu`，即 `4 → 1 → 8`，不绑定整卡也不启用 SR-IOV），自动确认部分步骤。中途失败时先核实已完成的变更，避免直接重跑。
