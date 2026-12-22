# 第三方材料与再分发

[MIT 许可](LICENSE)仅适用于项目有权按该许可发布的内容。本页记录 [src/assets.rs](src/assets.rs) 通过 `include_bytes!` 内嵌的 7 个第三方材料的来源核查结果；结论不能替代法律意见，也不构成再分发授权证明。即使用户没有从菜单导出附件，构建产物也包含它们。**公开 Git 历史和发布二进制前均需完成审查**；直接忽略 assets 目录会导致全新检出无法编译。

核查依据：将归档内文件与上游仓库指定提交/发布页逐项比对 SHA-256 或文件内容，并检查原始 PVE Assist v1.2.66 发布二进制。该二进制内置的 7 个附件与本目录文件逐字节一致，原始程序未附带任何 ROM 或驱动的上游地址。

## 结论摘要

| assets 下的文件 | 来源与版本 | 声明许可 | 再分发结论 |
| --- | --- | --- | --- |
| it87-20f2f2f4c92c.tar.gz | [frankcrawford/it87](https://github.com/frankcrawford/it87) 提交 `20f2f2f4c92c14fcdd26f60d050e693ad2c30bf8` | GPL-2.0-or-later（SPDX；COPYING 为 GPL v2 文本） | 可再分发；须附源码与许可。归档为上游子集，`dkms.conf` 有修改 |
| nct6687d-4d1600ba5662.tar.gz | [Fred78290/nct6687d](https://github.com/Fred78290/nct6687d) 提交 `4d1600ba5662e29daef25c608dfad3ad08993fc4` | GPL-2.0-or-later（SPDX；LICENSE 为 GPL v2 文本） | 可再分发；须附源码与许可。为上游提交完整快照 |
| it5571-ec-hwmon-0.1.tar.gz | 未发现公开上游；原 PVE Assist 内部驱动 | GPL-2.0-only（SPDX；COPYING 仅有 13 字节声明） | **未完成**：须补全 GPL-2.0-only 全文并确认版权人 |
| amd-lucienne-cezanne-barcelo-gop-vbios.rom | 原 PVE Assist 复合 ROM；AMD Barcelo/Lucienne/Cezanne VBIOS + AMD GOP | AMD 二进制许可（仅允许未修改再分发） | **未确认**：复合且修改过，公开前应移除或替换 |
| amd-phoenix-gop-vbios.rom | 原 PVE Assist 复合 ROM；AMD Phoenix VBIOS + AMD GOP | AMD 二进制许可（仅允许未修改再分发） | **未确认**：复合且修改过，公开前应移除或替换 |
| amd-raphael-gop-vbios.rom | 原 PVE Assist 复合 ROM；AMD Raphael VBIOS + AMD GOP | AMD 二进制许可（仅允许未修改再分发） | **未确认**：复合且修改过，公开前应移除或替换 |
| radeon-reset-bug-fix-service-v0.1.7.zip | [inga-lovinde/RadeonResetBugFix](https://github.com/inga-lovinde/RadeonResetBugFix) v0.1.7 发布包 | Apache-2.0（仓库 LICENSE）；ZIP 内未附许可 | EXE 匹配上游；附加 BAT 作者与许可未知，须补声明 |

## 逐项核查

### 1. it87-20f2f2f4c92c.tar.gz

- SHA-256：`903197a80e58e656e8fccb9166d0d66cdae640496299cd6fe995c50613f84380`
- 来源：[frankcrawford/it87](https://github.com/frankcrawford/it87)，提交 [`20f2f2f4c92c14fcdd26f60d050e693ad2c30bf8`](https://github.com/frankcrawford/it87/commit/20f2f2f4c92c14fcdd26f60d050e693ad2c30bf8)（合并 PR #102 `h2ram-mmio`，2026-04-16）。
- 归档内容：仅含 `it87.c`、`compat.h`、`Makefile`、`README`、`COPYING`、`dkms.conf`。前五个文件与上游提交内容一致；`dkms.conf` 将 `PACKAGE_VERSION` 从上游的 `#MODULE_VERSION#` 改为固定值 `"20f2f2f4c92c"`，属于修改版本。
- 许可：`it87.c` 头部声明 `SPDX-License-Identifier: GPL-2.0-or-later`，`COPYING` 为 GPL v2 文本。
- 义务：再分发时提供完整对应源码、保留版权与许可文本，并注明对 `dkms.conf` 的修改。上游完整仓库还含安装脚本、补丁和文档，本归档未包含。

### 2. nct6687d-4d1600ba5662.tar.gz

- SHA-256：`6db36d9c9a0d6acea0dd71b05ce4ea955beac04230a2a73b14b4f2c420a6132d`
- 来源：[Fred78290/nct6687d](https://github.com/Fred78290/nct6687d)，提交 [`4d1600ba5662e29daef25c608dfad3ad08993fc4`](https://github.com/Fred78290/nct6687d/commit/4d1600ba5662e29daef25c608dfad3ad08993fc4)（合并 PR #179，2026-05-22）。
- 归档内容：该提交的完整文件快照，仅顶层目录名缩短为 `nct6687d-4d1600ba5662`；`nct6687.c` 等文件与上游一致。`nct6687.c` 署名 Copyright (C) 2020 Frederic Boltz，README 说明实现参考 LibreHardwareMonitor。
- 许可：`nct6687.c` 声明 `GPL-2.0-or-later`，`LICENSE` 为 GPL v2 文本。
- 义务：再分发时提供完整对应源码与许可文本，保留版权声明。

### 3. it5571-ec-hwmon-0.1.tar.gz

- SHA-256：`28baeba0115b60ae3f4555692f3ac21c347efee4db0baa5216272b721cb0cf64`
- 来源：未发现公开上游仓库或发布页。归档内 `MODULE_AUTHOR("PVE Assist")`，README 提及“PVE Assist userspace probing”和测试主机 `10.0.0.50`；tar 元数据为 `kris/staff`、2026-05-23。按现有证据判断为原 PVE Assist 作者自编的内部驱动，而非 ltdstudio/minisforum-n5-it5571 等公开项目。**版权持有人与授权链尚未确认**。
- 归档内容：`it5571_ec_hwmon.c`、`Makefile`、`README`、`COPYING`、`dkms.conf`。驱动只读 IT5571 EC 风扇转速，暴露 `fan1_input` 与 `fan1_label`。
- 许可：`it5571_ec_hwmon.c` 声明 `SPDX-License-Identifier: GPL-2.0-only`，但 `COPYING` 只有 13 字节的 `GPL-2.0-only`，不含 GPL 全文。
- 义务：再分发前补入完整 GPL-2.0-only 许可文本、保留源码与 SPDX 声明，并确认原作者身份和授权。当前状态下不适合作为可证明授权的公开材料。

### 4–6. AMD GOP vBIOS ROM

三个文件均为复合 PCI Option ROM，由 AMD 通用 VBIOS 镜像与 AMD GOP（UEFI Graphics Output Protocol）驱动拼接而成；来自原 PVE Assist v1.2.66，未找到公开上游文件或构建脚本。三者的 AMD 版权字符串均保留在镜像内。

| 文件 | SHA-256 | 组成与识别信息 | 与公开文件的比对 |
| --- | --- | --- | --- |
| amd-lucienne-cezanne-barcelo-gop-vbios.rom | `1aa744e37656969bf6626f1cf88a48529622f196e128009767d2084219b2db71` | 3 个 VBIOS：Barcelo `1002:15e7` / `113-BARCELO-004`、Lucienne `1002:164c` / `113-LUCIENNE-019`、Cezanne `1002:1638` / `113-CEZANNE-021`，均为 `VER017.010.000.031.000000`（构建时间 02/23/22）；末尾 GOP 为 `AMD GOP X64 Release Driver Rev.2.23.0.17.10.Jan 14 2024` | Cezanne 镜像与 [coreboot/amd_blobs](https://github.com/coreboot/amd_blobs) `cezanne/CezanneGenericVbios.bin`（提交 `7b7b04723b33`）同版本，仅 2 字节 PCI 头/校验差异；Barcelo、Lucienne 未在 `amd/firmware_binaries` 或 `amd_blobs` 主分支找到同版本文件 |
| amd-phoenix-gop-vbios.rom | `08e049a6674c2706aec6906def7af124b7fe06a6c2e6bab5700ce376abfee5e8` | Phoenix VBIOS `1002:15bf` / `113-PHXGENERIC-001` / `VER022.012.000.027.000001`（构建时间 09/15/23）；GOP 为 `AMD GOP X64 Rel Driver Rev.3.8.8.Jan 11 2024` | 当前 [amd/firmware_binaries](https://github.com/amd/firmware_binaries) `phoenix/Vbios.bin` 为 `VER022.012.000.029`、`phoenix_am5/Vbios.bin` 为 `VER022.012.000.028`，均不同；未定位到 `.027` 的公开来源，推测来自较早的厂商 BIOS 或固件快照 |
| amd-raphael-gop-vbios.rom | `11c7513dbc987606a48e566394cd95206a4d7a9c36585509266c690e298bb121` | Raphael VBIOS `1002:164e` / `102-RAPHAEL-008` / `VER032.019.000.008.000000`（构建时间 09/26/22）；GOP 为 `AMD GOP X64 Rel Driver Rev.3.8.8.Jan 11 2024` | 与 [isc30/ryzen-gpu-passthrough-proxmox](https://github.com/isc30/ryzen-gpu-passthrough-proxmox) 的 `vbios_7800x3d.bin`（同版本同构建时间）有 74 字节差异，差异集中在 PCI Option ROM 头/校验及数据；未找到完全一致的上游文件 |

- 许可：AMD 在 [amd/firmware_binaries LICENSE.txt](https://github.com/amd/firmware_binaries/blob/main/LICENSE.txt)（同样见于 `coreboot/amd_blobs/LICENSE.txt`）声明：二进制形式**未经修改**的再分发允许，但禁止逆向、反汇编、反编译；必须随分发材料附带完整许可文本、版权与免责声明，不得移除镜像内版权/商标/专利声明；不得用 AMD 名称推广。该文本也说明 AMD 保留全部知识产权。
- 风险：本项目文件是多个 AMD 镜像的复合封装，且与公开原版存在头部/校验差异，不属于“未经修改的二进制”，因此不能直接依据上述许可认定再分发权利；同时该许可禁止逆向分析，而原 PVE Assist 材料来自逆向分析流程，来源链本身不可核验。若保留 ROM，需同时附带完整 AMD 许可文本并取得明确授权；**公开仓库/发布包前建议移除或替换为官方未修改镜像，并同步修改 `src/assets.rs`、导出清单和菜单后重测**。

### 7. radeon-reset-bug-fix-service-v0.1.7.zip

- SHA-256：`17e30f926b14f93b4e82882a22a75e8cb080310f6ce509eb57c941cd8caab681`
- 来源：[inga-lovinde/RadeonResetBugFix](https://github.com/inga-lovinde/RadeonResetBugFix) 预发布版本 [v0.1.7](https://github.com/inga-lovinde/RadeonResetBugFix/releases/tag/v0.1.7)（tag 指向提交 `dcff47ce2714`，发布于 2020-08-22）。ZIP 内 `RadeonResetBugFixService.exe` 的 SHA-256 为 `627e828c9225dc73528aab24866ecead58e1f803c1f62d63ccc898ba2fa588ce`，与上游 Release 附件逐字节一致。
- ZIP 附加内容：`RadeonResetBugFixService.bat` 不在上游发布包中，负责提权并以 `RadeonResetBugFixService.exe installCDS_NORESET` 安装服务；ZIP 时间戳为 2023-12-22，BAT 作者与许可未标注。上游 README 记录的安装命令是 `RadeonResetBugFixService.exe install`。
- 许可：上游仓库采用 [Apache-2.0](https://github.com/inga-lovinde/RadeonResetBugFix/blob/master/LICENSE)。ZIP 内未包含许可或 NOTICE 文件。
- 义务：再分发 EXE 时附带 Apache-2.0 许可文本、保留版权与声明，并提供对应源码（tag `v0.1.7`）；另行核实附加 BAT 的来源和许可，或改用上游原始命令说明替代。

## 导出清单与发布前动作

在菜单 4 → 8 导出后，可查看 `/var/lib/pvesail/assets/manifest.json` 中的大小、来源、版本、许可证和 SHA-256。`src/assets.rs` 中的来源字段已按本页核查结果更新；哈希只能证明文件内容一致，不能证明授权。

公开前仍需处理：

1. 移除三个复合 AMD ROM，或取得明确再分发授权并随分发附带 AMD 完整许可文本；替换后更新 `src/assets.rs` 与菜单说明并重测。
2. 为 `it5571-ec-hwmon-0.1.tar.gz` 补入完整 GPL-2.0-only 文本并确认版权持有人。
3. 保留 it87、nct6687d 的源码与许可文本；在分发说明中注明 it87 的 `dkms.conf` 修改。
4. 为 RadeonResetBugFixService ZIP 补入 Apache-2.0 许可与源码链接，并处理附加 BAT 的许可问题。

## 其他来源

- 原版 PVE Assist v1.2.66 为闭源程序。逐项核实 [安装脚本](install.sh)、[模板与脚本](src/templates/) 以及逆向分析所得材料的来源、独立实现范围和适用条款。将原始程序、分析输出和本地调试文件排除在公开历史之外。
- PVE 系统文件在用户主机上修改。分发包含上游代码片段的补丁前，核对相应软件包的版权及许可要求。
- Rust 依赖版本见 [Cargo.lock](Cargo.lock)。发布时按实际目标平台核对直接与传递依赖，随分发包提供所需的许可和版权声明。
