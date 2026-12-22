# 命令行参考

[手册首页](Home.md) · [完整功能图解](Guide.md) · [菜单说明](Operations.md) · [恢复与卸载](Recovery.md)

以下参数接在 `pvesail` 后。每次只使用一个操作，分发器读取第一个参数。无参数会尝试进入菜单，并检查 `root`、PVE 9，同时自动修复畸形的 Deb822 软件源字段并初始化 `/var/lib/pvesail`。脚本中请按下表写全参数。

## 诊断与查询（只读）

| 参数 | 权限/环境 | 行为 |
| --- | --- | --- |
| `-h` 或 `--help` | 无要求 | 查看常用命令与文档地址 |
| `-v` 或 `--version` | 无要求 | 输出 PVESail 版本号（如 `PVESail v0.2.0`） |
| `--diagnose-cpu` | `root` + PVE 9 | 输出宿主架构（`Architecture`）、CPU 型号/厂商、驱动、governor/EPP、P-State、封装功耗及开机服务比对 |
| `--diagnose-overview` | `root` + PVE 9 | 查看概要补丁状态、依赖、`www-data` 可读性、功耗缓存及 UPS 低权限试读 |
| `--diagnose-network` | 需联网 | 只读检查中科大 Debian `trixie` 与 PVE `trixie` 镜像 `InRelease` |
| `--diagnose-lxc [模板文件名] [存储ID]` | 建议 `root`（需联网） | 检查 `APLInfo.pm`、模板索引、签名、模板前 32 字节及存储容量；留空模板名时按本机架构（`amd64`/`arm64`）优先探测 Debian 13 模板，默认存储为 `local` |
| `--read-remote-nut` | 需 `upsc` | 查询 `/var/lib/pvesail/nut-target` 中已保存的远程 UPS（1.5 秒超时），未设置或失败时退出码为 `1` |
| `--sample-package-power` | 需读硬件权限 | 单次采样 CPU 封装功耗（优先 `turbostat`，回退 `powercap`） |
| `--overview-package-power` | 需读缓存或硬件权限 | 优先读 `/run/pvesail-power/package-power-cache`（30 秒内有效），未命中时回退实时采样 |
| `--uninstall-preview` | `root` + PVE 9 | 展示卸载计划、保留遗留项与阻塞项，不执行删除 |

仅指定存储时保留空的模板参数。例如，检查名为 `local` 的存储并让程序按当前架构自动选择模板：

```sh
pvesail --diagnose-lxc "" local
```

## 会写入或持续运行的入口

| 参数 | 权限/环境 | 影响与调用方 |
| --- | --- | --- |
| `--repair-overview-if-stale` | `root` | 按状态尝试修复过时的概要补丁，可能重启 `pveproxy` / `pvedaemon` |
| `--repair-subscription-if-stale` | `root` | 按状态尝试修复过时的订阅及仓库提示补丁 |
| `--apply-cpu-settings` | `root` + PVE 9 | 从 `/var/lib/pvesail/cpu-settings.json` 原子应用调频设置；由 `pvesail-cpu-settings.service` 开机调用 |
| `--cache-package-power` | `root` + PVE 9 | 单次采样并写入 `/run/pvesail-power/package-power-cache`；由 `pvesail-package-power.service` 的 `ExecStartPre` 调用 |
| `--watch-package-power` | `root` + PVE 9 | 每 5 秒采样并刷新功耗缓存，持续运行至停止或失败；由 `pvesail-package-power.service` 主进程调用 |
| `--uninstall` | `root` + PVE 9（非 Web Shell） | 展示计划并要求输入 `UNINSTALL` 确认，详见[卸载步骤](Recovery.md#卸载程序) |

> [!NOTE]
> 旧参数 `--it5571-read-only-fans` 出于硬件安全考虑已永久禁用，调用后返回退出码 `2`。

## 退出码

| 退出码 | 含义 |
| --- | --- |
| `0` | 入口正常返回（诊断命令返回 `0` 仅代表检查流程结束，请同时阅读报告正文） |
| `1` | 权限/PVE 9 校验失败、网络或 LXC 检查未通过、远程 NUT 查询失败、修复失败或卸载被阻塞 |
| `2` | 未知参数、`--diagnose-lxc` 参数过多或调用已禁用的 `--it5571-read-only-fans` |
| `3` | 单次功耗读取失败（`--sample-package-power` 或 `--overview-package-power` 无可用采集源） |

## 环境变量

| 变量 | 说明 |
| --- | --- |
| `NO_COLOR` | 非空（如 `NO_COLOR=1`）时禁用 ANSI 终端颜色 |
| `TERM` | 设为 `dumb` 时同样禁用终端颜色 |
| `PVESAIL_NO_CLEAR` | 设为 `1` 时切换菜单不清屏，便于保留终端日志 |
| `PVESAIL_PLAIN` | 设为 `1` 时启用朴素输出模式 |
| `PVESAIL_SKIP_CONFIRM` | 设为 `1` 时跳过多处交互确认，且在菜单 `1` 完成后跳过询问 LXC 换源。**操作前务必先执行 `unset PVESAIL_SKIP_CONFIRM`** |
