# 命令行参考

[手册首页](Home.md) · [菜单说明](Operations.md) · [恢复与卸载](Recovery.md)

以下参数接在 `pvesail` 后。每次只使用一个操作，分发器读取第一个参数。无参数会尝试进入菜单，并检查 root 和 PVE 9。未知参数返回 2。脚本中请按下表写全参数。

## 诊断与查询

| 参数 | 行为 |
| --- | --- |
| `-h` 或 `--help` | 查看常用命令，无需 root |
| `-v` 或 `--version` | 输出 PVESail 版本号，无需 root |
| `--diagnose-cpu` | 查看 CPU 调频状态，要求 root 和 PVE 9 |
| `--diagnose-overview` | 查看概要补丁、依赖和配置，要求 root 和 PVE 9 |
| `--diagnose-network` | 联网检查中科大 Debian、PVE 镜像 |
| `--diagnose-lxc [模板文件名] [存储ID]` | 检查模板索引、签名文件、下载地址和存储，默认使用 local |
| `--read-remote-nut` | 查询已保存的远程 UPS 目标，未设置时可能静默失败 |
| `--sample-package-power` | 采样 CPU 封装功耗，依赖硬件及读取权限 |
| `--overview-package-power` | 优先读功耗缓存，未命中时尝试采样 |
| `--uninstall-preview` | 展示卸载计划与阻塞项，要求 root 和 PVE 9 |

仅指定存储时保留空的模板参数。例如，检查名为 local 的存储并让程序选择模板。

```sh
pvesail --diagnose-lxc "" local
```

诊断命令成功退出仅表示该入口正常返回。请同时阅读报告。网络或 LXC 检查失败通常返回 1，LXC 参数过多返回 2，单次功耗读取失败返回 3。旧参数 `--it5571-read-only-fans` 已禁用，返回 2。

## 会写入或持续运行的入口

| 参数 | 影响 |
| --- | --- |
| `--repair-overview-if-stale` | 按状态尝试修复概要补丁，可能重启管理服务 |
| `--repair-subscription-if-stale` | 按状态尝试修复订阅提示补丁 |
| `--apply-cpu-settings` | 从 cpu-settings.json 应用调频设置 |
| `--cache-package-power` | 写入 /run/pvesail-power/package-power-cache |
| `--watch-package-power` | 每 5 秒尝试写功耗缓存，持续运行至停止或失败 |
| `--uninstall` | 展示计划并要求输入 UNINSTALL，详见[卸载步骤](Recovery.md) |

设置 `NO_COLOR=1` 可关闭颜色，`PVESAIL_NO_CLEAR=1` 可保留终端内容。操作前检查并清除 `PVESAIL_SKIP_CONFIRM`，值为 1 时会跳过多处确认。
