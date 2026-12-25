//! Complete uninstall: plan, archive managed files, stop/remove units,
//! restore stock PVE UI files from installed package version, archive state.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::app::{App, ERR_UNINSTALLED};
use crate::util::{
    command_output, now_stamp_with_nanos, require_pve9, require_root, run_combined, run_quiet,
    sha256_hex, write_state_event,
};

const CPU_UNIT: &str = "# Managed by PVESail: CPU startup settings v1\n[Unit]\nDescription=Apply PVESail CPU governor and EPP\nAfter=systemd-modules-load.service systemd-sysctl.service\nConditionPathExists=/var/lib/pvesail/cpu-settings.json\n\n[Service]\nType=oneshot\nExecStart=/usr/local/bin/pvesail --apply-cpu-settings\nTimeoutStartSec=20\n\n[Install]\nWantedBy=multi-user.target\n";
const LEGACY_POWER_SERVICE: &str = "# Managed by PVESail: bounded package power cache\n[Unit]\nDescription=PVESail CPU package power sampler\nPartOf=pvesail-package-power.timer\n\n[Service]\nType=exec\nRuntimeDirectory=pvesail-power\nRuntimeDirectoryMode=0755\nExecStartPre=/usr/local/bin/pvesail --cache-package-power\nExecStart=/usr/local/bin/pvesail --watch-package-power\nTimeoutStartSec=10\n";
const POWER_SERVICE_RUNTIME: &str = "RuntimeDirectory=pvesail-power\nRuntimeDirectoryMode=0755\n";
const LEGACY_BASELINE_SERVICE: &str = "[Unit]\nDescription=PVESail overview baseline max cache\n\n[Service]\nType=oneshot\nExecStart=/usr/local/lib/pvesail/overview-baseline-cache.sh\n";
const LEGACY_BASELINE_TIMER: &str = "[Unit]\nDescription=Refresh PVESail overview baseline max cache\n\n[Timer]\nOnBootSec=20s\nOnUnitActiveSec=10min\nAccuracySec=30s\nUnit=pvesail-overview-baseline-cache.service\n\n[Install]\nWantedBy=timers.target\n";
const LEGACY_DISK_SERVICE: &str = "[Unit]\nDescription=PVESail disk SMART cache\n\n[Service]\nType=oneshot\nExecStart=/usr/local/lib/pvesail/disk-smart-cache.sh\n";
const LEGACY_DISK_TIMER: &str = "[Unit]\nDescription=Refresh PVESail disk SMART cache\n\n[Timer]\nOnBootSec=30s\nOnUnitActiveSec=5min\nAccuracySec=30s\nUnit=pvesail-disk-smart-cache.service\n\n[Install]\nWantedBy=timers.target\n";

const UI_FILES: &[&str] = &[
    "/usr/share/perl5/PVE/API2/Nodes.pm",
    "/usr/share/pve-manager/js/pvemanagerlib.js",
    "/usr/share/pve-manager/index.html.tpl",
    "/usr/share/javascript/proxmox-widget-toolkit/proxmoxlib.js",
];

fn managed_removal_files() -> Vec<(String, Vec<String>)> {
    let power_service_no_runtime = LEGACY_POWER_SERVICE.replace(POWER_SERVICE_RUNTIME, "");
    let power_timer_old = crate::power::POWER_TIMER.replace("OnUnitInactiveSec=5s", "OnUnitInactiveSec=60s");
    vec![
        (
            "/etc/systemd/system/pvesail-cpu-settings.service".to_string(),
            vec![CPU_UNIT.to_string()],
        ),
        (
            "/etc/systemd/system/pvesail-package-power.service".to_string(),
            vec![
                crate::power::POWER_SERVICE.to_string(),
                LEGACY_POWER_SERVICE.to_string(),
                crate::power::POWER_SERVICE_ONESHOT.to_string(),
                power_service_no_runtime,
            ],
        ),
        (
            "/etc/systemd/system/pvesail-package-power.timer".to_string(),
            vec![crate::power::POWER_TIMER.to_string(), power_timer_old],
        ),
        (
            "/etc/systemd/system/pvesail-overview-baseline-cache.service".to_string(),
            vec![
                crate::overview::BASELINE_SERVICE.to_string(),
                LEGACY_BASELINE_SERVICE.to_string(),
            ],
        ),
        (
            "/etc/systemd/system/pvesail-overview-baseline-cache.timer".to_string(),
            vec![
                crate::overview::BASELINE_TIMER.to_string(),
                LEGACY_BASELINE_TIMER.to_string(),
            ],
        ),
        (
            "/etc/systemd/system/pvesail-disk-smart-cache.service".to_string(),
            vec![
                crate::overview::DISK_SERVICE.to_string(),
                LEGACY_DISK_SERVICE.to_string(),
            ],
        ),
        (
            "/etc/systemd/system/pvesail-disk-smart-cache.timer".to_string(),
            vec![
                crate::overview::DISK_TIMER.to_string(),
                LEGACY_DISK_TIMER.to_string(),
            ],
        ),
        (
            "/usr/local/lib/pvesail/overview-baseline-cache.sh".to_string(),
            vec![crate::assets::OVERVIEW_BASELINE_SCRIPT.to_string()],
        ),
        (
            "/usr/local/lib/pvesail/disk-smart-cache.sh".to_string(),
            vec![crate::assets::DISK_SMART_CACHE_SCRIPT.to_string()],
        ),
    ]
}

fn owned_removal_file(path: &str, data: &[u8]) -> bool {
    if path == "/usr/local/lib/pvesail/disk-smart-cache.sh" {
        let hash = sha256_hex(data);
        if hash == "0b740fb2d16166b38775aa9a8fe6c94d83f086d25962c418969278a3ce13815b"
            || hash == "378d7427f2614adf6f16b71a5bed40664ff3844950f0e27dd17a46a1a592a7fc"
        {
            return true;
        }
    }
    for (p, accepted) in managed_removal_files() {
        if p == path {
            let text = String::from_utf8_lossy(data);
            return accepted.iter().any(|a| a == &text);
        }
    }
    false
}

fn read_removal_file(path: &str) -> Result<Option<Vec<u8>>, String> {
    let md = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("拒绝异常文件 {}", e)),
    };
    if md.file_type().is_symlink() || !md.is_file() {
        return Err(format!("拒绝异常文件 {}", path));
    }
    let resolved = fs::canonicalize(path).map_err(|e| format!("拒绝异常文件 {}", e))?;
    let original = PathBuf::from(path);
    let original_abs = if original.is_absolute() {
        original
    } else {
        std::env::current_dir().unwrap_or_default().join(original)
    };
    if resolved != original_abs && resolved.to_string_lossy() != path {
        return Err(format!("卸载路径含符号链接 {}", path));
    }
    fs::read(path).map(Some).map_err(|e| e.to_string())
}

fn unit_command(args: &[&str]) -> String {
    let mut all = vec!["systemctl"];
    all.extend_from_slice(args);
    command_output(all[0], &all[1..]).trim().to_string()
}

fn removal_unit_state(unit: &str) -> Result<(bool, bool), String> {
    let enabled_raw = unit_command(&["is-enabled", unit]);
    let enabled = match enabled_raw.as_str() {
        "enabled" | "enabled-runtime" => true,
        "disabled" | "static" | "masked" | "alias" | "indirect" | "generated" | "transient" | "not-found" => false,
        other => return Err(format!("无法安全判断 {} 启用状态：{}", unit, other)),
    };
    let active_raw = unit_command(&["is-active", unit]);
    let active = match active_raw.as_str() {
        "active" | "activating" | "reloading" => true,
        "inactive" | "failed" | "deactivating" | "unknown" | "not-found" => false,
        other => return Err(format!("无法判断 {} 运行状态：{}", unit, other)),
    };
    Ok((enabled, active))
}

#[derive(Clone, Debug)]
pub struct RemovalItem {
    pub path: String,
    pub kind: String,
    pub content: Vec<u8>,
    pub unit_name: String,
    pub enabled: bool,
    pub active: bool,
}

#[derive(Default, Clone, Debug)]
pub struct RemovalPlan {
    pub items: Vec<RemovalItem>,
    pub blocked: Vec<String>,
    pub restore_ui: Vec<String>,
}

impl RemovalPlan {
    pub fn blocked_reason(&self) -> String {
        self.blocked.join("；")
    }
}

fn marked_ui(path: &str) -> bool {
    let Ok(data) = fs::read(path) else { return false };
    let text = String::from_utf8_lossy(&data);
    text.contains("PVESAIL_BEGIN_")
        || text.contains("pvesail-ui-")
        || text.contains("pvesail-v")
}

fn check_removal_drop_ins(unit: &str) -> Result<(), String> {
    let out = run_combined("systemctl", &["show", "-p", "DropInPaths", "--value", unit])
        .map_err(|e| format!("{} 无法查询附加配置：{}", unit, e.trim()))?;
    let mut found: Vec<String> = out.split_whitespace().map(|s| s.to_string()).collect();
    let dir = format!("/etc/systemd/system/{}.d", unit);
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with(".conf") {
                let p = e.path().to_string_lossy().into_owned();
                if !found.iter().any(|f| f == &p) {
                    found.push(p);
                }
            }
        }
    }
    if !found.is_empty() {
        return Err(format!(
            "请先核对 {} 的附加配置：{}",
            unit,
            found.join(" ")
        ));
    }
    Ok(())
}

fn inspect_managed(plan: &mut RemovalPlan) {
    let mut entries: Vec<(String, Vec<String>)> = managed_removal_files();
    entries.push((
        "/usr/local/bin/pvesail".to_string(),
        Vec::new(),
    ));
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let known_paths: Vec<String> = entries.iter().map(|(p, _)| p.clone()).collect();
    for (path, _accepted) in &entries {
        let data = match read_removal_file(path) {
            Ok(Some(d)) => d,
            Ok(None) => {
                if path.starts_with("/etc/systemd/system/") {
                    let dir = format!("{}.d", path);
                    let mut drops: Vec<String> = Vec::new();
                    if let Ok(rd) = fs::read_dir(&dir) {
                        for e in rd.flatten() {
                            let name = e.file_name().to_string_lossy().into_owned();
                            if name.ends_with(".conf") {
                                drops.push(e.path().to_string_lossy().into_owned());
                            }
                        }
                    }
                    if !drops.is_empty() {
                        plan.blocked.push(format!(
                            "主文件缺失，保留附加配置 {}",
                            drops.join(" ")
                        ));
                    }
                }
                continue;
            }
            Err(e) => {
                plan.blocked.push(e);
                continue;
            }
        };
        if path != "/usr/local/bin/pvesail" && !owned_removal_file(path, &data) {
            plan.blocked.push(format!("自定义或未知版本文件 {}", path));
            continue;
        }
        let kind = if path == "/usr/local/bin/pvesail" {
            "binary"
        } else if path.starts_with("/etc/systemd/system/") {
            "unit"
        } else {
            "file"
        };
        let mut item = RemovalItem {
            path: path.clone(),
            kind: kind.to_string(),
            content: data,
            unit_name: String::new(),
            enabled: false,
            active: false,
        };
        if kind == "unit" {
            let unit = Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
            if let Err(e) = check_removal_drop_ins(&unit) {
                plan.blocked.push(e);
            }
            match removal_unit_state(&unit) {
                Ok((en, ac)) => {
                    item.enabled = en;
                    item.active = ac;
                    item.unit_name = unit;
                }
                Err(e) => plan.blocked.push(e),
            }
        }
        plan.items.push(item);
    }
    // Orphan drop-ins for managed units whose main file is missing (already checked above).
    let _ = known_paths;
    // Marked UI files
    for ui in UI_FILES {
        match read_removal_file(ui) {
            Ok(Some(_)) => {
                if marked_ui(ui) {
                    plan.restore_ui.push((*ui).to_string());
                }
            }
            Ok(None) => {}
            Err(e) => plan.blocked.push(e),
        }
    }
    // Sort units: timers before services, then path.
    plan.items.sort_by(|a, b| {
        let ta = a.unit_name.ends_with(".timer");
        let tb = b.unit_name.ends_with(".timer");
        if a.kind == "unit" && b.kind == "unit" && ta != tb {
            return if ta { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
        }
        a.path.cmp(&b.path)
    });
}

pub fn plan_uninstall() -> Result<RemovalPlan, String> {
    let lib = Path::new("/var/lib/pvesail");
    if let Ok(md) = fs::symlink_metadata(lib) {
        if md.file_type().is_symlink() || !md.is_dir() {
            return Err("工具数据目录异常 /var/lib/pvesail".to_string());
        }
    }
    if !Path::new("/usr/local/bin/pvesail").exists() {
        return Err("请直接运行已安装的 /usr/local/bin/pvesail 执行卸载".to_string());
    }
    let mut plan = RemovalPlan::default();
    inspect_managed(&mut plan);
    let state = crate::overview::read_overview_patch_state_full();
    if state.unknown {
        let msg = if state.reasons.is_empty() {
            "概要补丁有定制或损坏，保留页面文件。请先在 3 → 2 核对：".to_string()
        } else {
            format!(
                "概要补丁有定制或损坏，保留页面文件。请先在 3 → 2 核对：{}",
                state.reasons.join("，")
            )
        };
        plan.blocked.push(msg);
        plan.restore_ui.retain(|p| {
            !p.contains("Nodes.pm") && !p.contains("pvemanagerlib.js") && !p.contains("index.html.tpl")
        });
    }
    Ok(plan)
}

fn package_file_sum(md5sums: &str, target_path: &str) -> Option<String> {
    let rel = target_path.trim_start_matches('/');
    for line in md5sums.split('\n') {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() >= 2 {
            let path = fields[1].trim_start_matches('*').trim();
            if path == rel || path.trim_start_matches("./") == rel {
                return Some(fields[0].to_lowercase());
            }
        }
    }
    None
}

fn md5_file(path: &Path) -> String {
    let out = command_output("md5sum", &[&path.to_string_lossy()]);
    out.split_whitespace().next().unwrap_or("").to_lowercase()
}

fn stock_ui(target_path: &str) -> Result<Vec<u8>, String> {
    let pkg = if target_path.contains("proxmoxlib.js") {
        "proxmox-widget-toolkit"
    } else {
        "pve-manager"
    };
    let md5sums = run_combined("dpkg-query", &["--control-show", pkg, "md5sums"])
        .map_err(|e| format!("读取 {} 文件清单：{}", pkg, e.trim()))?;
    let expected = package_file_sum(&md5sums, target_path)
        .ok_or_else(|| format!("软件包清单中缺少 {}", target_path))?;
    let base = Path::new(target_path).file_name().unwrap().to_string_lossy().into_owned();
    // First look for a backup copy that matches the installed package checksum.
    if let Ok(rd) = fs::read_dir("/var/lib/pvesail/backups") {
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        dirs.reverse();
        for d in dirs {
            let candidate = d.join(&base);
            if candidate.is_file() && md5_file(&candidate) == expected {
                return fs::read(&candidate).map_err(|e| format!("还原校验失败：{}", e));
            }
        }
    }
    let version = command_output("dpkg-query", &["-W", "-f=${Version}", pkg]).trim().to_string();
    if version.is_empty() || version.contains("no packages found") {
        return Err(format!("无法确认 {} 已安装版本", pkg));
    }
    let tmp = std::env::temp_dir().join(format!(
        "pvesail-stock-{}-{}",
        std::process::id(),
        now_stamp_with_nanos()
    ));
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700));
    let res = (|| -> Result<Vec<u8>, String> {
        let pkg_spec = format!("{}={}", pkg, version);
        let ok = std::process::Command::new("timeout")
            .current_dir(&tmp)
            .args(["60", "apt-get", "download", &pkg_spec])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return Err(format!(
                "下载原版 {} 失败，检查软件源和网络后重试：apt-get download 失败",
                pkg
            ));
        }
        let mut debs: Vec<PathBuf> = fs::read_dir(&tmp)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "deb").unwrap_or(false))
            .collect();
        if debs.len() != 1 {
            return Err(format!("未找到唯一的 {} 安装包", pkg));
        }
        let deb = debs.remove(0);
        let orig = tmp.join("orig");
        fs::create_dir_all(&orig).map_err(|e| e.to_string())?;
        let _ = run_combined(
            "dpkg-deb",
            &["-x", &deb.to_string_lossy(), &orig.to_string_lossy()],
        )
        .map_err(|e| format!("解包原版 {} 失败：{}", pkg, e.trim()))?;
        let rel = target_path.trim_start_matches('/');
        let extracted = orig.join(rel);
        if !extracted.is_file() {
            return Err(format!("软件包清单中缺少 {}", target_path));
        }
        if md5_file(&extracted) != expected {
            return Err(format!("原版文件与当前安装版本校验不一致：{}", target_path));
        }
        fs::read(&extracted).map_err(|e| format!("还原校验失败：{}", e))
    })();
    let _ = fs::remove_dir_all(&tmp);
    res
}

fn archive_rel_path(restore_dir: &Path, path: &str) -> PathBuf {
    restore_dir.join("files").join(path.trim_start_matches('/'))
}

fn removal_file_unchanged(item: &RemovalItem) -> Result<(), String> {
    let data = read_removal_file(&item.path)?;
    match data {
        Some(d) if d == item.content => Ok(()),
        _ => Err(format!("预览后文件已变化：{}，请重试", item.path)),
    }
}

impl RemovalPlan {
    pub fn execute(&self) -> Result<String, String> {
        if !self.blocked.is_empty() {
            return Err(self.blocked_reason());
        }
        for item in &self.items {
            removal_file_unchanged(item)?;
            if item.kind == "unit" {
                check_removal_drop_ins(&item.unit_name)?;
                let (en, ac) = removal_unit_state(&item.unit_name)?;
                if en != item.enabled || ac != item.active {
                    return Err(format!("{} 状态已变化，请重试", item.unit_name));
                }
            }
        }
        // Resolve stock UI files before any destructive change.
        let mut stock_ui_data: Vec<(String, Vec<u8>)> = Vec::new();
        for ui in &self.restore_ui {
            let data = stock_ui(ui)?;
            stock_ui_data.push((ui.clone(), data));
        }
        let stamp = now_stamp_with_nanos();
        let restore_dir = PathBuf::from("/var/backups").join(format!("pvesail-removed-{}", stamp));
        fs::create_dir_all(restore_dir.join("files")).map_err(|e| e.to_string())?;
        fs::create_dir_all(restore_dir.join("state")).map_err(|e| e.to_string())?;
        let _ = fs::set_permissions(&restore_dir, fs::Permissions::from_mode(0o700));
        println!("卸载恢复目录（持久路径）：{}", restore_dir.to_string_lossy());
        let mut manifest = String::new();
        // Archive files and unit states.
        for item in &self.items {
            let dest = archive_rel_path(&restore_dir, &item.path);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let data = match read_removal_file(&item.path)? {
                Some(d) => d,
                None => item.content.clone(),
            };
            if data != item.content {
                return Err(format!("预览后文件已变化：{}，请重试", item.path));
            }
            fs::write(&dest, &data).map_err(|e| e.to_string())?;
            let readback = fs::read(&dest).map_err(|e| e.to_string())?;
            if readback != data {
                return Err(format!("备份校验失败：{}", dest.to_string_lossy()));
            }
            manifest.push_str(&format!("file\t{}\n", item.path));
            if item.kind == "unit" {
                manifest.push_str(&format!(
                    "{} enabled={} active={}\n",
                    item.unit_name, item.enabled, item.active
                ));
            }
        }
        // Stop and disable managed units first (timers before services).
        for item in &self.items {
            if item.kind != "unit" {
                continue;
            }
            let unit = &item.unit_name;
            if item.active {
                let _ = run_quiet("systemctl", &["stop", unit]);
                let st = unit_command(&["is-active", unit]);
                if st == "active" {
                    return Err(format!("未能停止 {}", unit));
                }
            }
            if item.enabled {
                let _ = run_quiet("systemctl", &["disable", unit]);
                let st = unit_command(&["is-enabled", unit]);
                if st == "enabled" || st == "enabled-runtime" {
                    return Err(format!("未能禁用 {}", unit));
                }
            }
        }
        let _ = run_quiet("systemctl", &["daemon-reload"]);
        // Remove managed files (binary last).
        for item in &self.items {
            if item.path == "/usr/local/bin/pvesail" {
                continue;
            }
            let dest = archive_rel_path(&restore_dir, &item.path);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let data = match read_removal_file(&item.path)? {
                Some(d) => d,
                None => item.content.clone(),
            };
            if data != item.content {
                return Err(format!("文件已变化：{}", item.path));
            }
            fs::write(&dest, &data).map_err(|e| e.to_string())?;
            if fs::remove_file(&item.path).is_err() {
                return Err(format!("移除失败：{}", item.path));
            }
            if fs::symlink_metadata(&item.path).is_ok() {
                return Err(format!("移除失败：{}", item.path));
            }
            manifest.push_str(&format!("removed\t{}\n", item.path));
        }
        // Restore stock UI files if marked.
        for (ui, data) in &stock_ui_data {
            crate::util::write_file_atomic(ui, data, 0o644)?;
            let check = fs::read(ui).map_err(|e| format!("还原校验失败：{}", e))?;
            if check != *data {
                return Err(format!("还原校验失败：{}", ui));
            }
            manifest.push_str(&format!("restored\t{}\n", ui));
        }
        if !self.restore_ui.is_empty() {
            let _ = crate::overview::restart_pve_web_services(&["pveproxy", "pvedaemon"]);
        }
        // Remove binary last.
        if let Some(bin) = self.items.iter().find(|i| i.kind == "binary") {
            let dest = archive_rel_path(&restore_dir, &bin.path);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&dest, &bin.content).map_err(|e| e.to_string())?;
            if fs::remove_file(&bin.path).is_err() {
                return Err(format!("移除失败：{}", bin.path));
            }
            manifest.push_str(&format!("removed\t{}\n", bin.path));
        }
        // Archive and move tool state directory.
        let state_src = Path::new("/var/lib/pvesail");
        if let Ok(md) = fs::symlink_metadata(state_src) {
            if md.file_type().is_symlink() || !md.is_dir() {
                return Err("原状态目录异常".to_string());
            }
            let state_dest = restore_dir.join("state");
            let rename_ok = fs::rename(state_src, &state_dest).is_ok();
            if !rename_ok {
                copy_dir(state_src, &state_dest)?;
                fs::remove_dir_all(state_src).map_err(|e| e.to_string())?;
            }
            manifest.push_str("state\t/var/lib/pvesail\n");
        }
        fs::write(restore_dir.join("manifest.txt"), manifest.as_bytes())
            .map_err(|e| e.to_string())?;
        Ok(restore_dir.to_string_lossy().into_owned())
    }
}

fn copy_dir(src: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for e in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let p = e.path();
        let md = fs::symlink_metadata(&p).map_err(|err| err.to_string())?;
        if md.file_type().is_symlink() {
            continue;
        }
        let d = dest.join(e.file_name());
        if md.is_dir() {
            copy_dir(&p, &d)?;
        } else if md.is_file() {
            fs::copy(&p, &d).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn uninstall(a: &mut App, preview: bool) -> Result<(), String> {
    require_root()?;
    require_pve9()?;
    let plan = plan_uninstall()?;
    let mut text = String::new();
    text.push_str("卸载计划：\n");
    for item in &plan.items {
        if item.kind == "unit" {
            text.push_str(&format!(
                "  {} (unit) enabled={} active={}\n",
                item.path, item.enabled, item.active
            ));
        } else {
            text.push_str(&format!("  {} ({})\n", item.path, item.kind));
        }
    }
    if !plan.restore_ui.is_empty() {
        text.push_str("将还原带 PVESail 标记的原版界面文件：\n");
        for p in &plan.restore_ui {
            text.push_str(&format!("  {}\n", p));
        }
    }
    let managed_keys: Vec<String> = managed_removal_files().into_iter().map(|(p, _)| p).collect();
    let leftover_patterns = [
        "/etc/modprobe.d/99-pvesail-whole-gpu.conf",
        "/etc/sysfs.d/99-pvesail-i915-sriov.conf",
        "/etc/udev/rules.d/99-pvesail-i915-vf-vfio.rules",
        "/etc/sysctl.d/99-pvesail-ipv6-slaac.conf",
        "/etc/modules-load.d/pvesail*.conf",
        "/var/lib/vz/snippets/pvesail-amd-gpu-reset-*.sh",
        "/var/log/pvesail-amd-gpu-reset-*.log",
        "/etc/apt/sources.list.d/proxmox.sources",
        "/etc/apt/sources.list.d/ceph.sources",
        "/usr/local/lib/pvesail/*",
        "/etc/systemd/system/pvesail*",
        "/usr/local/pvesail",
        "/usr/local/pvesail-previous-*",
        "/usr/local/pvesail-legacy-*",
    ];
    let mut leftovers: Vec<String> = Vec::new();
    for pat in leftover_patterns {
        // Expand simple single-star glob patterns with both prefix and suffix checks.
        if let Some((dir_part, name_pat)) = pat.rsplit_once('/') {
            if name_pat.contains('*') {
                let dir = if dir_part.is_empty() { Path::new("/") } else { Path::new(dir_part) };
                let (before_star, after_star) = name_pat.split_once('*').unwrap_or((name_pat, ""));
                if let Ok(rd) = fs::read_dir(dir) {
                    for e in rd.flatten() {
                        let name = e.file_name().to_string_lossy().into_owned();
                        if name.starts_with(before_star)
                            && name.ends_with(after_star)
                            && name.len() >= before_star.len() + after_star.len()
                        {
                            let full = e.path().to_string_lossy().into_owned();
                            if !managed_keys.iter().any(|k| k == &full) {
                                leftovers.push(full);
                            }
                        }
                    }
                }
                continue;
            }
        }
        if Path::new(pat).exists() && !managed_keys.iter().any(|k| k == pat) {
            leftovers.push(pat.to_string());
        }
    }
    leftovers.sort();
    leftovers.dedup();
    for p in &leftovers {
        text.push_str(&format!("  {} 保留，请核对\n", p));
    }
    if let Ok(pt_state) = crate::state::load_passthrough_state(crate::state::PASSTHROUGH_STATE_PATH) {
        let mut active_pt = Vec::new();
        if pt_state.whole_gpu.is_some() {
            active_pt.push("Intel 整卡 VFIO 配置");
        }
        if pt_state.mode == "sriov" {
            active_pt.push("Intel i915 SR-IOV 配置");
        }
        if !pt_state.synology.is_empty() {
            active_pt.push("群晖托管 USB 引导段");
        }
        if !active_pt.is_empty() {
            text.push_str(&format!(
                "警告：检测到仍处于活跃状态的直通托管项（{}）。卸载将归档移走 /var/lib/pvesail，建议先在直通菜单中显式撤销后再卸载。\n",
                active_pt.join("、")
            ));
        }
    }
    if !plan.restore_ui.is_empty() {
        text.push_str("将校验本地备份，必要时下载同版本原包。上述页面的其他定制仅保留在备份中。将重启 pvedaemon 和 pveproxy，管理连接可能短暂中断。\n");
    }
    if preview {
        a.show_text("卸载预览", &text);
    } else {
        println!("{}", text);
    }
    if !plan.blocked.is_empty() {
        return Err(plan.blocked_reason());
    }
    if preview {
        return Ok(());
    }
    if crate::overview::running_under_pve_web_shell() {
        return Err("请通过 SSH 或本机控制台执行卸载，避免网页终端中断".to_string());
    }
    let confirm = a.prompt("输入 UNINSTALL 确认，其他输入取消");
    if confirm.trim() != "UNINSTALL" {
        println!("已取消卸载");
        return Ok(());
    }
    write_state_event("uninstall", "started");
    let restore_dir = plan.execute()?;
    let lib_dir = Path::new("/usr/local/lib/pvesail");
    if lib_dir.is_dir() {
        if let Ok(rd) = fs::read_dir(lib_dir) {
            if rd.flatten().next().is_none() {
                let _ = fs::remove_dir(lib_dir);
            }
        }
    }
    println!(
        "PVESail 已卸载。恢复目录：{}，清单 manifest.txt，原文件 files/，历史数据（如有）state/。",
        restore_dir
    );
    Err(ERR_UNINSTALLED.to_string())
}
