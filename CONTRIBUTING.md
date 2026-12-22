# 参与 PVESail

欢迎提交文档修正、脱敏的兼容性反馈和小范围功能改动。安全问题请按[安全报告流程](SECURITY.md)私下提交。

## 本地验证

使用稳定版 Rust，在仓库根目录以普通用户运行以下检查。测试无需在生产节点上执行。

```sh
cargo test --locked
cargo build --release --locked
./target/release/pvesail --version
bash -n install.sh
```

单元测试在 [src/main.rs](src/main.rs)，命令行测试在 [tests/cli.rs](tests/cli.rs)。新增系统操作时，优先用临时目录和模拟输入覆盖文件缺失、重复执行、用户取消、部分失败与恢复路径。涉及 PVE、硬件或重启时，在可恢复的测试环境验证，并注明未覆盖的场景。

## 从哪里读代码

| 范围 | src 下的文件 |
| --- | --- |
| 参数、菜单、状态和文件操作 | main.rs、app.rs、state.rs、util.rs |
| 软件源、模板、网络及系统检查 | apt.rs、lxc.rs、diagnostics.rs |
| 概要、UPS 与功耗 | overview.rs、nut.rs、power.rs、templates/ |
| CPU、直通和内置附件 | cpu.rs、passthrough.rs、assets.rs |
| 启动、恢复、存储、校时与卸载 | kernel.rs、storage.rs、ntp.rs、uninstall.rs |

## 提交前

- 每个 PR 聚焦一个问题，说明使用场景、实际行为、变更范围和验证结果。命令或菜单变化时同步更新 [Wiki 源文档](docs/wiki/Home.md)。
- 对 root 操作说明会写哪些文件、访问哪些站点、重启哪些服务，以及失败后如何恢复。避免在测试中修改宿主机真实配置。
- 附带材料请说明来源及许可。请勿提交原版二进制、分析转储、真实节点配置、密钥或完整日志。
