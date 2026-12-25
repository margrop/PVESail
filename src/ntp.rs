//! NTP configuration helpers (chrony / systemd-timesyncd).

use std::fs;
use std::path::Path;

use regex::Regex;

use crate::app::{App, ERR_CANCELLED};
use crate::util::{
    backup_files, capture_file_snapshots, command_output, now_rfc3339, run_combined_env, run_live,
    write_file_atomic, write_state_event,
};

pub fn valid_ntp_servers(s: &str) -> bool {
    if s.contains('\r') || s.contains('\n') {
        return false;
    }
    let fields: Vec<&str> = s.split_whitespace().collect();
    if fields.is_empty() {
        return false;
    }
    let re = Regex::new(r"^[A-Za-z0-9._:%\[\]-]+$").unwrap();
    fields.iter().all(|f| re.is_match(f))
}

pub fn active_ntp_service() -> Result<String, String> {
    let candidates = ["chrony", "systemd-timesyncd", "ntp", "ntpsec"];
    let mut active = Vec::new();
    for svc in candidates {
        let out = command_output("systemctl", &["is-active", svc]);
        if out.trim() == "active" {
            active.push(svc.to_string());
        }
    }
    if active.len() != 1 {
        return Err("未检测到唯一受支持的活动 NTP 服务（chrony/timesyncd），请人工核对；不自动切换服务".to_string());
    }
    Ok(active.remove(0))
}

pub fn chrony_config_with_servers(existing: &str, servers: &str) -> Result<String, String> {
    if !valid_ntp_servers(servers) {
        return Err("NTP 服务器无效".to_string());
    }
    let mut out: Vec<String> = Vec::new();
    for line in existing.trim_end_matches('\n').split('\n') {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.first() == Some(&"#") && line.trim() == "# PVESail: primary NTP sources" {
            continue;
        }
        if matches!(fields.first(), Some(&"server") | Some(&"pool") | Some(&"peer")) {
            continue;
        }
        out.push(line.to_string());
    }
    out.push("# PVESail: primary NTP sources".to_string());
    for s in servers.split_whitespace() {
        out.push(format!("server {} iburst", s));
    }
    Ok(format!("{}\n", out.join("\n")))
}

/// Apply an NTP configuration file through a boot-file transaction:
/// snapshot backup, atomic write, optional verify and service refresh, rollback
/// on failure. Returns the backup directory (even on error when available).
pub fn apply_ntp_file(
    path: &str,
    content: &str,
    backup_root: &str,
    verify: Option<&dyn Fn() -> Result<(), String>>,
    refresh: Option<&dyn Fn() -> Result<(), String>>,
) -> Result<String, String> {
    let snapshots = capture_file_snapshots(&[path.to_string()])?;
    let dir = Path::new(backup_root).join(format!(
        "{}-ntp",
        crate::util::now_stamp_with_nanos()
    ));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let manifest = serde_json::json!({
        "Version": 1,
        "Reason": "ntp",
        "Snapshots": snapshots,
    });
    let mut mdata = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    mdata.push(b'\n');
    write_file_atomic(&dir.join("snapshot.json").to_string_lossy(), &mdata, 0o644)?;
    let backup = dir.to_string_lossy().into_owned();

    let mut result: Result<(), String> = write_file_atomic(path, content.as_bytes(), 0o644);
    if result.is_ok() {
        if let Some(v) = verify {
            result = v();
        }
    }
    let mut refreshed = false;
    if result.is_ok() {
        if let Some(r) = &refresh {
            refreshed = true;
            result = r();
        }
    }
    if let Err(e) = result {
        let restore = crate::util::restore_file_snapshots(&snapshots);
        if let Err(re) = restore {
            return Err(format!(
                "{}；回滚未完整成功（{}），请勿重启，备份：{}",
                e, re, backup
            ));
        }
        if refreshed {
            if let Some(r) = &refresh {
                if let Err(re) = r() {
                    return Err(format!(
                        "{}；配置已回滚但服务重启失败（{}），备份：{}",
                        e, re, backup
                    ));
                }
            }
        }
        return Err(format!("{}（配置已回滚，备份 {}）", e, backup));
    }
    Ok(backup)
}

impl App {
    pub fn set_ntp(&mut self, default_servers: &str) -> Result<(), String> {
        let servers = if default_servers.is_empty() {
            self.prompt("请输入 NTP 服务器，多个用空格分隔")
        } else {
            default_servers.to_string()
        };
        if servers.is_empty() || !valid_ntp_servers(&servers) {
            return Err("NTP 服务器格式无效".to_string());
        }
        let svc = active_ntp_service()?;
        let (config_path, new_content, details) = if svc == "chrony" {
            let path = "/etc/chrony/chrony.conf";
            let existing = match fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err("chrony 主配置不存在，拒绝创建未知配置".to_string());
                }
                Err(e) => return Err(e.to_string()),
            };
            let content = chrony_config_with_servers(&existing, &servers)?;
            (
                path.to_string(),
                content,
                "\n替换 chrony 主配置的 server/pool/peer；保留其他策略及 include/confdir/DHCP 补充源。".to_string(),
            )
        } else if svc == "systemd-timesyncd" {
            let path = "/etc/systemd/timesyncd.conf";
            let content = format!("[Time]\nNTP={}\nFallbackNTP=pool.ntp.org\n", servers);
            (path.to_string(), content, String::new())
        } else {
            return Err(format!(
                "当前时间服务为 {}，PVESail 仅自动修改 chrony 或 systemd-timesyncd，请手动编辑其配置文件",
                svc
            ));
        };

        let before = capture_file_snapshots(&[config_path.clone()])?;
        let msg = format!(
            "将为 {} 设置主 NTP 源：{}{}\n将备份后重启当前时间服务；不会安装或切换服务。继续？",
            svc, servers, details
        );
        if !self.confirm(&msg) {
            return Err(ERR_CANCELLED.to_string());
        }
        if active_ntp_service()? != svc {
            return Err("NTP 服务已改变，已停止".to_string());
        }
        let after = capture_file_snapshots(&[config_path.clone()])?;
        if before.len() != after.len()
            || before.iter().zip(after.iter()).any(|(a, b)| {
                a.exists != b.exists || a.data != b.data || a.link_target != b.link_target
            })
        {
            return Err("NTP 配置在确认期间已改变，已停止".to_string());
        }

        let svc_clone = svc.clone();
        let path_clone = config_path.clone();
        let verify = move || -> Result<(), String> {
            let out = run_combined_env(
                "chronyd",
                &["-p", "-f", &path_clone],
                &[],
            );
            match out {
                Ok(_) => Ok(()),
                Err(e) => Err(format!("NTP 配置校验失败：{}", e)),
            }
        };
        let svc_clone2 = svc_clone.clone();
        let refresh = move || -> Result<(), String> {
            run_live("systemctl", &["restart", &svc_clone2], &[])?;
            run_live("systemctl", &["is-active", "--quiet", &svc_clone2], &[])
        };
        let verify_opt: Option<&dyn Fn() -> Result<(), String>> =
            if svc == "chrony" { Some(&verify) } else { None };
        let backup = apply_ntp_file(
            &config_path,
            &new_content,
            "/var/lib/pvesail/backups",
            verify_opt,
            Some(&refresh),
        )?;
        write_state_event(
            "network-ntp",
            &format!("{}:{},backup={}", svc, servers, backup),
        );
        self.message(&format!(
            "NTP 配置已应用，服务已运行；不代表已完成同步。备份：{}",
            backup
        ));
        if svc == "chrony" {
            let sources = command_output("chronyc", &["-v", "sources"]);
            let tracking = command_output("chronyc", &["tracking"]);
            self.show_text(
                "当前时间源与同步状态",
                &format!("{}\n{}", sources, tracking),
            );
        } else {
            let out = command_output("timedatectl", &["timesync-status"]);
            self.show_text("时间同步状态", &out);
        }
        Ok(())
    }

    pub fn set_timezone(&mut self) -> Result<(), String> {
        let tz = self.prompt("请输入时区，直接回车使用 Asia/Shanghai");
        let tz = if tz.trim().is_empty() {
            "Asia/Shanghai".to_string()
        } else {
            tz.trim().to_string()
        };
        if tz.starts_with('-')
            || tz.contains("..")
            || !tz
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'))
        {
            return Err(format!("时区格式无效：{}", tz));
        }
        run_live("timedatectl", &["set-timezone", "--", &tz], &[])
    }
}

pub fn ntp_menu(a: &mut App) -> Result<(), String> {
    loop {
        a.header("NTP 自动校时", "系统时间同步和时区");
        a.item(
            "1",
            "一键设置阿里云 NTP 服务器",
            "ntp.aliyun.com time1.aliyun.com",
        );
        a.item(
            "2",
            "设置 Proxmox 系统 NTP 服务器",
            "手动输入 NTP 服务器列表",
        );
        a.item("3", "设置 Proxmox 系统时区", "默认 Asia/Shanghai");
        a.item("0", "返回", "回到主菜单");
        let choice = a.prompt("请选择");
        match choice.trim() {
            "" | "0" => return Ok(()),
            "1" => {
                a.set_ntp("ntp.aliyun.com time1.aliyun.com time2.aliyun.com")?;
                return Ok(());
            }
            "2" => {
                a.set_ntp("")?;
                return Ok(());
            }
            "3" => {
                a.set_timezone()?;
                return Ok(());
            }
            other => a.message(&format!("未知选项：{}", other)),
        }
    }
}

#[allow(dead_code)]
pub fn unused_backup_files_helper(reason: &str, files: &[String]) -> Result<String, String> {
    backup_files(reason, files)
}

#[allow(dead_code)]
pub fn unused_timestamp_helper() -> String {
    now_rfc3339()
}
