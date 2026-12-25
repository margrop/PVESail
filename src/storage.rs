//! Storage menu, status reports, sharing package install and local-lvm merge.

use std::fs;
use std::path::Path;

use regex::Regex;

use crate::app::{App, ERR_CANCELLED};
use crate::util::{
    backup_files, command_output, getenv, look_path, run_live, write_state_event,
};

pub fn storage_menu(a: &mut App) -> Result<(), String> {
    loop {
        a.header("存储与共享", "PVE 存储、磁盘、ZFS、Samba、NFS");
        a.item("1", "查看 PVE 存储状态", "pvesm status 与 local-lvm 配置");
        a.item("2", "查看磁盘与文件系统", "lsblk 与 df");
        a.item("3", "查看 ZFS 状态", "zpool、zfs 与 ARC");
        a.item("4", "查看共享服务状态", "Samba、NFS 和监听端口");
        a.item("5", "安装 Samba", "只安装并启动服务，不创建共享");
        a.item("6", "安装 NFS server", "只安装并启动服务，不修改 /etc/exports");
        a.item("7", "显示共享配置示例", "只读示例，不写入配置");
        a.item("0", "返回", "回到主菜单");
        let choice = a.prompt("请选择");
        match choice.trim() {
            "" | "0" => return Ok(()),
            "1" => {
                let text = storage_pve_status();
                a.show_text("PVE 存储状态", &text);
            }
            "2" => {
                let lsblk = command_output("lsblk", &["-o", "NAME,TYPE,SIZE,FSTYPE,MOUNTPOINTS,MODEL"]);
                let df = command_output("df", &["-hT"]);
                let text = format!("$ lsblk\n{}\n$ df\n{}", lsblk, df);
                a.show_text("磁盘与文件系统", &text);
            }
            "3" => {
                let text = storage_zfs_status();
                a.show_text("ZFS 状态", &text);
            }
            "4" => {
                let text = storage_share_status();
                a.show_text("共享服务状态", &text);
            }
            "5" => install_sharing_package(a, "samba", "smbd.service")?,
            "6" => install_sharing_package(a, "nfs-kernel-server", "nfs-server.service")?,
            "7" => {
                let example = "[data]\n  path = /srv/share/data\n  browseable = yes\n  read only = no\n  guest ok = no\n  valid users = @sambashare\n\n/srv/share/data 192.168.1.0/24(rw,sync,no_subtree_check)\n\n以上仅为示例。请先规划目录、用户、权限和允许的客户端，再分别使用 testparm 或 exportfs -ra 验证。";
                a.show_text("共享配置示例", example);
            }
            other => a.message(&format!("未知选项：{}", other)),
        }
    }
}

pub fn parse_local_lvm_info(text: &str) -> (String, String) {
    let mut in_block = false;
    let mut vg = String::new();
    let mut thinpool = String::new();
    for line in text.split('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("lvmthin:") {
            in_block = trimmed.split_whitespace().nth(1) == Some("local-lvm");
            continue;
        }
        if in_block {
            if trimmed.starts_with("vgname ") || trimmed.starts_with("vg ") {
                vg = trimmed.split_whitespace().nth(1).unwrap_or("").to_string();
            } else if trimmed.starts_with("thinpool ") {
                thinpool = trimmed.split_whitespace().nth(1).unwrap_or("").to_string();
            } else if !line.starts_with(' ') && !line.starts_with('\t') && !trimmed.is_empty() {
                in_block = false;
            }
        }
    }
    (vg, thinpool)
}

pub fn local_lvm_info() -> (String, String) {
    let text = fs::read_to_string("/etc/pve/storage.cfg").unwrap_or_default();
    parse_local_lvm_info(&text)
}

pub fn storage_pve_status() -> String {
    let (vg, thinpool) = local_lvm_info();
    let status = command_output("pvesm", &["status"]);
    let vg = if vg.is_empty() { "not detected".to_string() } else { vg };
    let thinpool = if thinpool.is_empty() { "not detected".to_string() } else { thinpool };
    format!("{}\nlocal-lvm: vg={} thinpool={}\n", status.trim_end(), vg, thinpool)
}

pub fn storage_zfs_status() -> String {
    if look_path("zpool").is_none() {
        return "zpool not installed; ZFS may not be in use.\n".to_string();
    }
    let mut out = format!("$ zpool status\n{}", command_output("zpool", &["status"]));
    out.push_str(&format!("\n$ zfs list\n{}", command_output("zfs", &["list"])));
    if Path::new("/proc/spl/kstat/zfs/arcstats").exists() {
        let arc = command_output("grep", &["-E", "^(size|c_max) ", "/proc/spl/kstat/zfs/arcstats"]);
        out.push_str(&format!("\nARC stats:\n{}", arc));
    }
    out
}

pub fn storage_share_status() -> String {
    let ss = command_output("ss", &["-lntup"]);
    let re = Regex::new(r":(111|139|445|2049)\s").unwrap();
    let lines: Vec<String> = ss
        .split('\n')
        .filter(|l| re.is_match(l))
        .map(|l| l.to_string())
        .collect();
    let ports = if lines.is_empty() {
        "No Samba/NFS listening ports found.".to_string()
    } else {
        lines.join("\n")
    };
    let samba = command_output("systemctl", &["is-active", "smbd.service"]);
    let nfs = command_output("systemctl", &["is-active", "nfs-server.service"]);
    format!(
        "Samba: {}\nNFS: {}\n\nListening ports:\n{}",
        samba.trim(),
        nfs.trim(),
        ports
    )
}

pub fn install_sharing_package(a: &mut App, pkg: &str, svc: &str) -> Result<(), String> {
    if !a.confirm(&format!(
        "将执行 apt-get update，安装 {} 并启动 {}；不会创建共享目录或修改共享配置。继续？",
        pkg, svc
    )) {
        return Err(ERR_CANCELLED.to_string());
    }
    run_live("apt-get", &["update"], &[])?;
    run_live(
        "apt-get",
        &["install", "-y", pkg],
        &[("DEBIAN_FRONTEND", "noninteractive")],
    )?;
    run_live("systemctl", &["enable", "--now", svc], &[])?;
    write_state_event("storage-sharing-installed", &format!("pkg={},svc={}", pkg, svc));
    Ok(())
}

fn local_storage_path_internal() -> String {
    let text = fs::read_to_string("/etc/pve/storage.cfg").unwrap_or_default();
    let mut in_block = false;
    for line in text.split('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("dir:") {
            in_block = trimmed.split_whitespace().nth(1) == Some("local");
            continue;
        }
        if in_block && trimmed.starts_with("path ") {
            return trimmed.split_whitespace().nth(1).unwrap_or("/var/lib/vz").to_string();
        }
        if in_block && !line.starts_with(' ') && !line.starts_with('\t') && !trimmed.is_empty() {
            in_block = false;
        }
    }
    "/var/lib/vz".to_string()
}

pub fn local_mount_info(path: &str) -> (String, String, String) {
    let out = command_output("findmnt", &["-n", "-o", "SOURCE,FSTYPE,TARGET", "-T", path]);
    let fields: Vec<&str> = out.split_whitespace().collect();
    (
        fields.first().copied().unwrap_or("").to_string(),
        fields.get(1).copied().unwrap_or("").to_string(),
        fields.get(2).copied().unwrap_or("").to_string(),
    )
}

pub fn lvm_lv_path(lv: &str) -> String {
    command_output("lvs", &["-o", "lv_path", "--noheadings", lv]).trim().to_string()
}

pub fn lvm_vg_name(lv: &str) -> String {
    command_output("lvs", &["-o", "vg_name", "--noheadings", lv]).trim().to_string()
}

pub fn parse_thin_pool_children(out: &str, vg: &str, thinpool: &str) -> Vec<String> {
    let qualified = format!("{}/{}", vg, thinpool);
    let mut children = Vec::new();
    for line in out.split('\n') {
        let parts: Vec<&str> = line.trim().split(',').collect();
        if parts.len() >= 2 {
            let lv = parts[0].trim();
            let pool = parts[1].trim();
            if !lv.is_empty() && (pool == thinpool || pool == qualified) {
                children.push(lv.to_string());
            }
        }
    }
    children
}

pub fn thin_pool_children(vg: &str, thinpool: &str) -> Result<Vec<String>, String> {
    let out = crate::util::run_combined(
        "lvs",
        &["-o", "lv_name,pool_lv", "--noheadings", "--separator", ",", vg],
    )
    .map_err(|e| format!("无法查询 VG {} 中的薄池子卷（lvs 失败）：{}", vg, e.trim()))?;
    Ok(parse_thin_pool_children(&out, vg, thinpool))
}

pub fn supported_online_extend_fstype(fstype: &str) -> bool {
    matches!(fstype.trim(), "ext4" | "ext3" | "ext2" | "xfs")
}

pub fn parse_standalone_cluster_status(json_text: &str) -> Result<(), String> {
    let v: serde_json::Value =
        serde_json::from_str(json_text).map_err(|_| "无法解析集群状态：JSON 无效".to_string())?;
    if let Some(arr) = v.as_array() {
        let has_cluster = arr
            .iter()
            .any(|item| item.get("type").and_then(|t| t.as_str()) == Some("cluster"));
        if has_cluster {
            return Err("检测到集群配置，集群禁止合并 local-lvm".to_string());
        }
        let node_count = arr
            .iter()
            .filter(|item| item.get("type").and_then(|t| t.as_str()) == Some("node"))
            .count();
        if node_count == 1 {
            return Ok(());
        }
        return Err("未确认唯一独立节点，拒绝合并 local-lvm".to_string());
    }
    if let Some(nodes) = v.get("nodes").and_then(|n| n.as_array()) {
        if nodes.len() == 1 {
            return Ok(());
        }
        return Err("未确认唯一独立节点，拒绝合并 local-lvm".to_string());
    }
    Err("无法解析集群状态：缺少节点列表".to_string())
}

pub fn require_standalone_storage() -> Result<(), String> {
    if Path::new("/etc/pve/corosync.conf").exists() {
        return Err("无法确认独立节点：存在集群配置或无法读取；集群禁止合并 local-lvm".to_string());
    }
    if Path::new("/etc/pve/storage.cfg").exists() {
        // storage.cfg is cluster-shared; require a single-node status from pvesh.
        let out = command_output(
            "pvesh",
            &["get", "/cluster/status", "--output-format", "json"],
        );
        if out.trim().is_empty() {
            return Err("无法核实集群状态，拒绝合并：无法读取集群状态".to_string());
        }
        return parse_standalone_cluster_status(&out);
    }
    Err("无法确认独立节点：存在集群配置或无法读取；集群禁止合并 local-lvm".to_string())
}

pub fn local_lvm_references_at(dir: &str) -> Result<Vec<String>, String> {
    let mut refs = Vec::new();
    for sub in ["qemu-server", "lxc"] {
        let d = Path::new(dir).join(sub);
        let entries = match fs::read_dir(&d) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(format!(
                    "无法读取存储引用目录 {}：{}",
                    d.to_string_lossy(),
                    e
                ))
            }
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".conf") {
                continue;
            }
            let text = fs::read_to_string(e.path()).map_err(|er| {
                format!("无法核实存储引用 {}：{}", e.path().to_string_lossy(), er)
            })?;
            if text.contains("local-lvm") {
                refs.push(format!("{}/{}", sub, name));
            }
        }
    }
    Ok(refs)
}

pub fn remove_local_lvm(a: &mut App) -> Result<(), String> {
    require_standalone_storage()?;
    // Print basic standalone node info
    let hostname = command_output("hostname", &[]);
    println!("节点：{}", hostname.trim());
    println!("确认本机为独立节点，无集群配置。");

    let refs = local_lvm_references_at("/etc/pve")?;
    if !refs.is_empty() {
        return Err(format!(
            "检测到 VM/CT 配置仍引用 local-lvm，已停止：\n{}",
            refs.join("\n")
        ));
    }
    let (vg, thinpool) = local_lvm_info();
    if vg.is_empty() || thinpool.is_empty() {
        return Err("没有检测到 storage ID 为 local-lvm 的 LVM-thin 配置，无法执行合并".to_string());
    }
    let local_path = local_storage_path_internal();
    let (source, fstype, mount_target) = local_mount_info(&local_path);
    if source.is_empty() || !source.starts_with("/dev/") {
        return Err(format!(
            "local 路径 {} 挂载源为 {}，不是可识别的 LVM LV，无法自动合并",
            local_path, source
        ));
    }
    if !supported_online_extend_fstype(&fstype) {
        return Err(format!(
            "local 路径 {} 的文件系统类型为 {:?}，不支持自动 lvextend -r 在线扩容，拒绝合并",
            local_path, fstype
        ));
    }
    let lv_path = lvm_lv_path(&source);
    let local_vg = lvm_vg_name(&source);
    if lv_path.is_empty() || local_vg.is_empty() {
        return Err(format!(
            "挂载源 {} 不是可识别的 LVM 逻辑卷，无法自动合并",
            source
        ));
    }
    if local_vg != vg {
        return Err(format!(
            "local 所在 VG 为 {}，local-lvm 所在 VG 为 {}，不在同一 VG，无法安全合并",
            local_vg, vg
        ));
    }
    let thin_target = format!("{}/{}", vg, thinpool);
    let children = thin_pool_children(&vg, &thinpool)?;
    if !children.is_empty() {
        return Err(format!(
            "thinpool {} 仍包含逻辑卷，拒绝删除：{}",
            thin_target,
            children.join(", ")
        ));
    }
    let info = format!(
        "local 路径：{}\n挂载点：{}\n文件系统：{}\nlocal LV：{}\nlocal-lvm thinpool：{}",
        local_path, mount_target, fstype, lv_path, thin_target
    );
    println!("\n===== 即将合并的存储信息 =====\n{}\n", info);
    println!(
        "警告：将不可逆删除 storage ID local-lvm 与实际 LV {}，并执行 lvextend -r 扩容 {}。",
        thin_target, lv_path
    );
    if a.prompt("确认继续请输入 MERGE（其他任意输入取消）") != "MERGE" {
        return Err(ERR_CANCELLED.to_string());
    }
    let backup = match backup_files("local-lvm", &["/etc/pve/storage.cfg".to_string()]) {
        Ok(b) => b,
        Err(e) => return Err(format!("备份 storage.cfg 失败，未执行任何删除：{}", e)),
    };
    write_state_event(
        "storage-merge-local-lvm-started",
        &format!("vg={},thinpool={},backup={}", vg, thinpool, backup),
    );
    require_standalone_storage()?;
    let refs2 = local_lvm_references_at("/etc/pve")?;
    if !refs2.is_empty() {
        return Err(format!("确认期间出现 local-lvm 引用，拒绝删除：{:?}", refs2));
    }
    let children2 = thin_pool_children(&vg, &thinpool)?;
    if !children2.is_empty() {
        return Err(format!(
            "确认期间 thinpool {} 出现新逻辑卷，拒绝删除：{}",
            thin_target,
            children2.join(", ")
        ));
    }
    let storage_cfg_backup = fs::read("/etc/pve/storage.cfg").ok();
    // Stage 1: remove storage ID
    run_live("pvesm", &["remove", "local-lvm"], &[])
        .map_err(|e| format!("阶段 1/4：移除 storage ID local-lvm 失败；磁盘未删除：{}", e))?;
    write_state_event("storage-merge-local-lvm-stage", "storage-id-removed:");
    // Stage 2: lvremove thinpool
    if let Err(e) = run_live("lvremove", &["-y", &thin_target], &[]) {
        let mut rollback_note = String::new();
        if let Some(orig) = storage_cfg_backup {
            match fs::write("/etc/pve/storage.cfg", orig) {
                Ok(()) => rollback_note = "（已自动还原 /etc/pve/storage.cfg）".to_string(),
                Err(re) => {
                    rollback_note = format!(
                        "（自动还原 /etc/pve/storage.cfg 失败：{}，请根据备份 {} 手工恢复）",
                        re, backup
                    );
                }
            }
        }
        return Err(format!(
            "阶段 2/4：删除 {} 失败。thinpool 尚在{}：{}",
            thin_target, rollback_note, e
        ));
    }
    write_state_event("storage-merge-local-lvm-stage", "thinpool-removed:");
    // Stage 3: extend local LV
    if let Err(e) = run_live("lvextend", &["-r", "-l", "+100%FREE", &lv_path], &[]) {
        return Err(format!(
            "阶段 3/4：thinpool 已删除，但扩容 {} 失败。数据卷未被删除，请先运行 lvextend -r -l +100%%FREE {} 完成恢复：{}",
            lv_path, lv_path, e
        ));
    }
    write_state_event("storage-merge-local-lvm-stage", "local-extended:");
    // Stage 4: update content types
    if let Err(e) = run_live(
        "pvesm",
        &[
            "set",
            "local",
            "--content",
            "images,iso,vztmpl,backup,rootdir,snippets,import",
        ],
        &[],
    ) {
        return Err(format!(
            "阶段 4/4：磁盘扩容已完成，但更新 local 内容类型失败；请重试 pvesm set local --content images,iso,vztmpl,backup,rootdir,snippets,import：{}",
            e
        ));
    }
    write_state_event(
        "storage-merge-local-lvm",
        &format!("vg={},thinpool={},to={},backup={}", vg, thinpool, lv_path, backup),
    );
    let _ = getenv;
    Ok(())
}
