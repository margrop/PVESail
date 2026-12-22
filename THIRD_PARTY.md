# 第三方材料与再分发

[MIT 许可](LICENSE)仅适用于项目有权按该许可发布的内容。下表记录当前材料和待核实事项，不能作为再分发授权证明。

## 编译进程序的附件

[src/assets.rs](src/assets.rs) 使用 `include_bytes!` 读入以下文件。即使用户没有从菜单导出附件，构建产物也包含它们。**公开 Git 历史和发布二进制前均需完成审查**。直接忽略 assets 目录会导致全新检出无法编译。

| assets 下的文件 | 已知信息 | 发布前需核实 |
| --- | --- | --- |
| it87-20f2f2f4c92c.tar.gz | [frankcrawford/it87](https://github.com/frankcrawford/it87)，含 GPL v2 COPYING | 对应提交、修改记录、版权声明与许可义务 |
| nct6687d-4d1600ba5662.tar.gz | 归档内含 GPL v2 LICENSE | 上游仓库、完整提交、版权与许可义务 |
| it5571-ec-hwmon-0.1.tar.gz | COPYING 标记 GPL-2.0-only | 作者、上游、完整许可文本与源码来源 |
| amd-lucienne-cezanne-barcelo-gop-vbios.rom | GOP 固件 | 来源、版本和再分发授权 |
| amd-phoenix-gop-vbios.rom | GOP 固件 | 来源、版本和再分发授权 |
| amd-raphael-gop-vbios.rom | GOP 固件 | 来源、版本和再分发授权 |
| radeon-reset-bug-fix-service-v0.1.7.zip | 包含 BAT 和 EXE，未见独立许可文件 | 上游发布记录、二进制许可及对应源码要求 |

在菜单 4 → 8 导出后，可查看 `/var/lib/pvesail/assets/manifest.json` 中的大小、来源标记和 SHA-256。部分来源仅标记为 embedded。哈希可用来比对文件内容，无法证明授权。

## 其他来源

- 原版 PVE Assist v1.2.66 为闭源程序。逐项核实 [安装脚本](install.sh)、[模板与脚本](src/templates/) 以及逆向分析所得材料的来源、独立实现范围和适用条款。将原始程序、分析输出和本地调试文件排除在公开历史之外。
- PVE 系统文件在用户主机上修改。分发包含上游代码片段的补丁前，核对相应软件包的版权及许可要求。
- Rust 依赖版本见 [Cargo.lock](Cargo.lock)。发布时按实际目标平台核对直接与传递依赖，随分发包提供所需的许可和版权声明。

无法确认权限的材料应在首次公开前移出发布范围，同步调整编译引用、导出清单与菜单，并在干净目录中重新构建验证。
