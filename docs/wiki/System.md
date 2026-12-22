# 软件源、系统维护与启动

[实机图解目录](Guide.md) · [架构与安全](Architecture-and-Files.md) · [恢复指南](Recovery.md)

## 1 换源并升级系统

**只想修复模板下载时直接跳到 [7 → 9](#容器模板)**。先用 **7 → 5** 查看 DNS、Debian、Ceph、PVE 源和模板地址。图中 PVE 已用中科大镜像，组件为 `pve-no-subscription`，下方的模板 URL 是另一项配置。

![软件源报告末尾的 PVE 仓库及容器模板 URL](images/sources.png)

**1** 会备份相关配置，设置 DNS（`223.5.5.5`、`8.8.8.8`、`1.1.1.1`）和中科大 Debian、PVE、Ceph 源，隔离畸形或冲突源文件到 `/var/lib/pvesail/quarantined-sources/`，再运行 `dpkg --configure -a`、APT 更新和 `dist-upgrade -y`。**arm64 平台会自动跳过 Ceph 源**（Proxmox Ceph 仓库不提供 arm64 包）。核对企业订阅、集群升级顺序、Ceph 版本、第三方仓库、内部域名解析和根分区空间后再确认。完成后还可以单独选择 LXC 镜像。

![选项 1 的整机升级确认，本次停在这里](images/upgrade.png)

复查 **7 → 5**、`apt-cache policy pve-manager`、`dpkg --audit` 和 **7 → 6**。若包配置中断，先读 APT 日志。**10 → 2 → 4** 可恢复软件源配置，已经升级的软件包需另外处理。

## 2 订阅与仓库提示

确认后修改前端 `proxmoxlib.js` 等相关文件，刷新缓存版本并重启 pveproxy。重新登录或强制刷新，检查无订阅弹窗和概要页黄色提示。订阅资格、仓库访问权限保持原状。恢复入口为 **10 → 2 → 3**。

![选项 2 对前端和管理服务的影响](images/notice.png)

## 7 系统维护

![系统维护的九个子选项](images/system.png)

### 内核与启动

1. **7 → 6** 查看当前内核、EFI/BIOS、命令行和引导工具。本机以 EFI 启动，同时报告缺少 `/etc/kernel/proxmox-boot-uuids`。单凭 EFI 无法确定由哪个工具维护启动项。先核对 GRUB、ESP 挂载和实际引导路径。
2. **7 → 3** 查看内核列表。图中有两个自动选择的版本，无手动固定项。继续后输入完整版本即可固定，输入 `unpin` 解除，留空取消。提交前确认目标内核、initramfs 和所需驱动已准备好。
3. **7 → 7** 确认后按当前配置刷新 GRUB 或 Proxmox Boot Tool。刷新失败时暂停重启。维护窗口重启后用 `uname -r` 和 `cat /proc/cmdline` 验证。
4. **7 → 2** 查看内核包，输入单个精确的内核或头文件包名。确认后执行 APT 清除。程序拒绝删除当前运行内核。另保留一个已验证的备用内核，并检查固定版本和 DKMS 依赖。

![EFI 启动与 Boot Tool 诊断](images/boot.png)

![固定前区分手动与自动选择的内核](images/pin.png)

### IPv6 与时间

**7 → 1** 输入实际接收路由通告的接口，例如管理地址所在的网桥。确认后立即应用 `accept_ra=2`、`autoconf=1`，写入 `/etc/sysctl.d/99-pvesail-ipv6-slaac.conf`。用 `ip -6 addr` 和 `ip -6 route` 检查地址及默认路由。上游需发送 RA，启用前评估路由变化。

**7 → 4** 中选 **1** 使用阿里云时间源，**2** 自填服务器列表，**3** 设置时区，默认 Asia/Shanghai。设置时间源前确认只有一个受支持的活动服务（chrony 或 systemd-timesyncd）。用 `timedatectl` 核对时区和同步状态，按服务选用 `chronyc sources -v` 或 `timedatectl timesync-status` 检查实际来源。

![NTP 和时区菜单](images/ntp.png)

### 容器模板

**7 → 9** 先输入模板文件名，再输入存储 ID。两次留空会优先探测本机架构的 Debian 13 模板和 local。也可以在终端执行以下命令。

```sh
pvesail --diagnose-lxc "" local
```

![索引、签名文件格式、模板头部及 local 可用容量](images/template.png)

本次成功读取模板前 32 字节，未下载整包。签名文件格式通过，实际验签由 pveam 完成。报告还提示模板大小未知，无法确认容量。用 `pvesm status --content vztmpl` 核对目标存储，确认文件大小与余量后再下载。

若地址需要切换，选 **7 → 8**。程序先探测中科大镜像，备份 APLInfo.pm 后修改并刷新索引，失败时尝试恢复。APT 和 DNS 保持原状。完成后重开模板列表，重复 **7 → 9**，最后验证实际下载。

## 9 网卡命名

![选项 9 提醒重启后名称可能变化](images/eth.png)

先用 `ip -br link` 记录 MAC 与接口名，逐一核对 `/etc/network/interfaces` 中的桥接端口、bond 和 VLAN。确认后写入 `net.ifnames=0 biosdevname=0`。下次启动时名称可能变为 eth0 等，顺序需现场核实。准备独立控制台和配置备份，重启后核对管理 IP、默认路由和 Web 连接。失联时从控制台修正映射或恢复启动参数并刷新引导配置。

## 11 一键设定

![一键设定的总确认框](images/expert.png)

总确认后按 **1 → 2 → 3 的第 1 项 → IOMMU/VFIO 基础配置** 顺序执行，期间自动通过部分确认。主菜单简写为 `4-1-1`，但 v0.1.0 的[实际调用](../../src/app.rs)是 `enable_iommu`，对应 [4 → 1 → 8](Passthrough.md)，不会自动绑定整卡或启用 SR-IOV。失败时前面的步骤可能已生效。依次检查软件源与包状态、Web 服务、概要诊断和启动文件，再决定从哪一步继续。
