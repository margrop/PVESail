# 第三方材料与再分发

本项目原创代码采用 [GPL-2.0-or-later 许可](LICENSE)（GNU General Public License v2 或更高版本）。该许可不改变第三方材料自身的条款；本项目选择 GPL-2.0-or-later 以便与内嵌的 GPL-2.0-or-later（it87、nct6687d）和 GPL-2.0-only（it5571）材料兼容。本页记录 [src/assets.rs](src/assets.rs) 通过 `include_bytes!` 内嵌的 4 个第三方材料的来源核查与处理结果；结论不能替代法律意见，也不构成再分发授权证明。即使用户没有从菜单导出附件，构建产物也包含它们。**公开 Git 历史和发布二进制前均需完成审查**；直接忽略 assets 目录会导致全新检出无法编译。

原先内嵌的三个 AMD GOP vBIOS ROM 因不符合 AMD 二进制许可的再分发条件，已从仓库和构建产物中彻底移除，不再通过 `include_bytes!` 或菜单导出。参考下载来源见下文。

核查依据：将归档内文件与上游仓库指定提交/发布页逐项比对 SHA-256 或文件内容，并检查原始 PVE Assist v1.2.66 发布二进制。原始程序未附带任何驱动的上游地址。本仓库对可自行处理的许可缺口已做补全：为 it5571 补入 GPL-2.0-only 全文，为 it87 标注修改说明，为 RadeonResetBugFixService ZIP 补入许可文件并重写附加 BAT。

## 结论摘要

| assets 下的文件 | 来源与版本 | 声明许可 | 再分发结论 |
| --- | --- | --- | --- |
| it87-20f2f2f4c92c.tar.gz | [frankcrawford/it87](https://github.com/frankcrawford/it87) 提交 `20f2f2f4c92c14fcdd26f60d050e693ad2c30bf8` | GPL-2.0-or-later（SPDX；COPYING 为 GPL v2 文本） | 可再分发；须附源码与许可。归档为上游子集，`dkms.conf` 已注明修改 |
| nct6687d-4d1600ba5662.tar.gz | [Fred78290/nct6687d](https://github.com/Fred78290/nct6687d) 提交 `4d1600ba5662e29daef25c608dfad3ad08993fc4` | GPL-2.0-or-later（SPDX；LICENSE 为 GPL v2 文本） | 可再分发；须附源码与许可。为上游提交完整快照 |
| it5571-ec-hwmon-0.1.tar.gz | 未发现公开上游；原 PVE Assist 内部驱动 | GPL-2.0-only（SPDX；已补入 GPL v2 全文） | **部分完成**：许可文本已补全；版权持有人与授权链仍待确认 |
| radeon-reset-bug-fix-service-v0.1.7.zip | [inga-lovinde/RadeonResetBugFix](https://github.com/inga-lovinde/RadeonResetBugFix) v0.1.7 发布包 | Apache-2.0（EXE）；GPL-2.0-or-later（PVESail 重写 BAT） | 可再分发；ZIP 已附 Apache-2.0、GPL 全文与源码说明 |

## 逐项核查

### 1. it87-20f2f2f4c92c.tar.gz

- SHA-256：`61ecfcf0e4641288ab0eb9677f398739b6a69f657e9c02459e0c8739134a680d`
- 来源：[frankcrawford/it87](https://github.com/frankcrawford/it87)，提交 [`20f2f2f4c92c14fcdd26f60d050e693ad2c30bf8`](https://github.com/frankcrawford/it87/commit/20f2f2f4c92c14fcdd26f60d050e693ad2c30bf8)（合并 PR #102 `h2ram-mmio`，2026-04-16）。
- 归档内容：仅含 `it87.c`、`compat.h`、`Makefile`、`README`、`COPYING`、`dkms.conf`。前五个文件与上游提交内容一致；`dkms.conf` 将 `PACKAGE_VERSION` 从上游的 `#MODULE_VERSION#` 改为固定值 `"20f2f2f4c92c"`，并在文件头注明来源提交与 PVESail 重新打包说明。
- 许可：`it87.c` 头部声明 `SPDX-License-Identifier: GPL-2.0-or-later`，`COPYING` 为 GPL v2 文本。
- 义务：再分发时提供完整对应源码、保留版权与许可文本，并保留对 `dkms.conf` 的修改说明。上游完整仓库还含安装脚本、补丁和文档，本归档未包含。

### 2. nct6687d-4d1600ba5662.tar.gz

- SHA-256：`6db36d9c9a0d6acea0dd71b05ce4ea955beac04230a2a73b14b4f2c420a6132d`
- 来源：[Fred78290/nct6687d](https://github.com/Fred78290/nct6687d)，提交 [`4d1600ba5662e29daef25c608dfad3ad08993fc4`](https://github.com/Fred78290/nct6687d/commit/4d1600ba5662e29daef25c608dfad3ad08993fc4)（合并 PR #179，2026-05-22）。
- 归档内容：该提交的完整文件快照，仅顶层目录名缩短为 `nct6687d-4d1600ba5662`；`nct6687.c` 等文件与上游一致。`nct6687.c` 署名 Copyright (C) 2020 Frederic Boltz，README 说明实现参考 LibreHardwareMonitor。
- 许可：`nct6687.c` 声明 `GPL-2.0-or-later`，`LICENSE` 为 GPL v2 文本。
- 义务：再分发时提供完整对应源码与许可文本，保留版权声明。

### 3. it5571-ec-hwmon-0.1.tar.gz

- SHA-256：`f2104745cea4e30e4d1768bd532dc683270c3789abb8cb8d4b98d337d9d728a1`
- 来源：未发现公开上游仓库或发布页。归档内 `MODULE_AUTHOR("PVE Assist")`，README 提及“PVE Assist userspace probing”和测试主机 `10.0.0.50`；原始 tar 元数据为 `kris/staff`、2026-05-23。按现有证据判断为原 PVE Assist 作者自编的内部驱动，而非 ltdstudio/minisforum-n5-it5571 等公开项目。**版权持有人与授权链尚未确认**。
- 归档内容：`it5571_ec_hwmon.c`、`Makefile`、`README`、`COPYING`、`dkms.conf`。驱动只读 IT5571 EC 风扇转速，暴露 `fan1_input` 与 `fan1_label`。
- 许可：`it5571_ec_hwmon.c` 声明 `SPDX-License-Identifier: GPL-2.0-only`。原始 `COPYING` 仅有 13 字节的 `GPL-2.0-only`；本仓库已将其替换为完整 GNU GPL v2 文本（339 行），源码与其余文件未改动。
- 义务：保留完整 GPL-2.0-only 许可文本、源码与 SPDX 声明，并确认原作者身份和授权。许可文本缺口已解决，但版权持有人仍未核实，公开前仍需确认。

### 4. radeon-reset-bug-fix-service-v0.1.7.zip

- SHA-256：`2bf37116f8c953580550331b80ed084b85bffb02cfc2cebedaec7229f2069550`
- 来源：[inga-lovinde/RadeonResetBugFix](https://github.com/inga-lovinde/RadeonResetBugFix) 预发布版本 [v0.1.7](https://github.com/inga-lovinde/RadeonResetBugFix/releases/tag/v0.1.7)（tag 指向提交 `dcff47ce2714`，发布于 2020-08-22）。ZIP 内 `RadeonResetBugFixService.exe` 的 SHA-256 为 `627e828c9225dc73528aab24866ecead58e1f803c1f62d63ccc898ba2fa588ce`，与上游 Release 附件逐字节一致。
- ZIP 内容：保留上游 EXE；新增上游 `LICENSE`（Apache-2.0）、`README.txt`（来源、提交、许可说明）；原附加 `RadeonResetBugFixService.bat` 作者与许可未标注，已替换为本项目独立重写的 UAC 提权包装脚本（`SPDX-License-Identifier: GPL-2.0-or-later`），执行 `RadeonResetBugFixService.exe install`，并附 GPL v2 全文 `COPYING`。
- 许可：EXE 采用 [Apache-2.0](https://github.com/inga-lovinde/RadeonResetBugFix/blob/master/LICENSE)；新 BAT 采用项目 GPL-2.0-or-later。ZIP 已同时附带两种许可文本与源码 tag 说明。
- 义务：再分发 EXE 时保留 Apache-2.0 许可文本、版权与声明；再分发 BAT 时保留 GPL 许可与源码。对应源码：上游 tag `v0.1.7` 与本仓库 `assets` 构建脚本/源文件。

## 已移除的 AMD ROM 与参考下载来源

原先内嵌的三个复合 ROM 分别包含 AMD 通用 VBIOS（ATOMBIOS）与 AMD GOP（UEFI Graphics Output Protocol）驱动，用于 AMD 核显直通时在 OVMF 中初始化显示并输出开机画面。它们已从 `assets/`、`src/assets.rs` 和构建产物中移除；本项目不提供 ROM 下载或自动配置，用户需按 CPU/GPU 代号自行获取、校验 SHA-256 与目标 PCI 设备 ID，并在 VM 配置中手动指定 `romfile=/usr/share/kvm/<rom>`（配合 `pcie=1,x-vga=1`）。

参考来源（均需自行核对 AMD 二进制许可、目标平台版本与设备 ID）：

- [amd/firmware_binaries](https://github.com/amd/firmware_binaries)：AMD 官方通用固件仓库，包含 Cezanne、Phoenix、Phoenix AM5 等平台的 `Vbios.bin` / `GenericVbios.bin` 和 `AmdX64GenericGop.efi`。仓库 `LICENSE.txt` 为 AMD 二进制许可：仅允许未经修改的二进制再分发，禁止逆向/反汇编/反编译，分发时须附带完整许可与声明，不得用 AMD 名称推广。
- [coreboot/amd_blobs](https://github.com/coreboot/amd_blobs)：coreboot 维护的 AMD 固件镜像，包含 Cezanne、Phoenix 等平台的 VBIOS 与 GOP；同样受仓库内 AMD `LICENSE.txt` 约束。
- [isc30/ryzen-gpu-passthrough-proxmox](https://github.com/isc30/ryzen-gpu-passthrough-proxmox)：社区整理的 Ryzen 核显直通固件，包含 `vbios_*.bin` 与 `AMDGopDriver*.rom`，覆盖 Raphael、Phoenix、Cezanne 等平台。该仓库未声明统一许可证，使用前须自行核对文件来源与 AMD 条款。
- [TechPowerUp VGA BIOS Collection](https://www.techpowerup.com/vgabios/)：厂商 VBIOS 参考库；也可从主板/整机厂商官方 BIOS 更新包中提取。此类文件需自行确认来源、版本、设备匹配和许可条款。

注意：上述仓库不一定包含与已移除文件完全相同版本或设备 ID 的镜像，且未经修改的官方固件与本项目原先的复合 ROM 格式并不等同；请以实际平台、PCI ID 和校验结果为准。

## 导出清单与发布前动作

在菜单 4 → 8 导出后，可查看 `/var/lib/pvesail/assets/manifest.json` 中的大小、来源、版本、许可证和 SHA-256。`src/assets.rs` 中的来源字段已按本页核查结果更新；哈希只能证明文件内容一致，不能证明授权。

公开前仍需处理：

1. `it5571-ec-hwmon-0.1.tar.gz` 已补入 GPL-2.0-only 全文，但仍需确认原 PVE Assist 版权持有人与授权链。
2. 保留 it87、nct6687d 的源码与许可文本；it87 的 `dkms.conf` 修改说明已随归档保留。
3. 保留 RadeonResetBugFixService ZIP 内的 Apache-2.0、GPL 许可文本与 `README.txt`。
4. 若后续重新引入任何 AMD ROM，须先确认其再分发授权并随分发附带 AMD 完整许可文本，再更新 `src/assets.rs`、菜单与文档。

## 其他来源

- 原版 PVE Assist v1.2.66 为闭源程序。逐项核实 [安装脚本](install.sh)、[模板与脚本](src/templates/) 以及逆向分析所得材料的来源、独立实现范围和适用条款。将原始程序、分析输出和本地调试文件排除在公开历史之外。
- PVE 系统文件在用户主机上修改。分发包含上游代码片段的补丁前，核对相应软件包的版权及许可要求。
- Rust 依赖版本见 [Cargo.lock](Cargo.lock)。发布时按实际目标平台核对直接与传递依赖，随分发包提供所需的许可和版权声明。
