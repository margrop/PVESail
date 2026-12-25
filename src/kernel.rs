//! Kernel management, GRUB/bootloader helpers, SLAAC, predictable names,
//! backup menu and self-update.

use std::fs;
use std::path::Path;

use regex::Regex;

use crate::app::{App, ERR_CANCELLED, ERR_UNINSTALLED};
use crate::state::{BootSnapshotManifest, FileSnapshot};
use crate::util::{
    backup_files, capture_file_snapshots, command_output, file_exists, getenv, look_path,
    read_trim, restore_file_snapshots, run_live, write_file_atomic, write_state_event,
};

pub fn valid_kernel_package_name(pkg: &str) -> bool {
    if pkg.chars().any(|c| c == ' ' || c == '\t' || c == '\r' || c == '\n') {
        return false;
    }
    let re = Regex::new(r"^(?:pve-(?:kernel|headers)-|proxmox-(?:kernel|headers)-)[A-Za-z0-9.+:~_-]+$").unwrap();
    re.is_match(pkg)
}

pub fn proxmox_boot_tool_configured() -> bool {
    look_path("proxmox-boot-tool").is_some()
}

pub fn refresh_configured_bootloaders() -> Result<(), String> {
    if Path::new("/etc/default/grub").exists() {
        run_live("update-grub", &[], &[]).map_err(|e| format!("更新 GRUB 失败：{}", e))?;
    }
    if proxmox_boot_tool_configured() {
        run_live("proxmox-boot-tool", &["refresh"], &[])
            .map_err(|e| format!("刷新 Proxmox Boot Tool 失败：{}", e))?;
    }
    Ok(())
}

#[allow(dead_code)]
pub fn refresh_passthrough_boot_files(kernel: &str) -> Result<(), String> {
    if kernel.trim().is_empty() {
        return Err("目标启动内核为空".to_string());
    }
    run_live("update-initramfs", &["-u", "-k", kernel], &[])
        .map_err(|e| format!("刷新 {} initramfs 失败：{}", kernel, e))?;
    refresh_configured_bootloaders()
}

pub fn kernel_boot_status() -> String {
    let mut out = String::new();
    let mode = if Path::new("/sys/firmware/efi").exists() {
        "EFI"
    } else {
        "BIOS"
    };
    let kernel = command_output("uname", &["-r"]).trim().to_string();
    let cmdline = read_trim("/proc/cmdline");
    out.push_str(&format!(
        "Running kernel: {}\nBoot mode: {}\nKernel cmdline: {}\n",
        kernel, mode, cmdline
    ));
    if proxmox_boot_tool_configured() {
        out.push_str(&format!(
            "\nProxmox Boot Tool:\n{}",
            command_output("proxmox-boot-tool", &["status"])
        ));
    } else {
        out.push_str("\nProxmox Boot Tool: not installed\n");
    }
    if Path::new("/etc/default/grub").exists() {
        out.push_str(&format!(
            "\nGRUB:\n{}",
            command_output("grep", &["-n", "^GRUB_", "/etc/default/grub"])
        ));
    }
    out
}

pub fn kernel_remove_menu(a: &mut App) -> Result<(), String> {
    let installed = command_output(
        "dpkg-query",
        &[
            "-W",
            "-f=${Package} ${Version}\n",
            "pve-kernel-*",
            "proxmox-kernel-*",
        ],
    );
    a.show_text("已安装内核", &installed);
    let pkg = a.prompt("请输入要卸载的内核包名，直接回车取消");
    let pkg = pkg.trim().to_string();
    if pkg.is_empty() {
        return Ok(());
    }
    if !valid_kernel_package_name(&pkg) {
        return Err("只允许输入单个 pve/proxmox kernel 或 headers 软件包名".to_string());
    }
    let status = command_output("dpkg-query", &["-W", "-f=${Status}", &pkg]);
    if status.trim() != "install ok installed" {
        return Err(format!("软件包未安装或不是精确包名：{}", pkg));
    }
    let running = command_output("uname", &["-r"]).trim().to_string();
    if pkg.contains(&running) {
        return Err(format!("拒绝删除当前运行内核：{}", running));
    }
    if pkg.starts_with("pve-kernel-") || pkg.starts_with("proxmox-kernel-") {
        // Reject meta-packages (no full kernel version like 6.x.y-z-pve) and guard remaining kernels.
        let has_version = pkg.ends_with("-pve") || pkg.ends_with("-pve-signed");
        if !has_version {
            return Err(format!(
                "拒绝卸载内核元包 {}（卸载元包可能连带移除 proxmox-ve）",
                pkg
            ));
        }
        let pinned = command_output("proxmox-boot-tool", &["kernel", "list"]);
        if pinned.lines().any(|l| {
            let t = l.trim();
            t.contains("pinned") && pkg.contains(t.split_whitespace().next().unwrap_or(""))
        }) {
            return Err(format!("拒绝删除已被 proxmox-boot-tool 固定的内核包：{}", pkg));
        }
        let other_kernels = installed
            .lines()
            .filter_map(|l| l.split_whitespace().next())
            .filter(|name| {
                *name != pkg
                    && (name.ends_with("-pve") || name.ends_with("-pve-signed"))
                    && (name.starts_with("pve-kernel-") || name.starts_with("proxmox-kernel-"))
            })
            .count();
        if other_kernels == 0 {
            return Err("卸载后将没有任何剩余可用内核，已拒绝执行".to_string());
        }
    }
    if !a.confirm(&format!("将卸载软件包：{}。继续？", pkg)) {
        return Ok(());
    }
    run_live(
        "apt-get",
        &["remove", "--purge", "-y", &pkg],
        &[("DEBIAN_FRONTEND", "noninteractive")],
    )?;
    write_state_event("kernel-remove", &pkg);
    Ok(())
}

pub fn valid_iface_name(iface: &str) -> bool {
    if iface.is_empty() || iface.len() > 15 || iface == "all" || iface == "default" || iface == "lo" {
        return false;
    }
    iface
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !iface.starts_with('-')
        && !iface.starts_with('.')
        && !iface.contains("..")
}

pub fn valid_kernel_pin_version(ver: &str) -> bool {
    !ver.is_empty()
        && !ver.starts_with('-')
        && ver
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'))
}

pub fn kernel_pin_menu(a: &mut App) -> Result<(), String> {
    if look_path("proxmox-boot-tool").is_none() {
        return Err("未找到 proxmox-boot-tool，当前节点可能未使用 Proxmox Boot Tool".to_string());
    }
    let list = command_output("proxmox-boot-tool", &["kernel", "list"]);
    a.show_text("启动内核状态", &list);
    let input = a.prompt("请输入要固定的内核版本，输入 unpin 取消固定，直接回车取消");
    let input = input.trim().to_string();
    if input.is_empty() {
        return Ok(());
    }
    if input == "unpin" {
        if !a.confirm("确认取消固定启动内核？") {
            return Err(ERR_CANCELLED.to_string());
        }
        run_live("proxmox-boot-tool", &["kernel", "unpin"], &[])?;
        run_live("proxmox-boot-tool", &["refresh"], &[])
    } else {
        if !valid_kernel_pin_version(&input) {
            return Err(format!("无效的内核版本格式：{}", input));
        }
        if !a.confirm(&format!("确认固定启动内核为 {}？", input)) {
            return Err(ERR_CANCELLED.to_string());
        }
        run_live("proxmox-boot-tool", &["kernel", "pin", &input], &[])?;
        run_live("proxmox-boot-tool", &["refresh"], &[])
    }
}

pub fn enable_slaac(a: &mut App) -> Result<(), String> {
    let iface = a.prompt("请输入要启用 SLAAC 的网卡名，例如 vmbr0/enp1s0");
    let iface = iface.trim().to_string();
    if iface.is_empty() {
        return Ok(());
    }
    if !valid_iface_name(&iface) {
        return Err(format!("网卡名格式无效或不允许：{}", iface));
    }
    if !Path::new(&format!("/proc/sys/net/ipv6/conf/{}", iface)).exists() {
        return Err(format!("网卡不存在或未启用 IPv6：{}", iface));
    }
    if !a.confirm(&format!(
        "将为 {} 设置 IPv6 accept_ra=2、autoconf=1，并立即生效。继续？",
        iface
    )) {
        return Err(ERR_CANCELLED.to_string());
    }
    let sysctl_file = "/etc/sysctl.d/99-pvesail-ipv6-slaac.conf";
    let snapshots = capture_file_snapshots(&[sysctl_file.to_string()])?;
    let accept_path = format!("/proc/sys/net/ipv6/conf/{}/accept_ra", iface);
    let autoconf_path = format!("/proc/sys/net/ipv6/conf/{}/autoconf", iface);
    let old_accept = read_trim(&accept_path);
    let old_autoconf = read_trim(&autoconf_path);
    if Path::new(sysctl_file).exists() {
        let _ = backup_files("ipv6-slaac", &[sysctl_file.to_string()]);
    }
    let restore_live = || {
        if !old_accept.is_empty() {
            let _ = run_live("sysctl", &["-w", &format!("net.ipv6.conf.{}.accept_ra={}", iface, old_accept)], &[]);
        }
        if !old_autoconf.is_empty() {
            let _ = run_live("sysctl", &["-w", &format!("net.ipv6.conf.{}.autoconf={}", iface, old_autoconf)], &[]);
        }
        let _ = restore_file_snapshots(&snapshots);
    };
    let res = (|| -> Result<(), String> {
        run_live("sysctl", &["-w", &format!("net.ipv6.conf.{}.accept_ra=2", iface)], &[])?;
        run_live("sysctl", &["-w", &format!("net.ipv6.conf.{}.autoconf=1", iface)], &[])?;
        let content = format!(
            "net.ipv6.conf.{}.accept_ra=2\nnet.ipv6.conf.{}.autoconf=1\n",
            iface, iface
        );
        write_file_atomic(sysctl_file, content.as_bytes(), 0o644)?;
        Ok(())
    })();
    if let Err(e) = res {
        restore_live();
        return Err(e);
    }
    write_state_event("network-ipv6-slaac", &iface);
    Ok(())
}

pub fn patch_grub_args(path: &str, words: &[&str]) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let re = Regex::new(r#"(?m)^GRUB_CMDLINE_LINUX_DEFAULT="([^"]*)""#).unwrap();
    if re.is_match(&text) {
        let new_text = re
            .replace_all(&text, |caps: &regex::Captures| {
                let mut parts: Vec<String> = caps[1]
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect();
                for w in words {
                    if !parts.iter().any(|p| p == w) {
                        parts.push((*w).to_string());
                    }
                }
                format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{}\"", parts.join(" "))
            })
            .into_owned();
        write_file_atomic(path, new_text.as_bytes(), 0o644)?;
    } else {
        let mut text = text;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!(
            "GRUB_CMDLINE_LINUX_DEFAULT=\"{}\"\n",
            words.join(" ")
        ));
        write_file_atomic(path, text.as_bytes(), 0o644)?;
    }
    Ok(())
}

#[allow(dead_code)]
pub fn set_grub_kernel_args(path: &str, args: &str) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let re = Regex::new(r#"(?m)^GRUB_CMDLINE_LINUX_DEFAULT="([^"]*)""#).unwrap();
    let new_text = if re.is_match(&text) {
        re.replace_all(&text, format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{}\"", args))
            .into_owned()
    } else {
        format!("{}\nGRUB_CMDLINE_LINUX_DEFAULT=\"{}\"\n", text.trim_end_matches('\n'), args)
    };
    write_file_atomic(path, new_text.as_bytes(), 0o644)
}

pub fn add_words_to_file(path: &str, words: &[&str]) -> Result<(), String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let mut parts: Vec<String> = text.split_whitespace().map(|s| s.to_string()).collect();
    for w in words {
        if !parts.iter().any(|p| p == w) {
            parts.push((*w).to_string());
        }
    }
    let content = format!("{}\n", parts.join(" "));
    write_file_atomic(path, content.as_bytes(), 0o644)
}

#[allow(dead_code)]
pub fn set_kernel_cmdline_args(path: &str, args: &str) -> Result<(), String> {
    let content = format!("{}\n", args.trim());
    write_file_atomic(path, content.as_bytes(), 0o644)
}

#[allow(dead_code)]
pub fn remove_kernel_arg(arg: &str) -> Result<(), String> {
    let grub = "/etc/default/grub";
    if Path::new(grub).exists() {
        let text = fs::read_to_string(grub).map_err(|e| e.to_string())?;
        let re = Regex::new(r#"(?m)^GRUB_CMDLINE_LINUX_DEFAULT="([^"]*)""#).unwrap();
        if re.is_match(&text) {
            let new_text = re
                .replace_all(&text, |caps: &regex::Captures| {
                    let parts: Vec<&str> = caps[1]
                        .split_whitespace()
                        .filter(|w| *w != arg)
                        .collect();
                    format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{}\"", parts.join(" "))
                })
                .into_owned();
            write_file_atomic(grub, new_text.as_bytes(), 0o644)?;
        }
    }
    let cmdline = "/etc/kernel/cmdline";
    if Path::new(cmdline).exists() {
        let text = fs::read_to_string(cmdline).map_err(|e| e.to_string())?;
        let parts: Vec<&str> = text.split_whitespace().filter(|w| *w != arg).collect();
        write_file_atomic(cmdline, format!("{}\n", parts.join(" ")).as_bytes(), 0o644)?;
    }
    refresh_configured_bootloaders()
}

pub fn predictable_iface_references_in_interfaces(text: &str) -> Vec<String> {
    let re = Regex::new(r"\b(?:enp|ens|eno|enx|wl[psox])[0-9A-Za-z._:-]+\b").unwrap();
    let mut hits = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if re.is_match(trimmed) {
            hits.push(trimmed.to_string());
        }
    }
    hits
}

pub fn disable_predictable_names(a: &mut App) -> Result<(), String> {
    let mut iface_hits = Vec::new();
    if let Ok(text) = fs::read_to_string("/etc/network/interfaces") {
        for h in predictable_iface_references_in_interfaces(&text) {
            iface_hits.push(format!("/etc/network/interfaces: {}", h));
        }
    }
    if let Ok(entries) = fs::read_dir("/etc/network/interfaces.d") {
        for e in entries.flatten() {
            if let Ok(text) = fs::read_to_string(e.path()) {
                for h in predictable_iface_references_in_interfaces(&text) {
                    iface_hits.push(format!("{}: {}", e.path().to_string_lossy(), h));
                }
            }
        }
    }
    if !iface_hits.is_empty() {
        a.show_text(
            "警告：检测到可预测网卡名引用（重启后极易失联）",
            &format!(
                "以下网络配置直接引用了 enp*/ens*/eno*/enx* 网卡名：\n{}\n\n\
                 写入 net.ifnames=0 biosdevname=0 后网卡将变为 eth0~ethN，若未同步修改上述配置，重启后节点将彻底断网。",
                iface_hits.join("\n")
            ),
        );
        if a.prompt("确认已备妥本地/带外控制台并继续请输入 I_HAVE_CONSOLE（其他任意输入取消）")
            != "I_HAVE_CONSOLE"
        {
            return Err(ERR_CANCELLED.to_string());
        }
    } else if !a.confirm("将写入 net.ifnames=0 biosdevname=0，重启后网卡名可能变化。请确认有本地控制台。继续？") {
        return Err(ERR_CANCELLED.to_string());
    }
    let mut files: Vec<String> = Vec::new();
    if Path::new("/etc/default/grub").exists() {
        files.push("/etc/default/grub".to_string());
    }
    if Path::new("/etc/kernel/cmdline").exists() {
        files.push("/etc/kernel/cmdline".to_string());
    }
    if let Err(e) = backup_files("net-ifnames", &files) {
        return Err(format!("备份启动配置失败：{}", e));
    }
    let snapshots = capture_file_snapshots(&files)?;
    let res = (|| -> Result<(), String> {
        if Path::new("/etc/default/grub").exists() {
            patch_grub_args("/etc/default/grub", &["net.ifnames=0", "biosdevname=0"])?;
        }
        if Path::new("/etc/kernel/cmdline").exists() {
            add_words_to_file("/etc/kernel/cmdline", &["net.ifnames=0", "biosdevname=0"])?;
        }
        refresh_configured_bootloaders()
    })();
    if let Err(e) = res {
        let _ = restore_file_snapshots(&snapshots);
        let _ = refresh_configured_bootloaders();
        return Err(e);
    }
    write_state_event("network-disable-predictable-names", "");
    Ok(())
}

pub fn latest_backup(pattern: &str) -> Option<String> {
    let re = Regex::new(pattern).ok()?;
    let mut dirs: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir("/var/lib/pvesail/backups") {
        for e in entries.flatten() {
            if e.path().is_dir() {
                let name = e.file_name().to_string_lossy().into_owned();
                if re.is_match(&name) {
                    dirs.push(e.path().to_string_lossy().into_owned());
                }
            }
        }
    }
    dirs.sort();
    dirs.pop()
}

pub fn backup_list() -> String {
    let mut entries: Vec<(String, String)> = Vec::new();
    if let Ok(rd) = fs::read_dir("/var/lib/pvesail/backups") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let mtime = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .map(|t| {
                    let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                    chrono::DateTime::from_timestamp(d.as_secs() as i64, 0)
                        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            entries.push((name, mtime));
        }
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0));
    if entries.is_empty() {
        "（没有备份）".to_string()
    } else {
        entries
            .into_iter()
            .map(|(n, t)| format!("{}  {}", t, n))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub fn source_backup_target(name: &str) -> Option<String> {
    match name {
        "resolv.conf" => Some("/etc/resolv.conf".to_string()),
        "sources.list" => Some("/etc/apt/sources.list".to_string()),
        "APLInfo.pm" => Some("/usr/share/perl5/PVE/APLInfo.pm".to_string()),
        "pveceph.pm" => Some("/usr/share/perl5/PVE/CLI/pveceph.pm".to_string()),
        other if (other.ends_with(".sources") || other.ends_with(".list"))
            && !other.contains('/')
            && !other.contains("..") =>
        {
            Some(format!("/etc/apt/sources.list.d/{}", other))
        }
        _ => None,
    }
}

pub fn restore_latest_sources(a: &mut App) -> Result<(), String> {
    let dir = latest_backup(r"sources").ok_or_else(|| "没有找到软件源备份".to_string())?;
    if !a.confirm(&format!(
        "将恢复最近软件源备份：{}\n，并移除备份中不存在的 PVESail 管理源。继续？",
        dir
    )) {
        return Ok(());
    }
    for name in ["proxmox.sources", "ceph.sources"] {
        let target = format!("/etc/apt/sources.list.d/{}", name);
        let in_backup = Path::new(&dir).join(name).exists();
        if !in_backup && Path::new(&target).exists() {
            let _ = fs::remove_file(&target);
        }
    }
    let mut restored = 0usize;
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            if !e.path().is_file() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(target) = source_backup_target(&name) {
                let data = fs::read(e.path()).map_err(|er| er.to_string())?;
                write_file_atomic(&target, &data, 0o644)?;
                restored += 1;
            }
        }
    }
    if restored == 0 {
        return Err("软件源备份中没有可恢复文件".to_string());
    }
    // Remove quarantined copies when the enabled file exists again.
    if let Ok(entries) = fs::read_dir("/etc/apt/sources.list.d") {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.contains(".disabled-by-pvesail") {
                let original = name.replace(".disabled-by-pvesail", "");
                if Path::new("/etc/apt/sources.list.d").join(&original).exists() {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
    run_live("apt-get", &["update"], &[])
        .map_err(|e| format!("文件已恢复，但 apt-get update 验证失败：{}", e))?;
    write_state_event("sources-restored", &dir);
    Ok(())
}

// ---- Boot snapshot backups ----

const BOOT_SNAPSHOT_ALLOWED: &[&str] = &[
    "/etc/default/grub",
    "/etc/kernel/cmdline",
    "/etc/modules",
    "/etc/initramfs-tools/modules",
    "/etc/modprobe.d/99-pvesail-whole-gpu.conf",
    "/etc/sysfs.d/99-pvesail-i915-sriov.conf",
    "/etc/udev/rules.d/99-pvesail-i915-vf-vfio.rules",
    "/var/lib/pvesail/passthrough-state.json",
];

pub fn latest_boot_backup_at() -> Option<String> {
    let mut dirs: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir("/var/lib/pvesail/backups") {
        for e in entries.flatten() {
            if !e.path().is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            // Exclude pre-restore snapshots so consecutive restores never loop onto themselves.
            if name.contains("pre-restore") {
                continue;
            }
            if name.contains("amd-gpu")
                || name.ends_with("-iommu-base")
                || name.ends_with("-whole-gpu")
                || (name.contains("passthrough") && !name.contains("vm-transaction"))
            {
                dirs.push(e.path().to_string_lossy().into_owned());
            }
        }
    }
    dirs.sort();
    dirs.pop()
}

pub fn read_boot_backup(dir: &str) -> Result<Vec<FileSnapshot>, String> {
    let snap_path = Path::new(dir).join("snapshot.json");
    if !snap_path.exists() {
        // Legacy fallback for old passthrough backups: grub/cmdline/modules files.
        let name = Path::new(dir).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if !name.contains("passthrough") {
            return Err("新格式备份缺少 snapshot.json，拒绝回退到更早的备份".to_string());
        }
        let mut out = Vec::new();
        for (file, target) in [
            ("grub", "/etc/default/grub"),
            ("cmdline", "/etc/kernel/cmdline"),
            ("modules", "/etc/modules"),
        ] {
            let p = Path::new(dir).join(file);
            if let Ok(data) = fs::read(&p) {
                out.push(FileSnapshot {
                    path: target.to_string(),
                    exists: true,
                    mode: 0o644,
                    data: crate::util::base64_encode(&data),
                    ..Default::default()
                });
            }
        }
        if out.is_empty() {
            return Err("备份不含可恢复的启动文件".to_string());
        }
        return Ok(out);
    }
    let data = fs::read(&snap_path).map_err(|e| e.to_string())?;
    if data.is_empty() || data.len() > 4 * 1024 * 1024 {
        return Err("启动快照为空或过大".to_string());
    }
    let manifest: BootSnapshotManifest =
        serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    if manifest.version != 1 {
        return Err("不支持的启动快照版本".to_string());
    }
    if manifest.snapshots.is_empty() || manifest.snapshots.len() > 32 {
        return Err("启动快照文件数量无效".to_string());
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for mut snap in manifest.snapshots {
        let clean = snap.path.clone();
        let allowed = BOOT_SNAPSHOT_ALLOWED.iter().any(|a| *a == clean);
        if !allowed || seen.contains(&clean) || clean.contains("..") {
            return Err(format!("拒绝不受支持/重复/链接快照路径：{}", snap.path));
        }
        seen.insert(clean.clone());
        // Prefer raw copy stored at backupDir/path when present.
        let raw = Path::new(dir).join(clean.trim_start_matches('/'));
        if let Ok(bytes) = fs::read(&raw) {
            snap.data = crate::util::base64_encode(&bytes);
            snap.exists = true;
        }
        out.push(snap);
    }
    Ok(out)
}

pub fn restore_boot_snapshots(dir: &str) -> Result<(), String> {
    let snaps = read_boot_backup(dir)?;
    let needs_initramfs = snaps.iter().any(|s| {
        s.path == "/etc/modules"
            || s.path == "/etc/initramfs-tools/modules"
            || s.path.starts_with("/etc/modprobe.d/")
    });
    restore_file_snapshots(&snaps)?;
    if needs_initramfs && look_path("update-initramfs").is_some() {
        run_live("update-initramfs", &["-u", "-k", "all"], &[])?;
    }
    refresh_configured_bootloaders()
}

impl App {
    pub fn restore_latest_passthrough(&mut self) -> Result<(), String> {
        let dir = latest_boot_backup_at().ok_or_else(|| "没有找到直通启动备份".to_string())?;
        let snaps = read_boot_backup(&dir)?;
        let mut listing = String::new();
        for s in &snaps {
            listing.push_str(&format!(
                "{}：{}\n",
                s.path,
                if s.exists { "恢复文件" } else { "删除（备份时不存在）" }
            ));
        }
        let msg = format!(
            "{}\n仅恢复所列文件，不恢复软件包或运行中的设备状态。将刷新全部内核 initramfs/启动项；需本地控制台及重启后复验。继续？",
            listing
        );
        if !self.confirm(&msg) {
            return Ok(());
        }
        let pre_snap = capture_file_snapshots(
            &snaps.iter().map(|s| s.path.clone()).collect::<Vec<_>>(),
        )
        .unwrap_or_default();
        let pre_dir = Path::new("/var/lib/pvesail/backups")
            .join(format!("{}-pre-restore-passthrough", crate::util::now_stamp_with_nanos()));
        let _ = fs::create_dir_all(&pre_dir);
        if let Ok(mdata) = serde_json::to_vec_pretty(&serde_json::json!({
            "Version": 1,
            "Reason": "pre-restore-passthrough",
            "Snapshots": pre_snap,
        })) {
            let _ = write_file_atomic(
                &pre_dir.join("snapshot.json").to_string_lossy(),
                &mdata,
                0o644,
            );
        }
        if let Err(e) = restore_boot_snapshots(&dir) {
            let _ = restore_file_snapshots(&pre_snap);
            return Err(format!("恢复失败（恢复前快照 {}）：{}", pre_dir.to_string_lossy(), e));
        }
        write_state_event("passthrough-restored", &format!("backup={},undo={}", dir, pre_dir.to_string_lossy()));
        self.message(&format!(
            "启动文件已恢复，待重启后复验；恢复前快照：{}",
            pre_dir.to_string_lossy()
        ));
        Ok(())
    }

}

pub fn backup_menu(a: &mut App) -> Result<(), String> {
    loop {
        a.header("备份与恢复", "PVESail 备份");
        a.item("1", "查看最近备份", "列出 /var/lib/pvesail/backups");
        a.item("2", "恢复原版概要信息", "从最近原版 overview 备份恢复");
        a.item("3", "恢复订阅提示备份", "从最近 subscription-notice 备份恢复");
        a.item("4", "恢复软件源备份", "恢复最近 sources 备份，并移除工具创建的源文件");
        a.item("5", "恢复直通启动文件备份", "恢复 grub/cmdline/modules 并刷新启动项");
        a.item("0", "返回", "回到主菜单");
        let choice = a.prompt("请选择");
        match choice.trim() {
            "" | "0" => return Ok(()),
            "1" => {
                let text = backup_list();
                a.show_text("最近备份", &text);
            }
            "2" => crate::overview::restore_latest_overview(a)?,
            "3" => crate::overview::restore_latest_subscription(a)?,
            "4" => restore_latest_sources(a)?,
            "5" => a.restore_latest_passthrough()?,
            other => a.message(&format!("未知选项：{}", other)),
        }
    }
}

#[allow(dead_code)]
fn _unused() {
    let _ = (file_exists, getenv, ERR_UNINSTALLED);
}
