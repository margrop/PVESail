//! Interactive application state, terminal UI helpers and top-level menus.

use std::io::{self, IsTerminal, Write};

use crate::util::{getenv, require_pve9, require_root, VERSION};

pub const ERR_CANCELLED: &str = "操作已取消";
pub const ERR_UNINSTALLED: &str = "工具已卸载";

#[derive(Default)]
pub struct App {
    pub plain: bool,
    pub no_color: bool,
    /// Set during expert one-key mode to skip subsequent confirmations.
    pub auto_confirm: bool,
}

impl App {
    pub fn new() -> Self {
        let plain = getenv("PVESAIL_PLAIN") == "1";
        let no_color = !getenv("NO_COLOR").is_empty() || getenv("TERM") == "dumb";
        App { plain, no_color, auto_confirm: false }
    }

    pub fn is_terminal(&self) -> bool {
        io::stdout().is_terminal()
    }

    fn color(&self, code: &str) -> String {
        if !self.no_color && self.is_terminal() {
            format!("\x1b[{}m", code)
        } else {
            String::new()
        }
    }

    pub fn header(&self, title: &str, subtitle: &str) {
        if self.is_terminal() && getenv("PVESAIL_NO_CLEAR") != "1" {
            print!("\x1b[H\x1b[2J");
        }
        let cyan = self.color("36");
        let reset = self.color("0");
        let bold = self.color("1");
        let dim = self.color("2");
        println!("{}+{}+{}", cyan, "-".repeat(78), reset);
        println!("{}|{} {:<76} {}|{}", cyan, bold, title, cyan, reset);
        println!("{}|{} {:<76} {}|{}", cyan, dim, subtitle, cyan, reset);
        println!("{}+{}+{}", cyan, "-".repeat(78), reset);
    }

    pub fn section(&self, text: &str) {
        let cyan = self.color("36");
        let reset = self.color("0");
        println!("{}-------------------------{}-------------------------{}", cyan, text, reset);
    }

    pub fn item(&self, num: &str, title: &str, desc: &str) {
        let green = self.color("32");
        let reset = self.color("0");
        let bold = self.color("1");
        let dim = self.color("2");
        println!("  {}{:>2}{}  {}{}{}", green, num, reset, bold, title, reset);
        if !desc.is_empty() {
            println!("      {}{}{}", dim, desc, reset);
        }
    }

    pub fn prompt(&self, label: &str) -> String {
        let yellow = self.color("33");
        let reset = self.color("0");
        print!("{}{}：{}", yellow, label, reset);
        let _ = io::stdout().flush();
        read_line().trim().to_string()
    }

    pub fn confirm(&self, msg: &str) -> bool {
        if self.auto_confirm || getenv("PVESAIL_SKIP_CONFIRM") == "1" {
            return true;
        }
        print!("{} [y/N]: ", msg);
        let _ = io::stdout().flush();
        let s = read_line().trim().to_lowercase();
        s == "y" || s == "yes"
    }

    pub fn confirm_default_yes(&self, msg: &str) -> bool {
        if self.auto_confirm || getenv("PVESAIL_SKIP_CONFIRM") == "1" {
            return true;
        }
        print!("{} [Y/n]: ", msg);
        let _ = io::stdout().flush();
        let s = read_line().trim().to_lowercase();
        s.is_empty() || s == "y" || s == "yes"
    }

    pub fn message(&self, text: &str) {
        print!("\n{}", text);
        let _ = io::stdout().flush();
        if self.is_terminal() {
            print!("Press Enter to continue...");
            let _ = io::stdout().flush();
            let _ = read_line();
        }
    }

    pub fn show_text(&self, title: &str, text: &str) {
        println!("\n===== {} =====\n{}\n", title, text);
        if self.is_terminal() {
            print!("Press Enter to continue...");
            let _ = io::stdout().flush();
            let _ = read_line();
        }
    }

    pub fn run(&mut self) -> Result<(), String> {
        require_root()?;
        require_pve9()?;
        let files = crate::apt::repo_files();
        if let Err(e) = crate::apt::repair_malformed_deb822_sources(&files) {
            return Err(format!("修复 Deb822 软件源失败：{}", e));
        }
        crate::util::init_state()?;
        loop {
            self.header(
                &format!("PVESail · 轻舟 {}", VERSION),
                "Proxmox VE 9.x 一键辅助工具",
            );
            self.section("PVE 换源工具");
            self.item(
                "1",
                "一键设置 DNS、换源并更新系统",
                "中科大 PVE/Debian/Ceph 源，执行 dist-upgrade，LXC 模板可选",
            );
            self.item(
                "2",
                "去除订阅及仓库黄色提示",
                "隐藏无订阅弹窗和 no-subscription 仓库黄色提示",
            );
            self.section("PVE UI 修改");
            self.item(
                "3",
                "修改 PVE 概要信息",
                "CPU、传感器、NVME/SATA 磁盘信息展示与恢复",
            );
            self.section("PVE 高级配置");
            self.item(
                "4",
                "配置 IOMMU、核显直通、可选 SR-IOV、群晖 USB 引导等",
                "整卡直通与 SR-IOV 显式分流、PCI ID、固件、VM 参数向导",
            );
            self.section("PVE CPU 工作模式");
            self.item(
                "5",
                "配置 CPU 电源管理 P-State 状态",
                "AMD x86：Passive、Guided、Active",
            );
            self.item(
                "6",
                "配置 CPU 工作模式",
                "Intel EPP / AMD P-State / governor",
            );
            self.section("其他工具");
            self.item("7", "系统维护", "IPv6 SLAAC、内核卸载、启动内核、NTP");
            self.item(
                "8",
                "合并 local-lvm 到 local（危险）",
                "删除 local-lvm 并扩容 local 所在文件系统",
            );
            self.item(
                "9",
                "禁止系统修改网卡名称，使用 eth0 ~ ethN",
                "写入 net.ifnames=0 biosdevname=0",
            );
            self.section("PVESail");
            self.item(
                "10",
                "工具维护",
                "健康检查、备份恢复、更新说明、网络诊断与卸载",
            );
            self.item(
                "11",
                "高手推荐-一键设定",
                "执行 1、2、3-1、4-1-1，不启用 SR-IOV",
            );
            self.item("12", "存储与共享", "PVE 存储、磁盘、ZFS、Samba、NFS");
            self.item("0", "退出", "关闭菜单");
            let choice = self.prompt("请选择");
            match self.run_choice(&choice) {
                Ok(()) => {}
                Err(e) => {
                    if e == ERR_UNINSTALLED {
                        return Ok(());
                    }
                    if e == ERR_CANCELLED {
                        self.message(&e);
                    } else {
                        self.message(&format!("错误：{}", e));
                    }
                }
            }
        }
    }

    pub fn run_choice(&mut self, raw: &str) -> Result<(), String> {
        let choice = raw.trim();
        match choice {
            "" => Ok(()),
            "0" => std::process::exit(0),
            "1" => crate::apt::sources_one_key(self),
            "2" => crate::overview::theme_disable_notice(self),
            "3" => crate::overview::overview_menu(self),
            "4" => crate::passthrough::passthrough_menu(self),
            "5" => crate::cpu::cpu_pstate_menu(self),
            "6" => crate::cpu::cpu_menu(self),
            "7" => self.system_maintenance_menu(),
            "8" => crate::storage::remove_local_lvm(self),
            "9" => crate::kernel::disable_predictable_names(self),
            "10" => self.maintenance_menu(),
            "11" => self.expert_one_key(),
            "12" => crate::storage::storage_menu(self),
            other => Err(format!("未知选项：{}", other)),
        }
    }

    pub fn system_maintenance_menu(&mut self) -> Result<(), String> {
        loop {
            self.header("系统维护", "IPv6、内核、启动内核、NTP");
            self.item("1", "通过 SLAAC 获取 IPv6", "为指定网卡启用 IPv6 autoconf/accept_ra");
            self.item("2", "卸载内核及头文件", "列出并删除非当前内核包");
            self.item("3", "设置 PVE 启动内核", "proxmox-boot-tool kernel pin/unpin");
            self.item("4", "设置 NTP 自动校时服务器", "NTP 服务器与时区");
            self.item("5", "查看软件源状态", "DNS、Debian、PVE、Ceph 和 LXC 下载地址");
            self.item("6", "查看内核与启动状态", "运行内核、EFI/BIOS、cmdline、boot-tool");
            self.item("7", "刷新启动项", "按实际配置刷新 GRUB / Proxmox Boot Tool");
            self.item("8", "更换 LXC 模板镜像并刷新索引", "先检查候选镜像，不升级系统或更改 APT/DNS");
            self.item("9", "LXC 下载诊断", "只读检查索引、签名文件、模板和存储容量");
            self.item("0", "返回", "回到主菜单");
            let choice = self.prompt("请选择");
            match choice.trim() {
                "" | "0" => return Ok(()),
                "1" => crate::kernel::enable_slaac(self)?,
                "2" => crate::kernel::kernel_remove_menu(self)?,
                "3" => crate::kernel::kernel_pin_menu(self)?,
                "4" => crate::ntp::ntp_menu(self)?,
                "5" => {
                    let text = crate::apt::sources_status();
                    self.show_text("软件源状态", &text);
                }
                "6" => {
                    let text = crate::kernel::kernel_boot_status();
                    self.show_text("内核与启动状态", &text);
                }
                "7" => {
                    if self.confirm("将按当前实际启动配置刷新 GRUB / Proxmox Boot Tool。继续？") {
                        crate::kernel::refresh_configured_bootloaders()?;
                    }
                }
                "8" => crate::lxc::lxc_mirror_menu(self)?,
                "9" => {
                    let template = self.prompt(&format!(
                        "模板文件名（留空优先探测 Debian 13 {}）",
                        crate::util::host_arch()
                    ));
                    let storage = self.prompt("存储 ID（默认 local）");
                    let (text, _ok) = crate::lxc::lxc_report(&template, &storage);
                    self.show_text("LXC 下载诊断", &text);
                }
                other => self.message(&format!("未知选项：{}", other)),
            }
        }
    }

    pub fn maintenance_menu(&mut self) -> Result<(), String> {
        loop {
            self.header("工具维护", "健康检查、备份恢复、更新说明");
            self.item("1", "健康检查", "硬件、服务、虚拟机状态概览");
            self.item("2", "备份与恢复", "恢复 PVESail 创建的备份");
            self.item("3", "更新说明", "查看 PVESail 项目地址与本地更新方法");
            self.item("4", "网络诊断", "只读检测 Debian 与 PVE 镜像");
            self.item("5", "完整卸载", "预览并备份，移除工具与托管服务，还原界面");
            self.item("0", "返回", "回到主菜单");
            let choice = self.prompt("请选择");
            match choice.trim() {
                "" | "0" => return Ok(()),
                "1" => {
                    let text = crate::diagnostics::health_report();
                    self.show_text("健康检查", &text);
                }
                "2" => crate::kernel::backup_menu(self)?,
                "3" => self.show_text("PVESail 更新说明", &format!(
                    "本地版本 {}\n项目地址 {}\n请核对源码来源，在 Linux amd64/arm64 重新构建并备份后安装。详见 docs/wiki/Installation.md。此菜单不会下载或执行脚本。",
                    VERSION, env!("CARGO_PKG_REPOSITORY")
                )),
                "4" => {
                    let (text, _ok) = crate::diagnostics::network_report();
                    self.show_text("网络诊断", &text);
                }
                "5" => {
                    return crate::uninstall::uninstall(self, false);
                }
                other => self.message(&format!("未知选项：{}", other)),
            }
        }
    }

    pub fn expert_one_key(&mut self) -> Result<(), String> {
        if !self.confirm("高手推荐将依次执行：1 换源更新、2 去订阅/仓库提示、3 概要增强、4 IOMMU/VFIO 基础配置。继续？") {
            return Err(ERR_CANCELLED.to_string());
        }
        self.auto_confirm = true;
        let res = (|| -> Result<(), String> {
            crate::apt::sources_one_key(self)?;
            crate::overview::theme_disable_notice(self)?;
            crate::overview::overview_apply(self)?;
            crate::passthrough::enable_iommu(self)
        })();
        self.auto_confirm = false;
        res
    }
}

/// Read a line from stdin, stripping trailing CR/LF. On EOF/error with no data,
/// exits 0 (matching the original `readLine` behavior).
pub fn read_line() -> String {
    let mut s = String::new();
    match io::stdin().read_line(&mut s) {
        Ok(0) => std::process::exit(0),
        Ok(_) => {}
        Err(_) => std::process::exit(0),
    }
    s.trim_end_matches(['\r', '\n']).to_string()
}
