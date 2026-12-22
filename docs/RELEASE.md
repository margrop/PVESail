# GitHub 首次公开与后续发布

## 首次公开前

- [ ] 确认 GitHub 所有者与仓库名。校对 Cargo.toml 中的 repository、README 标题和 LICENSE 署名。核对 margrop/PVESail、pvesail 与发布标签。
- [ ] 完成[第三方材料审查](../THIRD_PARTY.md)，尤其是 Windows 工具、安装脚本和模板。无法确认授权的文件不得进入公开提交或构建产物。移除附件时同步修改 src/assets.rs 并重测。AMD ROM 已不再内嵌；如重新引入须先确认再分发授权。
- [ ] 验证 install.sh 本地安装和离线校验，确认更新说明指向当前仓库，并核对外部网络请求。
- [ ] 用 `git status --short --ignored`、`git diff --cached --stat` 和 `git diff --cached` 检查待提交内容。检查历史和发布包，排除 analysis、artifacts、target、私人配置、凭证和未授权文件。忽略规则无法清除已提交的内容。
- [ ] 从干净检出在 Linux amd64/arm64 运行[构建与测试](../CONTRIBUTING.md)。在可恢复的 PVE 9.x 测试节点验证诊断、菜单启动、备份恢复、升级和卸载，记录实际测试范围。
- [ ] 在 GitHub 开启私密漏洞报告，确认 [SECURITY.md](../SECURITY.md) 中的渠道可用。检查 Issues 模板和 PR 模板。

## 仓库展示

[SVG 标志](brand/pvesail.svg) · [GitHub 头像](brand/pvesail-512.png) · [小图标](brand/pvesail-32.png)

建议简介为「面向 Proxmox VE 9 的 Rust 中文管理工具，支持节点诊断、概要增强、CPU 调频、直通配置与备份恢复。」

建议 Topics 为 `proxmox`、`proxmox-ve`、`pve`、`rust`、`homelab`、`vfio`、`sriov`。

[手册首页](wiki/Home.md) 可直接从主仓库访问。若启用 GitHub Wiki，先在网页创建 Home，再克隆独立的 Wiki 仓库。将 docs/wiki 下的 Markdown 文件复制到该仓库根目录，仅在副本中把相对页面链接改为 Wiki 页名（例如将 CLI.md 改为 CLI）。预览首页和各页返回链接，核对变更后单独提交。后续以主仓库文档为准同步，避免两处内容分叉。

## 每次发布

推送 `vX.Y.Z` 标签会触发 [GitHub Release 工作流](../.github/workflows/release.yml)：校验标签与 Cargo.toml、Cargo.lock、install.sh、site/install.sh 的版本一致，在 Linux 上测试并构建 amd64 与 arm64，创建 GitHub Release 并上传 `pvesail-linux-amd64`、`pvesail-linux-arm64`、`install.sh`、`offline-install.sh`、`pvesail-offline.tar.gz`、`SHA256SUMS` 和 `revision.txt`。也可在 Actions 页手动运行该工作流并填写已存在的标签。

- [ ] 核对 Cargo.toml、Cargo.lock、安装脚本和版本示例。记录标签对应的提交、工具链与构建环境。
- [ ] 完成下列人工检查后推送标签：`git tag -a v0.1.0 -m "PVESail v0.1.0" && git push origin v0.1.0`。
- [ ] 重新检查依赖、内嵌材料、变更后的权限和外部请求。使用可信发布渠道提供校验值、签名和必要的第三方声明。
- [ ] 从实际发布包在测试节点检查版本、哈希和升级路径。发布说明列出支持范围、已知限制、可能需要重启的变更、回退方式及未验证硬件。
- [ ] 核对 GitHub Release 资产与 SHA256SUMS。发布说明由 GitHub 自动生成，必要时在网页补充支持范围、已知限制、回退方式及未验证硬件。
