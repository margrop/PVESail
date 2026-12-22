# 故障处理与恢复

[手册首页](Home.md) · [完整功能图解](Guide.md) · [命令参考](CLI.md) · [菜单说明](Operations.md) · [架构与安全](Architecture-and-Files.md) · [常见问题](FAQ.md)

## 先保存现场

通过 SSH 或本地控制台登录。记录上一次操作、报错和程序打印的备份目录。将 `/var/lib/pvesail/` 连同重要节点配置复制到安全的持久存储，限制访问权限。该目录下的 `backups` 仅覆盖部分宿主文件，无法替代虚拟机和容器备份。

```sh
pveversion -v
uname -r
ls -lt /var/lib/pvesail/backups/
systemctl --failed
```

| 现象 | 检查与处理 |
| --- | --- |
| PVE 更新后概要增强消失 | 执行 `pvesail --diagnose-overview`。先核对软件包版本和备份。若提示补丁定位失败，保留原文件，避免强行套用旧补丁；无冲突时可运行 `pvesail --repair-overview-if-stale` |
| 管理页面无法打开或空白 | 在独立终端检查 `systemctl status pveproxy pvedaemon` 和 `journalctl -u pveproxy -u pvedaemon -n 80`，判断是否与最近界面变更相关，必要时经 `10 → 2 → 2` / `3` 恢复 |
| 只有一个镜像检查失败 | 分别核对镜像响应、DNS 与代理设置，避免直接换源 |
| 直通后主机显示消失 | 从带外控制台或 SSH 检查 `lspci -nnk`。若要恢复整卡绑定，优先使用 **4 → 1 → 7** 撤销选项，核对启动配置刷新成功后再重启 |
| 网卡改名后管理失联 | 通过本地或带外控制台用 `ip -br link` 确认新网卡名，修正 `/etc/network/interfaces` 或恢复 `grub`/`cmdline` 并刷新启动项 |

## 恢复配置

进入 **10 → 2**，先选 **1** 查看备份时间和用途。菜单会按类型查找最近备份，请核实它对应目标变更。菜单启动可能自动修复畸形 Deb822 文件，因此先在终端保存现场。

| 子选项 | 恢复范围 | 恢复后检查 |
| --- | --- | --- |
| 2 | 原版概要文件（`Nodes.pm`、`pvemanagerlib.js`、`index.html.tpl`） | 管理服务、页面与 `pvesail --diagnose-overview` |
| 3 | 订阅提示备份（`proxmoxlib.js`） | 强制刷新页面并核对其他定制 |
| 4 | 软件源、DNS 及工具创建的相关源文件（`proxmox.sources`、`ceph.sources` 等） | 检查 `apt-get update` 结果；已升级的软件包仍需单独处理 |
| 5 | 直通启动文件（`snapshot.json`）并刷新启动项；恢复前会先生成 `*-pre-restore-passthrough` 反向快照 | 确认刷新成功后再重启，复核驱动和设备绑定 |

如果提示回滚不完整或启动项刷新失败，**先不要重启**。保留恢复前快照和错误输出，通过控制台逐项核对。主机已无法启动时应从可用内核或救援环境恢复，菜单需要能够运行的 PVE 系统。

## 卸载程序

1. **先处理系统级配置**：卸载程序只移除 PVESail 自身、托管 systemd 服务/缓存脚本、状态目录并还原带 PVESail 标记的原版 UI，**不会**自动撤销系统升级、已删除的 `local-lvm`、内核卸载、NTP/SLAAC/网卡命名/直通启动参数或 VM 配置。需撤销的系统配置请先单独恢复。
2. **预览卸载计划**：以 root 执行 `pvesail --uninstall-preview`，核对以下四类清单：
   - **待移除项**：`/usr/local/bin/pvesail`、7 个托管的 `pvesail-*.service`/`.timer` 以及 `/usr/local/lib/pvesail/*.sh`；
   - **待还原 UI**：带 PVESail 标记的 `Nodes.pm`、`pvemanagerlib.js`、`index.html.tpl`、`proxmoxlib.js`；
   - **保留的遗留项**：如 `99-pvesail-whole-gpu.conf`、`99-pvesail-i915-sriov.conf`、`99-pvesail-i915-vf-vfio.rules`、`99-pvesail-ipv6-slaac.conf`、`/usr/local/pvesail-previous-*` 等，需人工核对；
   - **阻塞项**：若托管单元被手工修改、存在 systemd drop-in（`*.d/*.conf`）或概要补丁存在未知定制/损坏，卸载会被拦截，需先人工核查文件归属。
3. **执行卸载**：通过 SSH 或本地控制台执行 `pvesail --uninstall`（程序拒绝从 PVE Web Shell 执行），核对计划后输入 `UNINSTALL`。还原界面时会先比对 `dpkg-query` 官方 MD5，优先使用本地匹配备份，必要时通过 `apt-get download` 下载同版本原包解包校验后还原，并重启 `pveproxy` 与 `pvedaemon`。
4. **保存临时恢复目录**：立即把输出的临时恢复目录 `pvesail-removed-*` 移到安全的持久存储。保存其中的 `manifest.txt`、`files/` 和可能存在的 `state/`，避免重启或临时目录清理导致丢失。最后检查管理页面与剩余服务。
