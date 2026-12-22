# PVESail 官网部署

## 发布链路

- [官网](https://pvesail.margrop.net/) 由 [GitHub Actions](../.github/workflows/pages.yml) 从 main 构建并发布。网站版本可从 [revision.txt](https://pvesail.margrop.net/revision.txt) 查看，纯文档提交不会触发部署。
- GitHub Pages 使用账号现有的 Pages 域名，项目路径为 `https://blog.margrop.net/PVESail/`。项目设置中保留 HTTPS 强制跳转，使用 Actions 发布，无需在 GitHub Pages 里重新绑定 pvesail 子域名。Actions 忽略站点内的 CNAME 文件。
- Cloudflare 管理 pvesail.margrop.net 的代理 CNAME，目标为 margrop.github.io。Worker `pvesail-pages` 只绑定 `pvesail.margrop.net/*`，按 [pages-edge.js](pages-edge.js) 中的文件列表通过 HTTPS 读取 Pages。若新增页面或改动下载路径，需同步修改并部署此 Worker。不要把该路由绑定到博客或其他站点。
- [统计面板](https://pvesail-telemetry.margrop.net/) 使用独立的 Vercel 项目和 DNS 记录。详见[统计服务说明](../telemetry/README.md)。

## 核验发布

确认 Actions 中 build 和 publish 均通过。使用空目录下载并核对以下文件，确认校验值与同一构建的 GitHub Pages artifact 一致。

```sh
set -e
for file in SHA256SUMS pvesail-linux-amd64 pvesail-linux-arm64 install.sh offline-install.sh pvesail-offline.tar.gz
do
  curl -qfsS "https://pvesail.margrop.net/$file" -o "$file"
done
sha256sum -c SHA256SUMS
bash -n install.sh
```

如上下游缓存暂时返回不同版本，暂停安装，等待缓存更新后重新下载验证。不要跳过证书或 SHA-256 校验。需要回退时在 main 恢复经过验证的源文件并重新发布，检查 revision.txt 和安装包。
