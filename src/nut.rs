//! Remote NUT UPS target management.

use std::fs;
use std::path::Path;

use regex::Regex;

use crate::app::App;
use crate::util::{
    capture_file_snapshots, look_path, restore_file_snapshots, run_with_timeout, write_file_atomic,
    write_state_event, now_stamp_with_nanos,
};

pub const NUT_TARGET_PATH: &str = "/var/lib/pvesail/nut-target";

pub fn nut_target(input: &str) -> Result<String, String> {
    let s = input.trim();
    let err = || "请输入 UPS名@主机:端口，IPv6 地址加方括号，不要输入密码".to_string();
    let (ups, hostpart) = match s.split_once('@') {
        Some((u, h)) => (u, h),
        None => return Err(err()),
    };
    let ups_re = Regex::new(r"^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,126}$").unwrap();
    if !ups_re.is_match(ups) {
        return Err(err());
    }
    if hostpart.is_empty() {
        return Err(err());
    }
    // Split host and port; default port 3493 when no explicit port.
    let (host, port): (String, u16);
    if hostpart.starts_with('[') {
        match hostpart.rsplit_once("]:") {
            Some((h, p)) => {
                host = h.trim_start_matches('[').to_string();
                port = p.parse::<u16>().map_err(|_| err())?;
            }
            None => {
                host = hostpart.trim_start_matches('[').trim_end_matches(']').to_string();
                port = 3493;
            }
        }
    } else if hostpart.matches(':').count() == 1 {
        let (h, p) = hostpart.rsplit_once(':').unwrap();
        host = h.to_string();
        port = p.parse::<u16>().map_err(|_| err())?;
    } else {
        // No port or bare IPv6 without brackets
        if hostpart.contains(':') {
            return Err(err());
        }
        host = hostpart.to_string();
        port = 3493;
    }
    if port == 0 {
        return Err(err());
    }
    let host_re = Regex::new(
        r"^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$",
    )
    .unwrap();
    let is_ip = host.parse::<std::net::IpAddr>().is_ok();
    if !is_ip && (host.len() > 253 || !host_re.is_match(&host)) {
        return Err(err());
    }
    let formatted_host = if host.contains(':') && is_ip {
        format!("[{}]:{}", host, port)
    } else {
        format!("{}:{}", host, port)
    };
    Ok(format!("{}@{}", ups, formatted_host))
}

pub fn upsc_read(target: &str, timeout_ms: u64) -> Result<String, String> {
    if look_path("upsc").is_none() {
        return Err("未找到 upsc，请先安装 nut-client".to_string());
    }
    match run_with_timeout("upsc", &[target], timeout_ms) {
        Ok((true, out)) => Ok(out),
        Ok((false, _)) => Err("upsc 查询失败，请检查 UPS 名称和服务端访问权限".to_string()),
        Err(e) if e == "timeout" => Err("NUT 查询超时，请检查地址、端口和网络".to_string()),
        Err(_) => Err("upsc 查询失败，请检查 UPS 名称和服务端访问权限".to_string()),
    }
}

const ALLOWED_KEYS: &[&str] = &[
    "ups.status",
    "battery.charge",
    "battery.runtime",
    "battery.charge.low",
    "ups.load",
    "ups.model",
    "device.model",
    "input.voltage",
    "ups.realpower.nominal",
    "battery.voltage",
    "output.voltage",
];

pub fn query_nut(target: &str, timeout_ns: u64) -> Result<String, String> {
    let t = nut_target(target)?;
    let timeout_ms = (timeout_ns / 1_000_000).max(1);
    let out = upsc_read(&t, timeout_ms)?;
    let mut lines: Vec<String> = Vec::new();
    let mut has_status = false;
    for line in out.split('\n') {
        let (key, val) = match line.split_once(':') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => continue,
        };
        if key.is_empty() || val.is_empty() {
            continue;
        }
        if key == "ups.status" {
            has_status = true;
        }
        if ALLOWED_KEYS.contains(&key) {
            lines.push(format!("{}: {}", key, val));
        }
    }
    if !has_status {
        return Err("未读到 ups.status，无法确认所选 UPS 状态".to_string());
    }
    Ok(lines.join("\n"))
}

pub fn saved_nut(path: &str) -> Result<String, String> {
    let p = Path::new(path);
    let md = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e.to_string()),
    };
    if md.file_type().is_symlink() || !md.is_file() {
        return Err("远程 NUT 配置文件异常，拒绝读取".to_string());
    }
    let data = fs::read_to_string(p).map_err(|e| e.to_string())?;
    let s = data.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    nut_target(s)
}

pub fn set_remote_nut(target: &str, backup_root: &str) -> Result<String, String> {
    let new_val = if target.trim().is_empty() {
        String::new()
    } else {
        nut_target(target)?
    };
    let snapshots = capture_file_snapshots(&[NUT_TARGET_PATH.to_string()])?;
    let dir = Path::new(backup_root).join(format!("{}-nut-target", now_stamp_with_nanos()));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let manifest = serde_json::json!({"Version": 1, "Reason": "nut-target", "Snapshots": snapshots});
    let mut mdata = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    mdata.push(b'\n');
    write_file_atomic(&dir.join("snapshot.json").to_string_lossy(), &mdata, 0o644)?;
    let content = if new_val.is_empty() { String::new() } else { format!("{}\n", new_val) };
    if let Err(e) = write_file_atomic(NUT_TARGET_PATH, content.as_bytes(), 0o644) {
        let _ = restore_file_snapshots(&snapshots);
        return Err(format!("{}（备份 {}）", e, dir.to_string_lossy()));
    }
    let _ = write_state_event("nut-target", &format!("target={},backup={}", new_val, dir.to_string_lossy()));
    Ok(dir.to_string_lossy().into_owned())
}

impl App {
    pub fn remote_nut_menu(&mut self) -> Result<(), String> {
        let cur = saved_nut(NUT_TARGET_PATH).unwrap_or_default();
        self.header(
            "远程 NUT UPS",
            "只读 upsc，不修改 upsmon、关机策略或服务端。目标地址对本机用户可读，不保存账号密码。",
        );
        let src = if cur.is_empty() { "本地自动检测".to_string() } else { cur.clone() };
        println!("当前来源：{}", src);
        let input = self.prompt("输入 UPS名@主机:端口 或仅输入主机列出 UPS（默认 3493），t 测试当前，off 恢复本地，回车取消");
        let input = input.trim().to_string();
        if input.is_empty() {
            return Ok(());
        }
        if input == "off" {
            if cur.is_empty() {
                return Err("尚未设置远程 UPS".to_string());
            }
            if !self.confirm("删除远程目标并恢复本地自动检测？") {
                return Ok(());
            }
            let backup = set_remote_nut("", "/var/lib/pvesail/backups")?;
            self.message(&format!(
                "UPS 来源已更新。备份：{}。若尚未启用新版概要增强，请选择 3 → 1 安装或修复。",
                backup
            ));
            return Ok(());
        }
        if input == "t" {
            if cur.is_empty() {
                return Err("尚未设置远程 UPS".to_string());
            }
            let out = query_nut(&cur, 1_500_000_000)?;
            self.show_text(&format!("远程 UPS {}", cur), &out);
            return Ok(());
        }
        let target = if input.contains('@') {
            nut_target(&input)?
        } else {
            // List UPS names on the given host.
            let host_target = nut_target(&format!("ups@{}", input))?;
            let host = host_target.split('@').nth(1).unwrap_or(&input).to_string();
            let out = match run_with_timeout("upsc", &["-l", &host], 1500) {
                Ok((true, o)) => o,
                Ok((false, _)) => return Err("upsc 查询失败，请检查 UPS 名称和服务端访问权限".to_string()),
                Err(e) if e == "timeout" => return Err("NUT 查询超时，请检查地址、端口和网络".to_string()),
                Err(_) => return Err("upsc 查询失败，请检查 UPS 名称和服务端访问权限".to_string()),
            };
            let re = Regex::new(r"^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,126}$").unwrap();
            let names: Vec<String> = out
                .split_whitespace()
                .map(|s| s.to_string())
                .filter(|s| re.is_match(s))
                .collect();
            if names.is_empty() {
                return Err("服务器没有返回可选 UPS".to_string());
            }
            let joined = names.join("、");
            let name = self.prompt(&format!("可选 UPS：{}，输入名称（回车取消）", joined));
            let name = name.trim().to_string();
            if name.is_empty() {
                return Ok(());
            }
            if !names.contains(&name) {
                return Err("请选择列表内的设备".to_string());
            }
            let h = host_target.split('@').nth(1).unwrap_or("");
            nut_target(&format!("{}@{}", name, h))?
        };
        let out = query_nut(&target, 1_500_000_000)?;
        println!("{}", out);
        if !self.confirm(&format!(
            "将 {} 设为概要唯一 UPS 来源？离线时显示不可用，不切换到其他设备。",
            target
        )) {
            return Ok(());
        }
        let backup = set_remote_nut(&target, "/var/lib/pvesail/backups")?;
        self.message(&format!(
            "UPS 来源已更新。备份：{}。若尚未启用新版概要增强，请选择 3 → 1 安装或修复。",
            backup
        ));
        Ok(())
    }
}
