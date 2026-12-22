<p align="center">
  <img src="docs/brand/pvesail.svg" alt="PVESail 橙色帆船标志" width="128" height="128">
</p>

<h1 align="center">PVESail · 轻舟</h1>
<p align="center"><strong>轻舟驭云，化繁为简。</strong><br>Sail through Proxmox VE management.</p>

用中文交互菜单管理 Proxmox VE 9.x 节点。可以先用命令行排查 CPU、概要页和 LXC 模板下载问题，再按需配置软件源、硬件监控、核显直通或系统服务。

[项目官网](https://pvesail.margrop.net/) · [安装统计](https://pvesail-telemetry.margrop.net/) · [使用手册](docs/wiki/Home.md) · [实机图解](docs/wiki/Guide.md) · [命令速查](docs/wiki/CLI.md) · [架构与安全](docs/wiki/Architecture-and-Files.md) · [备份与恢复](docs/wiki/Recovery.md) · [常见问题](docs/wiki/FAQ.md) · [参与贡献](CONTRIBUTING.md) · [安全报告](SECURITY.md)

**PVESail v0.2.0** 面向 PVE 9.x amd64 与 arm64 宿主机，使用 Rust 开发。arm64 需 PVE 9.2+，目前主要面向 NVIDIA Grace 等 UEFI ARMv9 平台；Intel 核显直通、SR-IOV 等流程仅支持 amd64（完整差异见[架构支持矩阵](docs/wiki/Architecture-and-Files.md#1-amd64-与-arm64pve-92功能支持矩阵)）。当前为早期版本，尚未完成全部硬件场景验证。

> [!WARNING]
> 从 PVE Assist 切换前，请先备份节点并核对原工具的界面补丁、直通配置及服务。PVESail 使用独立的命令和状态目录，不会自动接管旧配置。详见[安装与更新](docs/wiki/Installation.md)。

## 一键安装

在 PVE 9.x（amd64 或 arm64）测试节点上，先[审阅脚本](https://pvesail.margrop.net/install.sh)，再以 root 执行。

```sh
curl -qfsS https://pvesail.margrop.net/install.sh -o /root/pvesail-install.sh && bash /root/pvesail-install.sh
```

安装器自动下载最新正式版本 tar.gz 压缩包，校验压缩包与程序 SHA-256 和版本，已有程序会先备份。运行 `pvesail --help` 查看命令。匿名统计默认关闭，只有给官网安装脚本显式添加 `--report` 才会上报本次结果。详见[统计与隐私](telemetry/README.md)。

## 实机预览

在 PVE 9.3.1 上运行 `pvesail`，输入编号进入对应功能。以下两张截图来自 PVESail v0.1.0 测试节点。

<p align="center">
  <a href="docs/wiki/images/main.png"><img src="docs/wiki/images/main.png" alt="PVESail 中文主菜单，列出换源、概要增强、直通、CPU 调频和存储等 12 个入口" width="640"></a>
</p>

选择 **6 → 1** 查看 CPU 驱动、调频策略、频率范围和封装功耗。只想查看状态时，也可以直接运行 `pvesail --diagnose-cpu`。

<p align="center">
  <a href="docs/wiki/images/freq.png"><img src="docs/wiki/images/freq.png" alt="Intel CPU 诊断结果，当前调频策略为 performance，频率范围为 1.20 至 2.70 GHz" width="720"></a>
</p>

[查看全部 12 个菜单入口的实机图解](docs/wiki/Guide.md) · [了解 CPU 调频与功耗读数](docs/wiki/Monitoring.md)

## 从源码构建

在与目标节点架构兼容的 Linux 构建机上准备稳定版 Rust、Cargo 和系统链接器。进入源码根目录，以普通用户执行以下命令。

```sh
cargo test --locked
cargo build --release --locked
./target/release/pvesail --version
sha256sum target/release/pvesail
```

将 `target/release/pvesail` 复制到测试节点，在目标目录核对哈希。以 root 运行以下命令即可查看状态，无需先安装或打开菜单。

```sh
sha256sum ./pvesail
./pvesail --diagnose-cpu
./pvesail --diagnose-overview
```

需要交互功能时，先按[安装指南](docs/wiki/Installation.md)检查旧版本、备份并安装到 `/usr/local/bin/pvesail`。**启动菜单就可能修复 APT 源中的 Deb822 字段并初始化状态目录**。仅查看状态时请使用上面的诊断命令。运行 `pvesail --help` 可查看常用命令。

## 能做什么

| 任务 | 菜单 | 操作前须知 | 实机图解与详述 |
| --- | --- | --- | --- |
| 查看主机、服务与虚拟机状态 | 10 → 1 | 报告可能包含节点信息 | [工具维护](docs/wiki/Guide.md#工具维护) |
| 调整概要页、温度、风扇、功耗与磁盘展示 | 3 | 修改 PVE 文件，可能重启管理服务 | [概要增强、UPS 与 CPU](docs/wiki/Monitoring.md) |
| 配置 P-State、governor、EPP | 5、6 | 可用模式取决于处理器与架构（P-State 仅 x86 AMD） | [概要增强、UPS 与 CPU](docs/wiki/Monitoring.md) |
| 诊断或切换 LXC 下载镜像 | 7 → 9、7 → 8 | 切换镜像会修改模板下载配置 | [软件源、系统维护与启动](docs/wiki/System.md#容器模板) |
| 换源与升级、调整订阅提示 | 1、2 | 选项 1 包含系统升级（arm64 跳过 Ceph），选项 2 修改前端 | [软件源、系统维护与启动](docs/wiki/System.md) |
| 配置 IOMMU、VFIO、SR-IOV 和 VM 设备 | 4 | 可能影响启动与本地显示（Intel 流程仅 amd64） | [IOMMU、核显与虚拟机设备](docs/wiki/Passthrough.md) |
| 管理内核、网络、存储与共享 | 7、9、12、8 | 选项 8 会删除 local-lvm 薄池 | [存储、文件共享与 local-lvm](docs/wiki/Storage.md) |

选项 **11** 会连续执行多项修改并自动确认部分操作。首次使用请逐项查看[菜单说明](docs/wiki/Operations.md)与[完整功能图解](docs/wiki/Guide.md)。变更前请准备独立备份与本地或带外控制台。卸载无法撤销系统升级或恢复已删除的卷。

## 来源与许可

本项目与 Proxmox Server Solutions GmbH、原 PVE Assist 作者均无隶属关系。原工具 PVE Assist v1.2.66 为闭源 Go 程序，本实现基于对公开分发的二进制和安装脚本的逆向分析整理。兼容性以实际测试为准。

本项目原创代码采用 [GPL-2.0-or-later 许可](LICENSE)（GNU General Public License v2 或更高版本）。构建会嵌入第三方驱动源码和 Windows 工具，第三方材料适用各自的条款：it87 与 nct6687d 为 GPL-2.0-or-later，it5571 为 GPL-2.0-only，RadeonResetBugFixService 为 Apache-2.0。项目不再内嵌 AMD GOP vBIOS ROM，用户需按 CPU/GPU 代号自行获取并校验匹配的 ROM；参考来源与许可说明见[第三方材料说明](THIRD_PARTY.md)，再分发前另请阅读[发布清单](docs/RELEASE.md)。
