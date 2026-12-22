# IOMMU、核显与虚拟机设备

[实机图解目录](Guide.md) · [启动与内核](System.md) · [架构与安全](Architecture-and-Files.md) · [恢复指南](Recovery.md)

**先决定显卡由谁使用。** 整卡直通会让宿主机失去该卡的显示或转码能力。SR-IOV 则保留物理功能（PF），向来宾分配虚拟功能（VF）。下面的 Intel 流程、Intel 核显固件更新及 VM GPU/SR-IOV 分配向导（`4 → 4 → 1..3`）仅适用于 `amd64`；`arm64` 宿主机请使用通用入口 **4 → 1 → 8**（写入 `iommu.passthrough=1`，SMMU 由固件/ACPI 启用）或手动配置。变更前备好独立控制台、启动文件和 VM 配置，确认固件已启用 IOMMU，检查同组设备。

![直通设置的八个入口](images/gpu.png)

## 4 → 1 选择宿主机模式

![整卡、SR-IOV 和仅基础配置的八项分支](images/mode.png)

建议先选 **4 → 1 → 2**（`amd64`）。依次看当前与下次启动内核、headers、Secure Boot、驱动、PF 能力、VF 数量和最终验证结果。

![本机的 Intel 核显未暴露 VF 能力，验证为 NOT READY](images/sriov.png)

本机的 `8086:0166` 不在安全自动安装表中，驱动为 i915，未暴露 `sriov_totalvfs`，当前内核缺少 headers，也未检测到配套 DKMS。**看到 NOT READY 即停止分配 VF**。建议版本号只说明内核选版结果，不能证明硬件支持。

| 目标 | 在 4 → 1 内操作 | 如何核验或撤销 |
| --- | --- | --- |
| 只准备 IOMMU/VFIO | **8** 核对启动内核，写入基础参数（amd64 为 `intel_iommu=on`/`amd_iommu=on` + `iommu=pt`，arm64 为 `iommu.passthrough=1`）和 VFIO 模块。amd64 会清理旧 i915 SR-IOV 启动参数 | 重启检查 `/proc/cmdline` 和 `/sys/kernel/iommu_groups/`。此步骤不绑定显卡 |
| Intel 整卡（仅 amd64） | **1** 用 `lspci -nnk` 找到目标 PCI 地址，确认备份、驱动绑定和显示风险后重启 | **6** 验证目标、vfio-pci、IOMMU 与 VF 状态。撤销前先解除 VM 占用，再选 **7**，重启检查宿主机驱动 |
| Intel SR-IOV（仅 amd64） | **3** 按硬件和下次启动内核选版，按提示分阶段安装、重启、续跑，在支持范围内选 1–7 个 VF | 回到 **2** 核对实际内核、PF/VF 和验证结论。先解除来宾对 VF 的占用，再选 **4** 停用并保留 DKMS，或 **5** 清理及卸载 DKMS |

启动项刷新失败时先别重启。需要恢复启动文件时核对 **10 → 2 → 5** 对应的备份。切换路径时先完成原模式的撤销和验证。

## 4 → 2 与 4 → 3 更新设备资料和固件

- **2** 运行 `update-pciids` 更新 PCI 名称数据库。核对前后校验值和 `lspci -nn` 的设备名称。设备驱动需另行确认。
- **3**（仅 `amd64`）更新 APT 索引并安装固件提供包。检测到 PVE APT hook 时使用 pve-firmware，以 `--no-remove` 避免卸载其他包，检查 GuC/HuC 文件。实际加载情况还要查看内核日志。

## 4 → 4 给 VM 分配 GPU

![VM GPU 向导中的三种分配方法、卸载及清单](images/wizard.png)

1. 选 **5** 查看所有 VM 的 hostpci 清单，核对设备占用。停机后保存 `qm config <VMID>` 输出。本文尖括号内容需换成实际值。
2. 选 **1** 分配整张 GPU，要求 Q35 和 OVMF。选 **2** 给 Linux/FNOS 分配已验证的 VF。选 **3** 给 Windows 分配 VF，需要 `/usr/share/kvm` 下匹配的 Intel GOP，向导会设置 `x-vga=1` 和 `vga none`。提前准备来宾远程访问。（`1–3` 仅支持 `amd64`，`4–5` 在 `arm64` 亦可用。）
3. 输入 VMID、PCI 地址和 hostpci 槽位（0–31，留空自动选择）。核对设备和变更计划。若整卡流程要求 ROM，只有确认型号和可信 SHA-256 后才指定，允许留空时可跳过。
4. 复查 `qm config <VMID>`、`qm showcmd <VMID>`。命令能生成后仍需验证来宾启动、驱动、关机和再次启动。撤销用 **4** 指定要删除的槽位，并单独检查显示设置。

## 4 → 5 原始 QEMU 参数

输入 VMID 后先查看当前 args。**1** 追加、**2** 替换、**3** 删除整个 args 属性。输入参数正文，省略 `args:` 前缀。保留原值供回退，避免覆盖其他设备参数。工具在写入前后运行 `qm showcmd`，随后仍要检查实际启动。

## 4 → 6 群晖虚拟 USB 引导

![添加或移除工具管理的 USB 引导段](images/usb.png)

选 **1**，输入 VMID 和宿主机上 raw img 的绝对路径，核对镜像和现有 args 后添加或更新。检查 USB 参数是否唯一及来宾引导顺序。选 **2** 仅移除状态文件记录的管理段。保留原镜像与管理记录，避免用清空全部 args 的方式卸载。

## 4 → 7 AMD GPU 重置保护

**高风险，尚无 AMD 实机验证，可能导致主机卡死。** 子项 **1** 安装重置 hookscript，需核对 VM 引用、AMD GPU 和可选音频设备地址、local 的 snippets 支持及已有 hook。审阅是否需要修改 `d3cold_allowed`。子项 **2** 仅移除本工具管理的 hook 属性和文件。未准备带外救援时不要启用。

## 4 → 8 导出附件

实测在临时状态目录成功导出四个归档和 `manifest.json`。正常运行时位于 `/var/lib/pvesail/assets/`。已有文件内容不同时会提示备份覆盖。按清单核对来源、版本、许可和 SHA-256。

![IT87、NCT6687D、IT5571 源码和 Windows 工具导出结果](images/assets.png)

导出不会安装驱动或服务。RadeonResetBugFixService 供 Windows 来宾内使用。项目没有内嵌 AMD GOP ROM，参考[第三方说明](../../THIRD_PARTY.md)。
