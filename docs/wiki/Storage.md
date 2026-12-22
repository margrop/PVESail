# 存储、文件共享与 local-lvm

[实机图解目录](Guide.md) · [恢复指南](Recovery.md)

先用 **12** 检查存储层次。**8** 会删除薄池，不能用来无损搬迁磁盘。

![存储状态、文件系统、ZFS 与共享菜单](images/storage.png)

## 12 → 1 至 3 查看容量

**1 看 PVE 存储**。先读 Type 和 Status，再看 Available。本机 local 是目录，local-lvm 是 LVM 薄池。两者均为 active，后者的可用容量无法直接供 local 存放 ISO。图中已遮盖私有共享名。

![PVE 存储容量与 local-lvm 的解析结果](images/pools.png)

**2 看底层磁盘和文件系统**。上半段 `lsblk` 显示磁盘、分区与逻辑卷，下半段 `df -hT` 显示挂载点和可用空间。图中根卷为 96G，另有约 1.7T 的数据薄池。树中两次出现的 pve-data 对应同一薄池，不能相加。

![磁盘分区与 LVM 元数据、数据卷关系](images/disk.png)

**3 看 ZFS**。本次 `zpool status` 无池，`zfs list` 无数据集。ARC 统计来自缓存模块，出现统计值无法证明存在可用池。使用 ZFS 的节点还需关注池健康、错误计数、数据集挂载点和配额。

![无 ZFS 池及数据集时的输出](images/zfs.png)

## 12 → 4 至 7 文件共享

**4** 查看本机 Samba、NFS 和监听端口。图中两项均为 inactive。作为客户端挂载远端 CIFS 存储与本机是否对外提供共享是两件事。

![本机共享服务状态节选](images/sharing.png)

| 子项 | 确认后执行 | 后续检查 |
| --- | --- | --- |
| 5 | 更新 APT，安装 samba，启用并启动 smbd.service | 配置目录权限和 Samba 用户，运行 `testparm` |
| 6 | 更新 APT，安装 nfs-kernel-server，启用并启动 nfs-server.service | 审核 /etc/exports 中的客户端范围和权限，确认后用 `exportfs -ra` 应用、`exportfs -v` 查看 |
| 7 | 显示示例，无写入 | 根据实际目录、用户组、客户端网段调整 |

安装前先限制防火墙访问范围。安装入口不会代建共享目录或写入示例。图中上半部分是 Samba 配置段，下方单行是 NFS 导出规则，需分别配置。完成后从允许的客户端验证读写，并检查未授权客户端无法访问。

![Samba 与 NFS 两种配置示例](images/example.png)

## 8 合并 local-lvm 到 local

> [!WARNING]
> 仅适用于满足检查条件的独立节点。**最终提示 [Y/n] 默认继续，取消请输入 n**。配置备份无法恢复被删除的薄池数据。

先迁出 VM、容器磁盘和快照，核对未挂载卷、配置引用和独立备份的可恢复性。用下面的只读命令交叉核对集群、卷组、薄池与目标挂载点。若 local 使用自定义路径，请替换最后一行的目录。

```sh
pvesh get /cluster/status --output-format json
pvesm status
lvs -a -o vg_name,lv_name,pool_lv,lv_size,data_percent
findmnt -T /var/lib/vz
```

![合并入口停止在缺少 nodes 的检查](images/merge.png)

本次预检停止，未删除任何卷。现场有两个需要分别核对的结果。

- 集群状态返回一个含单条记录的 JSON 数组，v0.1.0 的[检查逻辑](../../src/storage.rs)读取顶层 `nodes` 字段，因此报“缺少 nodes”。这条错误本身无法判断节点是否属于集群。
- **12 → 1** 显示 `vg=not detected`。实际配置使用 `vgname pve`，本版解析器匹配 `vg `，而 `lvs` 能看到 pve 卷组中的 data 薄池。不要为通过检查改写 PVE 配置，也不要根据 0.00% 使用率推断可以删除。

通过预检并确认后，程序备份 storage.cfg、复查引用，再依次移除存储 ID、删除薄池、用卷组全部剩余空间扩展 local 所在逻辑卷和文件系统、更新 local 允许的内容类型。若中途失败，记录阶段并核对 `pvesm status`、`lvs` 和 `df -hT`。只有薄池仍在时才可能通过恢复存储定义重新关联。薄池已删时应从独立备份恢复数据，避免重复执行合并。
