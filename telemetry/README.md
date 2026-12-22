# PVESail 安装统计

[统计面板](https://pvesail-telemetry.margrop.net/) · [近 30 天汇总](https://pvesail-telemetry.margrop.net/api/events) · [安装脚本](../site/install.sh)

## 数据范围

默认不发送。只有在官网勾选自愿上报或为在线安装脚本加上 `--report` 时才对当次生效。主程序、仓库根目录的本地安装器、离线包均不发送事件。上报失败不改变安装退出状态。

在线脚本完成平台、权限和目标路径检查后，按退出结果向 `POST /api/events` 发送 JSON，只接受两个字段。

| 字段 | 可选值 |
| --- | --- |
| version | v0.2.0 |
| event | install（目标原先不存在）、update（覆盖已有程序）、failure（安装失败） |

服务只在私有 Vercel Blob 中保存按 UTC 日期汇总的计数。读取时返回最近 30 天，写入时移除更早记录。没有写入时旧计数可能留存。页面与 JSON 公开展示相同的汇总，边缘缓存可能延迟约两分钟。

应用不保存原始请求、IP、主机名、硬件信息或持久标识。GitHub Pages、Vercel 等基础设施处理网络请求时仍可能接触 IP 和请求头。统计不做设备去重，匿名入口可能收到重复或模拟事件。每个函数实例每分钟最多接受 30 次有效写入，这不能代替全局限流。

## 维护

在本目录执行 `npm ci` 和 `npm test`。部署目标为 Vercel 项目 pvesail-telemetry，使用私有 Blob 及平台注入的 BLOB_READ_WRITE_TOKEN。使用已授权的 Vercel CLI 链接已有项目后，执行 `vercel deploy --prod`。仅部署本目录，勿上传 .env 文件或凭据。此服务独立部署，GitHub Pages 工作流只处理官网和 Linux 安装包。

发布新版本时同步修改安装脚本、CI 版本检查和服务允许的版本。当前统计为单版本设计，更换版本时应切换计数文件并保留旧版本的明确标签，避免合并后误标。
