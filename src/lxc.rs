//! LXC template mirror configuration and download diagnostics.

use std::fs;
use std::path::Path;

use regex::Regex;

use crate::app::{App, ERR_CANCELLED};
use crate::util::{
    capture_file_snapshots, getenv, http_fetch, look_path, restore_file_snapshots, run_live,
    write_file_atomic, write_state_event, now_stamp_with_nanos,
};

const USTC_IMAGES: &str = "https://mirrors.ustc.edu.cn/proxmox/images";
const OFFICIAL_IMAGES: &str = "https://download.proxmox.com/images";
const APLINFO_PATH: &str = "/usr/share/perl5/PVE/APLInfo.pm";

pub fn valid_template_name(name: &str) -> bool {
    let re = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.+-]{0,199}\.tar\.(zst|xz|gz)$").unwrap();
    re.is_match(name) && !name.contains("..")
}

pub fn template_matches_arch(name: &str, arch: &str) -> bool {
    name.starts_with("debian-13-standard_") && name.contains(&format!("_{}.tar.", arch))
}

#[allow(dead_code)]
pub fn lxc_http_error(err: &str) -> String {
    let lower = err.to_lowercase();
    if lower.contains("no such host") || lower.contains("dns") {
        "DNS 解析失败，请检查节点 DNS".to_string()
    } else if lower.contains("timeout") || lower.contains("deadline") || lower.contains("i/o timeout") {
        "连接或读取超时，请检查出口".to_string()
    } else if lower.contains("tls:") || lower.contains("x509:") {
        "TLS 校验失败，请检查时间及证书".to_string()
    } else {
        "连接失败，请检查路由、代理或防火墙".to_string()
    }
}

fn fetch(base: &str, path: &str, timeout_s: u64, range: Option<&str>) -> Result<crate::util::HttpResponse, String> {
    let url = format!("{}{}", base, path);
    http_fetch(&url, timeout_s, Some(16 * 1024 * 1024), range)
}

pub fn probe_lxc(base: &str, template: &str, timeout_s: u64) -> Result<String, String> {
    if base != USTC_IMAGES && base != OFFICIAL_IMAGES {
        return Err("未识别的镜像".to_string());
    }
    let arch = crate::util::host_arch();
    if !template.is_empty() && !valid_template_name(template) {
        return Err(format!(
            "仅接受模板文件名，如 debian-13-standard_版本_{}.tar.zst",
            arch
        ));
    }

    // 1. Index
    let idx = fetch(base, "/aplinfo-pve-9.dat.gz", timeout_s, None)
        .map_err(|e| format!("模板索引：{}", e))?;
    if idx.status != 200 {
        return Err(format!("模板索引：HTTP {}", idx.status));
    }
    if idx.body.len() < 2 || idx.body[0] != 0x1f || idx.body[1] != 0x8b {
        return Err("索引不是 gzip，请排查代理或登录页".to_string());
    }
    let text = match crate::util::gunzip(&idx.body, 8 * 1024 * 1024) {
        Ok(t) => String::from_utf8_lossy(&t).into_owned(),
        Err(_) => return Err("索引损坏或过大".to_string()),
    };
    let mut names: Vec<String> = Vec::new();
    for line in text.split('\n') {
        if let Some(rest) = line.strip_prefix("Location: system/") {
            let name = rest.trim();
            if valid_template_name(name) {
                names.push(name.to_string());
            }
        }
    }
    let chosen = if template.is_empty() {
        names
            .iter()
            .find(|n| template_matches_arch(n, &arch))
            .cloned()
    } else {
        names.iter().find(|n| *n == template).cloned()
    };
    let chosen = match chosen {
        Some(n) => n,
        None => {
            return Err(format!(
                "模板索引中未找到匹配当前架构 {} 的 system 文件，请核对完整文件名及镜像同步情况",
                arch
            ))
        }
    };

    // 2. Signature
    let sig = fetch(base, "/aplinfo-pve-9.dat.asc", timeout_s, None)
        .map_err(|e| format!("索引签名：{}", e))?;
    let sig_text = String::from_utf8_lossy(&sig.body);
    if !sig_text.contains("-----BEGIN PGP SIGNATURE-----")
        || !sig_text.contains("-----END PGP SIGNATURE-----")
    {
        return Err("索引签名文件格式异常".to_string());
    }

    // 3. Template header (first 32 bytes)
    let path = format!("/system/{}", chosen);
    let head = fetch(base, &path, timeout_s, Some("0-31"))
        .map_err(|e| format!("模板文件 {}：{}", chosen, e))?;
    if head.status != 200 && head.status != 206 {
        return Err(format!("模板文件 {}：HTTP {}", chosen, head.status));
    }
    let body = &head.body;
    let magic_ok = if chosen.ends_with(".zst") {
        body.len() >= 4 && body[..4] == [0x28, 0xb5, 0x2f, 0xfd]
    } else if chosen.ends_with(".xz") {
        body.len() >= 6 && body[..6] == [0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00]
    } else if chosen.ends_with(".gz") {
        body.len() >= 2 && body[0] == 0x1f && body[1] == 0x8b
    } else {
        false
    };
    if !magic_ok {
        return Err("文件头不是预期压缩格式，检查镜像或代理".to_string());
    }
    Ok(format!(
        "索引和签名文件格式正常，实际验签由 pveam 执行\n模板 {} 前 32 字节可读，未下载完整文件",
        chosen
    ))
}

pub fn lxc_probe(base: &str, template: &str) -> Result<String, String> {
    probe_lxc(base, template, 20)
}

pub fn check_template_storage(pvesm_output: &str, storage: &str, template_size: Option<u64>) -> String {
    for line in pvesm_output.split('\n') {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.is_empty() {
            continue;
        }
        if fields[0] != storage {
            continue;
        }
        if fields.len() < 3 || fields[2] != "active" {
            return "目标模板存储未启用或不可用".to_string();
        }
        let avail_kib = fields.get(5).and_then(|s| s.parse::<u64>().ok());
        let avail_kib = match avail_kib {
            Some(v) => v,
            None => return "无法解析可用空间".to_string(),
        };
        if let Some(size) = template_size {
            let need_kib = size / 1024 + 1;
            if need_kib > avail_kib {
                return format!("存储可用 {} KiB，模板大小 {} 字节，空间不足", avail_kib, size);
            }
            return format!("存储可用 {} KiB，模板大小 {} 字节，按压缩包大小估算空间足够", avail_kib, size);
        }
        return format!("可用 {} KiB，模板大小未知，无法确认容量", avail_kib);
    }
    "找不到目标存储，请核对存储 ID 和 vztmpl 内容类型".to_string()
}

pub fn lxc_report(template: &str, storage: &str) -> (String, bool) {
    let storage = if storage.trim().is_empty() { "local" } else { storage.trim() };
    let storage_re = Regex::new(r"^[A-Za-z][A-Za-z0-9_.-]{0,99}$").unwrap();
    if !storage_re.is_match(storage) || (!template.is_empty() && !valid_template_name(template)) {
        return ("请输入有效的模板文件名和存储 ID".to_string(), false);
    }
    let mut out = String::new();
    let mut ok = true;

    match fs::read_to_string(APLINFO_PATH) {
        Err(_) => out.push_str("本机缺少 APLInfo.pm\n"),
        Ok(text) => {
            if text.contains(USTC_IMAGES) {
                out.push_str(&format!("APLInfo.pm 已使用中科大镜像：{}\n", USTC_IMAGES));
            } else if text.contains("download.proxmox.com/images") {
                out.push_str(&format!("APLInfo.pm 当前使用官方镜像：{}\n", OFFICIAL_IMAGES));
            } else {
                out.push_str("APLInfo.pm 未识别到受支持的模板地址\n");
                ok = false;
            }
        }
    }

    match lxc_probe(USTC_IMAGES, template) {
        Ok(msg) => out.push_str(&format!("{}\n", msg)),
        Err(e) => {
            out.push_str(&format!("镜像探测失败：{}\n", e));
            ok = false;
        }
    }

    if look_path("pvesm").is_none() {
        out.push_str("未找到 pvesm，无法核对本地存储。\n");
        ok = false;
    } else {
        match crate::util::run_with_timeout("pvesm", &["status", "--content", "vztmpl"], 8000) {
            Ok((true, text)) => {
                out.push_str(&format!("pvesm status --content vztmpl:\n{}\n", text));
                out.push_str(&check_template_storage(&text, storage, None));
                out.push('\n');
            }
            _ => {
                out.push_str("查询模板存储失败或超时\n");
                ok = false;
            }
        }
    }
    (out.trim_end().to_string(), ok)
}

pub fn lxc_mirror_text(existing: &str) -> Result<String, String> {
    let re = Regex::new(r"https?://download\.proxmox\.com/images\b").unwrap();
    let new_text = re.replace_all(existing, USTC_IMAGES).into_owned();
    if new_text == existing && !existing.contains(USTC_IMAGES) {
        return Err("APLInfo.pm 中未识别到受支持的模板地址，拒绝假报换源成功".to_string());
    }
    Ok(new_text)
}

pub fn refresh_lxc_templates_at(path: &str) -> Result<(), String> {
    run_live("perl", &["-c", path], &[])
        .map_err(|e| format!("{} 语法检查失败：{}", path, e))?;
    match run_live("timeout", &["--kill-after=10s", "90s", "pveam", "update"], &[]) {
        Ok(()) => Ok(()),
        Err(e) => {
            if e.contains("124") || e.contains("137") || e.contains("timed out") {
                Err(format!(
                    "LXC 模板索引刷新 90 秒超时，请检查 DNS 和镜像连通性，稍后从 7 → 8 单独重试：{}",
                    e
                ))
            } else {
                Err(format!("LXC 模板索引更新失败：{}", e))
            }
        }
    }
}

#[allow(dead_code)]
pub fn refresh_lxc_templates() -> Result<(), String> {
    refresh_lxc_templates_at(APLINFO_PATH)
}

pub fn configure_lxc_mirror_at(path: &str, backup_root: &str) -> Result<String, String> {
    let existing = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let new_text = lxc_mirror_text(&existing)?;
    let snapshots = capture_file_snapshots(&[path.to_string()])?;
    let dir = Path::new(backup_root).join(format!("{}-lxc-template", now_stamp_with_nanos()));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let manifest = serde_json::json!({"Version": 1, "Reason": "lxc-template", "Snapshots": snapshots});
    let mut mdata = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    mdata.push(b'\n');
    write_file_atomic(&dir.join("snapshot.json").to_string_lossy(), &mdata, 0o644)?;
    let backup = dir.to_string_lossy().into_owned();

    let mut result: Result<(), String> = write_file_atomic(path, new_text.as_bytes(), 0o644);
    if result.is_ok() {
        result = refresh_lxc_templates_at(path);
    }
    if result.is_ok() {
        // verify the written content matches
        match fs::read_to_string(path) {
            Ok(cur) if cur == new_text => {}
            Ok(_) => result = Err("APLInfo.pm 写入内容与预期不一致".to_string()),
            Err(e) => result = Err(e.to_string()),
        }
    }
    if let Err(e) = result {
        match restore_file_snapshots(&snapshots) {
            Ok(()) => {
                // verify restored content
                if fs::read_to_string(path).ok().as_deref() == Some(existing.as_str()) {
                    return Err(format!("{}；原镜像配置内容已恢复（备份 {}）", e, backup));
                }
                return Err(format!("{}；未能确认恢复，请核对备份 {}", e, backup));
            }
            Err(_) => return Err(format!("{}；未能确认恢复，请核对备份 {}", e, backup)),
        }
    }
    Ok(backup)
}

impl App {
    pub fn lxc_mirror_menu(&mut self) -> Result<(), String> {
        if !self.confirm("仅将 LXC 模板下载源切换到中科大镜像并刷新模板索引。先备份 APLInfo.pm，失败恢复；不修改 APT/DNS，不升级系统。继续？") {
            return Err(ERR_CANCELLED.to_string());
        }
        if let Err(e) = lxc_probe(USTC_IMAGES, "") {
            return Err(format!(
                "候选镜像预检失败，未改动模板配置：{}。请用 7 → 9 排查",
                e
            ));
        }
        let backup = match configure_lxc_mirror_at(APLINFO_PATH, "/var/lib/pvesail/backups") {
            Ok(b) => b,
            Err(e) => return Err(format!("LXC 镜像设置失败：{}", e)),
        };
        write_state_event("sources-lxc-template", &format!("backup={}", backup));
        self.message(&format!(
            "LXC 模板镜像已设置，索引刷新完成。请重新打开模板列表并重试下载。可在 7 → 9 单独测试模板和存储。备份：{}",
            backup
        ));
        Ok(())
    }

    pub fn offer_lxc_after_upgrade(&mut self) -> Result<(), String> {
        if getenv("PVESAIL_SKIP_CONFIRM") == "1" {
            println!("未更改 LXC 模板镜像。如需切换，请单独选择 7 → 8。");
            return Ok(());
        }
        match self.lxc_mirror_menu() {
            Ok(()) => Ok(()),
            Err(e) => Err(format!("系统换源和升级已完成，仅 LXC 步骤失败：{}", e)),
        }
    }
}

pub fn lxc_mirror_menu(a: &mut App) -> Result<(), String> {
    a.lxc_mirror_menu()
}
