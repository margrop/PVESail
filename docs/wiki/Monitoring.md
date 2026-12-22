# 概要增强、UPS 与 CPU

[实机图解目录](Guide.md) · [命令行参考](CLI.md) · [恢复指南](Recovery.md)

## 3 概要增强

![概要增强的八个入口](images/overview.png)

### 先区分补丁缺失和采集失败

**3 → 2** 或 `pvesail --diagnose-overview` 显示补丁、配置、采集服务与依赖。本次 Nodes.pm、pvemanagerlib.js、index.html.tpl 均标为 `stale`，表示未安装或被更新覆盖。下方 `sensors` 和 `turbostat` 可用，`apcaccess`、`upsc` 缺失。先按需要的功能处理依赖。

![概要状态节选，三个文件均 stale，两个 UPS 工具缺失](images/status.png)

**3 → 3** 检查标准 hwmon/IPMI。本机能读 CPU 温度，但有效风扇输入为 0，无法从这里判断风扇是否在转。先对照 BIOS 或 BMC 读数。工具不会自动探测原始 EC 端口或加载传感器驱动。

![风扇输入为零，旧探测已停用](images/fans.png)

**3 → 4** 用于清理旧版自动传感器扩展。确认后停止旧定时任务，备份并移除工具管理的模块自启配置。已加载模块和 DKMS 保留，安排受控重启后复查 **3 → 3**。

### 安装、布局与还原

1. **3 → 1** 在维护窗口安装或修复上面三个文件。先准备独立 SSH 会话，记录输出的备份目录。pveproxy、pvedaemon 重启可能中断网页终端。
2. 确认两项服务恢复，强制刷新浏览器，打开节点的“概要”，再查 **3 → 2**。若补丁定位失败，先保留文件和版本信息。
3. **3 → 7** 查看当前配置，回车进入字段选择。输入要保留的**全部**编号，用逗号或空格分开，`all` 全选，`0` 返回。布局支持 `left`、`right`、`center`、`tile`，留空使用 right。
4. **3 → 6** 或 **10 → 2 → 2** 从最近的原版备份恢复概要文件。先确认存在未带 PVESail 标记的备份，恢复后复查服务和页面。

![安装概要增强前的服务重启提示](images/install.png)

| 字段 | 编号 |
| --- | --- |
| CPU | 1 实时主频、2 最小/最大主频、3 线程频率、4 工作模式、5 功耗 |
| 温度 | 6 CPU、7 核心、8 核显、9 主板、10 机箱或环境 |
| 其他 | 11 风扇、12 UPS 或内置电池、13 磁盘 |

实测在隔离的状态目录输入 `1,2,3` 和 `left`，程序报告已保存。通常配置位于 `/var/lib/pvesail/overview.conf`。若想保留功耗、CPU 温度和磁盘，可改填 `5,6,13`。已安装增强的节点刷新页面查看结果。

![选择三个频率字段并保存左对齐布局](images/save.png)

### 本地 APC 与远程 NUT

- **3 → 5** 用于本机 USB 连接的 APC UPS。先检查通讯与现有监控，按提示安装配置 apcupsd。用 `apcaccess status` 核对电量、负载与剩余时间。若出现 COMMLOST，先排查线缆和服务。已设置远程目标时先切回本地。
- **3 → 8** 需要 `upsc`。输入主机名列出设备，或填 `ups@ups.example.org:3493`。核对返回读数后再确认。远程目标成为唯一来源，离线时显示不可用。输入 `t` 测试，`off` 恢复本地自动检测，留空取消。
- 目标地址对本机用户可读，勿填密码。此查询不配置 upsmon 或关机策略。已保存目标可用 `pvesail --read-remote-nut` 复查。

![远程 NUT 提示，当前使用本地自动检测](images/nut.png)

## 5 AMD P-State

![AMD P-State 模式选择](images/pstate.png)

仅在支持 AMD P-State 的 x86 AMD 节点操作。本机为 Intel，虽然可打开菜单，未选择任何模式。**1 和 3** 均为 Guided，由硬件在给定范围内调节。**2** 为 Passive，由系统提出性能请求。**4** 为 Active/EPP，由硬件结合能效偏好调节。确认后写入 `amd_pstate=` 启动参数并尝试实时切换，通常需要重启。用 `cat /proc/cmdline` 和 `pvesail --diagnose-cpu` 核对实际驱动及模式。

## 6 CPU 工作模式与功耗

![Intel 现场菜单，含预设、手动设置和开机策略](images/cpu.png)

**6 → 1** 或 `pvesail --diagnose-cpu`。本机为 intel_cpufreq，4 个策略，当前 performance，范围 1.20–2.70 GHz。注意 `Available EPP preferences` 为空。即使看得到四个预设，要求对应 EPP 的预设也会被拒绝。此时可以查看手动 governor 列表。

![CPU 驱动、调频范围、EPP 空列表和功耗缓存状态](images/freq.png)

| Intel / AMD 入口 | governor | EPP |
| --- | --- | --- |
| 2 高性能 | performance | performance |
| 3 均衡性能 | powersave | balance_performance |
| 4 均衡省电 | powersave | balance_power |
| 5 低功耗 | powersave | power |

**6 → 6** 按本机内核提供的列表选择调频策略，`a` 自动选择，优先 schedutil、其次 ondemand。会作用于所有 cpufreq 策略。**6 → 7** 依次输入最小、最大频率，单位为整数 MHz，留空保留该项。先记录原值，确保下限不高于上限。AMD 另有 **6 → 8** 进入 P-State。ARM 菜单的 **2、3、4** 分别为手动、自动和频率限制。

![手动 governor 编号随内核而变](images/governor.png)

**6 → p** 显式保存当前 governor/EPP 并启用开机应用。重启后检查 `systemctl status pvesail-cpu-settings.service` 和 **6 → 1**。**6 → r** 撤销开机应用，当前运行策略保留。要恢复原值，请按记录重新设置。

### 功耗有读数，页面却没有显示

先执行 `pvesail --sample-package-power`。本次单次采样为 3.54 W，来源 turbostat。前一张状态图的 3.82 W 是另一个采样时刻。

![单次封装功耗与数据来源](images/sample.png)

再运行 `pvesail --overview-package-power`。它会优先读取缓存，缓存缺失时仍可能通过采样返回读数。结合 **3 → 2** 检查服务、缓存、www-data 访问和字段 5。本机采样成功，缓存服务仍报告异常。后台缓存相关参数见[命令行参考](CLI.md)。
