//! CPU status, governor/EPP presets, P-State, frequency limits and persistence.

use std::fs;
use std::path::Path;

use regex::Regex;

use crate::app::{App, ERR_CANCELLED};
use crate::state::CpuStartupSettings;
use crate::util::{
    backup_files, capture_file_snapshots, command_output, read_trim, restore_file_snapshots,
    run_live, write_file_atomic, write_state_event,
};

const CPU_SETTINGS_PATH: &str = "/var/lib/pvesail/cpu-settings.json";
const CPU_SERVICE_PATH: &str = "/etc/systemd/system/pvesail-cpu-settings.service";
const CPU_SERVICE_UNIT: &str = "# Managed by PVESail: CPU startup settings v1\n[Unit]\nDescription=Apply PVESail CPU governor and EPP\nAfter=systemd-modules-load.service systemd-sysctl.service\nConditionPathExists=/var/lib/pvesail/cpu-settings.json\n\n[Service]\nType=oneshot\nExecStart=/usr/local/bin/pvesail --apply-cpu-settings\nTimeoutStartSec=20\n\n[Install]\nWantedBy=multi-user.target\n";

pub fn cpu_policy_dirs() -> Vec<String> {
    let mut dirs = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/devices/system/cpu/cpufreq") {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("policy") {
                dirs.push(e.path().to_string_lossy().into_owned());
            }
        }
    }
    dirs.sort();
    dirs
}

pub fn cpu_model() -> String {
    let text = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    for line in text.split('\n') {
        for key in ["model name", "Hardware"] {
            if let Some(rest) = line.strip_prefix(key) {
                if let Some((_, v)) = rest.split_once(':') {
                    let v = v.trim();
                    if !v.is_empty() {
                        return v.to_string();
                    }
                }
            }
        }
    }
    for path in ["/proc/device-tree/model", "/sys/firmware/devicetree/base/model"] {
        if let Ok(data) = fs::read(path) {
            let model = String::from_utf8_lossy(&data)
                .trim_matches('\0')
                .trim()
                .to_string();
            if !model.is_empty() {
                return model;
            }
        }
    }
    for line in command_output("lscpu", &[]).split('\n') {
        if let Some(v) = line.trim().strip_prefix("Model name:") {
            let v = v.trim();
            if !v.is_empty() {
                return v.to_string();
            }
        }
    }
    String::new()
}

pub fn detect_cpu_vendor_from_text(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.contains("genuineintel") || lower.contains("intel(r)") || lower.contains("intel") {
        "Intel".to_string()
    } else if lower.contains("authenticamd") || lower.contains("amd") {
        "AMD".to_string()
    } else if lower.contains("cpu implementer")
        || lower.contains("aarch64")
        || lower.contains("armv8")
        || lower.contains("armv9")
    {
        "ARM".to_string()
    } else {
        "unknown".to_string()
    }
}

pub fn cpu_vendor() -> String {
    let text = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    detect_cpu_vendor_from_text(&text)
}

pub fn format_khz(khz_str: &str) -> String {
    let khz: u64 = khz_str.trim().parse().unwrap_or(0);
    if khz >= 1_000_000 {
        format!("{:.2} GHz", khz as f64 / 1_000_000.0)
    } else if khz >= 1000 {
        format!("{:.2} MHz", khz as f64 / 1000.0)
    } else {
        format!("{} KHz", khz)
    }
}

pub fn available_governors() -> Vec<String> {
    let dirs = cpu_policy_dirs();
    if let Some(dir) = dirs.first() {
        let mut list: Vec<String> = read_trim(&format!("{}/scaling_available_governors", dir))
            .split_whitespace()
            .map(|s| s.to_string())
            .collect();
        list.sort();
        list.dedup();
        return list;
    }
    Vec::new()
}

pub fn available_epp_preferences() -> Vec<String> {
    let dirs = cpu_policy_dirs();
    if let Some(dir) = dirs.first() {
        let mut list: Vec<String> =
            read_trim(&format!("{}/energy_performance_available_preferences", dir))
                .split_whitespace()
                .map(|s| s.to_string())
                .collect();
        list.sort();
        list.dedup();
        return list;
    }
    Vec::new()
}

pub fn append_package_power_status(out: &mut String) {
    match crate::power::sample_package_power() {
        Ok((w, source)) => {
            out.push_str(&format!("CPU 封装功耗：{:.2} W\n", w));
            out.push_str(&format!("采集来源：{}\n", source));
            out.push_str("采集状态：ok\n");
        }
        Err(_) => out.push_str("CPU 封装功耗：不可用\n"),
    }
}

pub fn cpu_status() -> String {
    let mut out = String::new();
    out.push_str(&format!("Architecture: {}\n", crate::util::host_arch()));
    let model = cpu_model();
    out.push_str(&format!(
        "CPU model: {}\n",
        if model.is_empty() { "unknown" } else { &model }
    ));
    let vendor = cpu_vendor();
    out.push_str(&format!(
        "CPU vendor: {}\n",
        if vendor.is_empty() { "unknown" } else { &vendor }
    ));
    let logical = command_output("nproc", &["--all"]).trim().to_string();
    out.push_str(&format!("Logical CPUs: {}\n", logical));
    let dirs = cpu_policy_dirs();
    out.push_str(&format!("cpufreq policies: {}\n", dirs.len()));
    if let Some(dir) = dirs.first() {
        out.push_str(&format!(
            "Driver: {}\n",
            read_trim(&format!("{}/scaling_driver", dir))
        ));
        out.push_str(&format!(
            "Current governor: {}\n",
            read_trim(&format!("{}/scaling_governor", dir))
        ));
        out.push_str(&format!(
            "Policy min freq: {}\n",
            format_khz(&read_trim(&format!("{}/scaling_min_freq", dir)))
        ));
        out.push_str(&format!(
            "Policy max freq: {}\n",
            format_khz(&read_trim(&format!("{}/scaling_max_freq", dir)))
        ));
    }
    out.push_str(&format!(
        "Available governors: {}\n",
        available_governors().join(", ")
    ));
    out.push_str(&format!(
        "Available EPP preferences: {}\n",
        available_epp_preferences().join(", ")
    ));
    if let Some(dir) = dirs.first() {
        let epp = read_trim(&format!("{}/energy_performance_preference", dir));
        if !epp.is_empty() {
            out.push_str(&format!("EPP: {}\n", epp));
        }
    }
    if vendor == "Intel" {
        out.push_str(&format!(
            "Intel P-State status: {}\n",
            read_trim("/sys/devices/system/cpu/intel_pstate/status")
        ));
        out.push_str(&format!(
            "Intel turbo disabled: {}\n",
            read_trim("/sys/devices/system/cpu/intel_pstate/no_turbo")
        ));
    }
    if vendor == "AMD" {
        out.push_str(&format!(
            "AMD P-State status: {}\n",
            read_trim("/sys/devices/system/cpu/amd_pstate/status")
        ));
    }
    append_package_power_status(&mut out);
    out.push_str(&crate::diagnostics::power_health());
    out.push('\n');
    out.push_str(&crate::diagnostics::cpu_startup_report());
    out
}

fn read_available(path: &str) -> Result<Vec<String>, String> {
    let s = fs::read_to_string(path).map_err(|e| e.to_string())?;
    Ok(s.split_whitespace().map(|x| x.to_string()).collect())
}

/// Apply governor/EPP settings to every cpufreq policy with pre-check,
/// read-back verification and rollback on failure.
pub fn apply_cpusettings_at(dirs: &[String], settings: &CpuStartupSettings) -> Result<(), String> {
    if dirs.is_empty() {
        return Err("没有 CPU policy".to_string());
    }
    let mut olds: Vec<(String, String, String)> = Vec::new();
    // Pre-check
    for dir in dirs {
        let gov_path = format!("{}/scaling_governor", dir);
        let epp_path = format!("{}/energy_performance_preference", dir);
        let gov_avail_path = format!("{}/scaling_available_governors", dir);
        let epp_avail_path = format!("{}/energy_performance_available_preferences", dir);
        if let Ok(avail) = read_available(&gov_avail_path) {
            if !avail.iter().any(|g| g == &settings.governor) {
                return Err(format!("{} 不支持 {}", dir, settings.governor));
            }
        }
        let old_gov = fs::read_to_string(&gov_path)
            .map_err(|e| format!("CPU 预检 {}：{}", gov_path, e))?
            .trim()
            .to_string();
        let old_epp = fs::read_to_string(&epp_path)
            .unwrap_or_default()
            .trim()
            .to_string();
        if !settings.epp.is_empty() {
            if let Ok(avail) = read_available(&epp_avail_path) {
                if !avail.iter().any(|e| e == &settings.epp) {
                    return Err(format!("{} 不支持 {}", dir, settings.epp));
                }
            }
        }
        olds.push((gov_path, old_gov, old_epp));
    }

    let restore = |olds: &[(String, String, String)]| -> Result<(), String> {
        let mut first_err = None;
        for (gov_path, old_gov, old_epp) in olds {
            if !old_gov.is_empty() {
                let dir = Path::new(gov_path).parent().unwrap_or(Path::new(""));
                let epp_path = dir.join("energy_performance_preference");
                if !old_epp.is_empty() {
                    if let Err(e) = fs::write(&epp_path, format!("{}\n", old_epp)) {
                        first_err.get_or_insert(format!("恢复 {}：{}", epp_path.to_string_lossy(), e));
                    }
                }
                if let Err(e) = fs::write(gov_path, format!("{}\n", old_gov)) {
                    first_err.get_or_insert(format!("恢复 {}：{}", gov_path, e));
                }
            }
        }
        if let Some(e) = first_err {
            Err(e)
        } else {
            Ok(())
        }
    };

    let mut changed: Vec<(String, String, String)> = Vec::new();
    let mut result: Result<(), String> = Ok(());
    for (dir, (gov_path, old_gov, old_epp)) in dirs.iter().zip(olds.iter()) {
        let epp_path = format!("{}/energy_performance_preference", dir);
        let mut touched = false;
        if settings.governor != *old_gov {
            touched = true;
            if let Err(e) = fs::write(gov_path, format!("{}\n", settings.governor)) {
                changed.push((gov_path.clone(), old_gov.clone(), old_epp.clone()));
                result = Err(e.to_string());
                break;
            }
            let back = fs::read_to_string(gov_path).unwrap_or_default();
            if back.trim() != settings.governor {
                changed.push((gov_path.clone(), old_gov.clone(), old_epp.clone()));
                result = Err(format!("CPU 写入读回不匹配：{}", gov_path));
                break;
            }
        }
        if !settings.epp.is_empty() && settings.epp != *old_epp {
            touched = true;
            if let Err(e) = fs::write(&epp_path, format!("{}\n", settings.epp)) {
                changed.push((gov_path.clone(), old_gov.clone(), old_epp.clone()));
                result = Err(e.to_string());
                break;
            }
            let back = fs::read_to_string(&epp_path).unwrap_or_default();
            if back.trim() != settings.epp {
                changed.push((gov_path.clone(), old_gov.clone(), old_epp.clone()));
                result = Err(format!("CPU 写入读回不匹配：{}", epp_path));
                break;
            }
        }
        if touched {
            changed.push((gov_path.clone(), old_gov.clone(), old_epp.clone()));
        }
    }
    if let Err(e) = result {
        return match restore(&changed) {
            Ok(()) => Err(format!("{}；CPU 原设置已恢复", e)),
            Err(re) => Err(format!("{}；CPU 回滚未完成，请核对当前模式：{}", e, re)),
        };
    }
    Ok(())
}

pub fn apply_cpu_startup_settings_at(path: &str, dirs: &[String]) -> Result<(), String> {
    let settings = match crate::state::load_cpu_startup_settings(path)? {
        Some(s) => s,
        None => return Ok(()),
    };
    validate_settings(&settings)?;
    apply_cpusettings_at(dirs, &settings)
}

pub fn validate_settings(s: &CpuStartupSettings) -> Result<(), String> {
    let re = Regex::new(r"^[a-z][a-z0-9_-]{0,63}$").unwrap();
    if s.version != 1 || !re.is_match(&s.governor) {
        return Err("CPU 开机配置版本或参数无效".to_string());
    }
    if !s.epp.is_empty() && !re.is_match(&s.epp) {
        return Err("CPU 开机配置版本或参数无效".to_string());
    }
    Ok(())
}

pub fn current_cpu_startup_settings(dirs: &[String]) -> Result<CpuStartupSettings, String> {
    if dirs.is_empty() {
        return Err("未检测到 CPU policy".to_string());
    }
    let mut gov: Option<String> = None;
    let mut epp: Option<String> = None;
    for dir in dirs {
        let g = read_trim(&format!("{}/scaling_governor", dir));
        let e = read_trim(&format!("{}/energy_performance_preference", dir));
        if let Some(prev) = &gov {
            if *prev != g {
                return Err("CPU policy 的 governor/EPP 不一致，请先选择统一模式".to_string());
            }
        } else {
            gov = Some(g);
        }
        if let Some(prev) = &epp {
            if *prev != e {
                return Err("CPU policy 的 governor/EPP 不一致，请先选择统一模式".to_string());
            }
        } else {
            epp = Some(e);
        }
    }
    let settings = CpuStartupSettings {
        version: 1,
        governor: gov.unwrap_or_default(),
        epp: epp.unwrap_or_default(),
    };
    validate_settings(&settings)?;
    Ok(settings)
}

/// Save (Some) or revoke (None) the CPU startup service. Returns backup dir.
pub fn set_cpu_startup_at(
    settings_path: &str,
    service_path: &str,
    backup_root: &str,
    settings: Option<&CpuStartupSettings>,
) -> Result<String, String> {
    if Path::new(service_path).exists() {
        let cur = fs::read_to_string(service_path).unwrap_or_default();
        if !cur.is_empty() && cur != CPU_SERVICE_UNIT {
            return Err("CPU 开机服务已由外部修改，拒绝覆盖或删除".to_string());
        }
    }
    if let Ok(md) = fs::symlink_metadata(settings_path) {
        if md.file_type().is_symlink() || !md.is_file() {
            return Err(format!("拒绝非普通配置文件：{}", settings_path));
        }
    }
    let enabled_out = command_output("systemctl", &["is-enabled", "pvesail-cpu-settings.service"]);
    let enabled_state = enabled_out.trim().to_string();
    if !enabled_state.is_empty()
        && enabled_state != "enabled"
        && enabled_state != "disabled"
        && enabled_state != "not-found"
    {
        return Err(format!(
            "无法确认 CPU 开机服务状态：{}：{}",
            enabled_state, enabled_state
        ));
    }
    let files = vec![settings_path.to_string(), service_path.to_string()];
    let snapshots = capture_file_snapshots(&files)?;
    let dir = Path::new(backup_root).join(format!(
        "{}-cpu-startup",
        crate::util::now_stamp_with_nanos()
    ));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let manifest = serde_json::json!({"Version": 1, "Reason": "cpu-startup", "Snapshots": snapshots});
    let mut mdata = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    mdata.push(b'\n');
    write_file_atomic(&dir.join("snapshot.json").to_string_lossy(), &mdata, 0o644)?;
    let backup = dir.to_string_lossy().into_owned();

    let rollback = |prev_enabled: bool| {
        let _ = restore_file_snapshots(&snapshots);
        let _ = run_live("systemctl", &["daemon-reload"], &[]);
        if prev_enabled {
            let _ = run_live("systemctl", &["enable", "pvesail-cpu-settings.service"], &[]);
        } else {
            let _ = run_live("systemctl", &["disable", "pvesail-cpu-settings.service"], &[]);
        }
    };

    match settings {
        Some(s) => {
            validate_settings(s)?;
            let mut data = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
            data.push(b'\n');
            if let Err(e) = write_file_atomic(settings_path, &data, 0o644) {
                rollback(enabled_state == "enabled");
                return Err(e);
            }
            if let Err(e) = write_file_atomic(service_path, CPU_SERVICE_UNIT.as_bytes(), 0o644) {
                rollback(enabled_state == "enabled");
                return Err(e);
            }
            if let Err(e) = run_live("systemctl", &["daemon-reload"], &[]) {
                rollback(enabled_state == "enabled");
                return Err(e);
            }
            if let Err(e) = run_live(
                "systemctl",
                &["enable", "pvesail-cpu-settings.service"],
                &[],
            ) {
                rollback(enabled_state == "enabled");
                return Err(e);
            }
            let st = command_output("systemctl", &["is-enabled", "pvesail-cpu-settings.service"]);
            if st.trim() != "enabled" {
                rollback(enabled_state == "enabled");
                return Err("CPU 开机服务启用校验失败".to_string());
            }
        }
        None => {
            let _ = fs::remove_file(settings_path);
            let _ = fs::remove_file(service_path);
            if let Err(e) = run_live("systemctl", &["daemon-reload"], &[]) {
                rollback(enabled_state == "enabled");
                return Err(e);
            }
            if let Err(e) = run_live(
                "systemctl",
                &["disable", "pvesail-cpu-settings.service"],
                &[],
            ) {
                rollback(enabled_state == "enabled");
                return Err(e);
            }
            let st = command_output("systemctl", &["is-enabled", "pvesail-cpu-settings.service"]);
            if st.trim() == "enabled" {
                rollback(enabled_state == "enabled");
                return Err("CPU 开机服务撤销校验失败".to_string());
            }
        }
    }
    Ok(backup)
}

pub fn apply_governor(gov: &str) -> Result<(), String> {
    let avail = available_governors();
    if !avail.iter().any(|g| g == gov) {
        return Err(format!("governor not available: {}", gov));
    }
    let dirs = cpu_policy_dirs();
    let settings = CpuStartupSettings {
        version: 1,
        governor: gov.to_string(),
        epp: String::new(),
    };
    apply_cpusettings_at(&dirs, &settings)
}

pub fn pick_recommended_governor() -> Result<String, String> {
    let avail = available_governors();
    for cand in ["schedutil", "ondemand", "performance"] {
        if avail.iter().any(|g| g == cand) {
            return Ok(cand.to_string());
        }
    }
    Err("governor unavailable".to_string())
}

impl App {
    pub fn set_governor(&mut self, gov: &str) -> Result<(), String> {
        if !self.confirm(&format!("将 CPU governor 切换为 {}。继续？", gov)) {
            return Err(ERR_CANCELLED.to_string());
        }
        apply_governor(gov)?;
        write_state_event("cpu-governor", gov);
        self.message(&format!(
            "CPU governor 已切换为：{}（当前运行时设置）。如需重启保持，请进入 CPU 菜单 p 保存开机应用。",
            gov
        ));
        Ok(())
    }

    pub fn set_governor_auto(&mut self) -> Result<(), String> {
        let gov = pick_recommended_governor()?;
        self.set_governor(&gov)
    }

    pub fn set_cpu_preset(&mut self, name: &str, gov: &str, epp: &str) -> Result<(), String> {
        let avail_gov = available_governors();
        let avail_epp = available_epp_preferences();
        if !epp.is_empty() && !avail_epp.iter().any(|e| e == epp) {
            return Err("EPP preference unavailable".to_string());
        }
        let msg = format!(
            "将切换为：{}\n\n将设置 governor：{}\n将设置 EPP：{}\n\n当前可用 governor：{}\n当前可用 EPP：{}\n\n继续？",
            name,
            gov,
            epp,
            avail_gov.join(", "),
            avail_epp.join(", ")
        );
        if !self.confirm(&msg) {
            return Err(ERR_CANCELLED.to_string());
        }
        let dirs = cpu_policy_dirs();
        let settings = CpuStartupSettings {
            version: 1,
            governor: gov.to_string(),
            epp: epp.to_string(),
        };
        apply_cpusettings_at(&dirs, &settings)?;
        write_state_event(
            "cpu-mode-preset",
            &format!("{},governor={},epp={}", name, gov, epp),
        );
        self.message(&format!(
            "CPU 模式已切换为：{}（当前运行时设置）。如需重启保持，请进入 CPU 菜单 p 保存开机应用。",
            name
        ));
        Ok(())
    }

    pub fn set_pstate(&mut self, mode: &str) -> Result<(), String> {
        if !self.confirm(&format!(
            "将设置 AMD P-State 模式为 {}，写入启动参数并尝试实时切换。完整生效通常需要重启。继续？",
            mode
        )) {
            return Err(ERR_CANCELLED.to_string());
        }
        let mut files = Vec::new();
        if Path::new("/etc/default/grub").exists() {
            files.push("/etc/default/grub".to_string());
        }
        if Path::new("/etc/kernel/cmdline").exists() {
            files.push("/etc/kernel/cmdline".to_string());
        }
        if let Err(e) = backup_files("cpu-pstate", &files) {
            return Err(format!("备份启动配置失败：{}", e));
        }
        let snapshots = capture_file_snapshots(&files)?;
        let arg = format!("amd_pstate={}", mode);
        let res = (|| -> Result<(), String> {
            if Path::new("/etc/default/grub").exists() {
                let text = fs::read_to_string("/etc/default/grub").map_err(|e| e.to_string())?;
                let re = Regex::new(r#"(?m)^GRUB_CMDLINE_LINUX_DEFAULT="([^"]*)""#).unwrap();
                let new_text = if re.is_match(&text) {
                    re.replace_all(&text, |caps: &regex::Captures| {
                        let parts: Vec<&str> = caps[1]
                            .split_whitespace()
                            .filter(|w| !w.starts_with("amd_pstate="))
                            .collect();
                        let mut parts = parts;
                        parts.push(&arg);
                        format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{}\"", parts.join(" "))
                    })
                    .into_owned()
                } else {
                    format!(
                        "{}\nGRUB_CMDLINE_LINUX_DEFAULT=\"{}\"\n",
                        text.trim_end_matches('\n'),
                        arg
                    )
                };
                fs::write("/etc/default/grub", new_text).map_err(|e| e.to_string())?;
            }
            if Path::new("/etc/kernel/cmdline").exists() {
                let text = fs::read_to_string("/etc/kernel/cmdline").map_err(|e| e.to_string())?;
                let mut parts: Vec<&str> = text
                    .split_whitespace()
                    .filter(|w| !w.starts_with("amd_pstate="))
                    .collect();
                parts.push(&arg);
                fs::write("/etc/kernel/cmdline", format!("{}\n", parts.join(" ")))
                    .map_err(|e| e.to_string())?;
            }
            crate::kernel::refresh_configured_bootloaders()?;
            // Try live switch only when amd_pstate sysfs interface is already exposed.
            let sysfs = Path::new("/sys/devices/system/cpu/amd_pstate/status");
            if sysfs.exists() {
                if let Err(e) = fs::write(sysfs, format!("{}\n", mode)) {
                    println!("提示：启动参数已写入并刷新，当前运行内核实时切换未生效（{}），请重启后生效。", e);
                }
            } else {
                println!("提示：当前内核尚未加载 amd_pstate，已写入启动参数并刷新引导，重启后生效。");
            }
            Ok(())
        })();
        if let Err(e) = res {
            let _ = restore_file_snapshots(&snapshots);
            let _ = crate::kernel::refresh_configured_bootloaders();
            return Err(e);
        }
        write_state_event("cpu-pstate", &format!("mode:{}", mode));
        self.message(&format!(
            "P-State 已设置为 {}。完整生效通常需要重启。",
            mode
        ));
        Ok(())
    }

    pub fn set_frequency_limit(&mut self) -> Result<(), String> {
        let min_s = self.prompt("请输入最小频率 MHz，直接回车表示不修改");
        let max_s = self.prompt("请输入最大频率 MHz，直接回车表示不修改");
        let min_khz: Option<u64> = if min_s.trim().is_empty() {
            None
        } else {
            let v: i64 = min_s
                .trim()
                .parse()
                .map_err(|_| "最小频率必须是整数 MHz".to_string())?;
            if v <= 0 {
                return Err("最小频率必须是整数 MHz".to_string());
            }
            Some(v as u64 * 1000)
        };
        let max_khz: Option<u64> = if max_s.trim().is_empty() {
            None
        } else {
            let v: i64 = max_s
                .trim()
                .parse()
                .map_err(|_| "最大频率必须是整数 MHz".to_string())?;
            if v <= 0 {
                return Err("最大频率必须是整数 MHz".to_string());
            }
            Some(v as u64 * 1000)
        };
        if let (Some(mn), Some(mx)) = (min_khz, max_khz) {
            if mn > mx {
                return Err("最小频率不能高于最大频率".to_string());
            }
        }
        if min_khz.is_none() && max_khz.is_none() {
            return Ok(());
        }
        if !self.confirm("将设置 CPU 频率限制。继续？") {
            return Err(ERR_CANCELLED.to_string());
        }
        let dirs = cpu_policy_dirs();
        write_frequency_limits(&dirs, min_khz, max_khz)?;
        self.message("CPU 频率限制已设置。");
        Ok(())
    }

    pub fn cpu_startup_menu(&mut self, save: bool) -> Result<(), String> {
        let dirs = cpu_policy_dirs();
        if !save {
            if !self.confirm("撤销 PVESail 的 CPU 开机应用配置，当前运行模式保持不变。") {
                return Err(ERR_CANCELLED.to_string());
            }
            let backup = set_cpu_startup_at(
                CPU_SETTINGS_PATH,
                CPU_SERVICE_PATH,
                "/var/lib/pvesail/backups",
                None,
            )?;
            write_state_event("cpu-startup", &format!("enabled=false,backup={}", backup));
            return Ok(());
        }
        let settings = current_cpu_startup_settings(&dirs)?;
        let epp_display = if settings.epp.is_empty() {
            "不修改".to_string()
        } else {
            settings.epp.clone()
        };
        let msg = format!(
            "开机时应用当前 governor={}、EPP={}。将创建自有 systemd 服务并备份；内核不支持时停止且恢复运行值。其他电源管理服务可能覆盖设置。\n继续？",
            settings.governor, epp_display
        );
        if !self.confirm(&msg) {
            return Err(ERR_CANCELLED.to_string());
        }
        let settings2 = current_cpu_startup_settings(&dirs)?;
        if settings2.governor != settings.governor || settings2.epp != settings.epp {
            return Err("CPU 模式在确认期间已改变，请重新核对".to_string());
        }
        let backup = match set_cpu_startup_at(
            CPU_SETTINGS_PATH,
            CPU_SERVICE_PATH,
            "/var/lib/pvesail/backups",
            Some(&settings),
        ) {
            Ok(b) => b,
            Err(e) => {
                return Err(format!("CPU 开机配置失败（备份 {}）：{}", "未创建", e));
            }
        };
        write_state_event("cpu-startup", &format!("enabled=true,backup={}", backup));
        self.message(&format!(
            "CPU 开机配置已更新。备份：{}\n下次重启后请查看 CPU 状态和 systemctl status {}。",
            backup, CPU_SERVICE_PATH
        ));
        Ok(())
    }

    pub fn governor_menu(&mut self) -> Result<(), String> {
        loop {
            let governors = available_governors();
            self.header("手动选择 governor", "当前内核实际暴露的 CPU governor");
            for (i, g) in governors.iter().enumerate() {
                self.item(&(i + 1).to_string(), g, "写入所有 cpufreq policy");
            }
            self.item("a", "自动选择推荐 governor", "优先 schedutil，其次 ondemand");
            self.item("0", "返回", "回到 CPU 菜单");
            let choice = self.prompt("请选择");
            let choice = choice.trim().to_lowercase();
            if choice.is_empty() || choice == "0" {
                return Ok(());
            }
            if choice == "a" {
                self.set_governor_auto()?;
                return Ok(());
            }
            if let Ok(idx) = choice.parse::<usize>() {
                if idx >= 1 && idx <= governors.len() {
                    self.set_governor(&governors[idx - 1])?;
                    return Ok(());
                }
            }
            self.message(&format!("未知选项：{}", choice));
        }
    }

    pub fn cpu_pstate_menu(&mut self) -> Result<(), String> {
        if crate::util::host_arch() != "amd64" || cpu_vendor() != "AMD" {
            return Err("AMD P-State 模式仅适用于 x86（amd64）AMD CPU；当前平台请使用 CPU 工作模式菜单调整 governor/频率".to_string());
        }
        loop {
            self.header("CPU 电源管理 P-State", "Passive / Guided / Active");
            self.item("1", "AMD 解锁多工作模式（推荐 Guided）", "amd_pstate=guided");
            self.item("2", "切换 Passive 消极模式", "amd_pstate=passive");
            self.item("3", "切换 Guided 模式", "amd_pstate=guided");
            self.item("4", "切换 Active/EPP 模式", "amd_pstate=active");
            self.item("0", "返回", "回到主菜单");
            let choice = self.prompt("请选择");
            match choice.trim() {
                "" | "0" => return Ok(()),
                "1" | "3" => {
                    self.set_pstate("guided")?;
                    return Ok(());
                }
                "2" => {
                    self.set_pstate("passive")?;
                    return Ok(());
                }
                "4" => {
                    self.set_pstate("active")?;
                    return Ok(());
                }
                other => self.message(&format!("未知选项：{}", other)),
            }
        }
    }

    pub fn cpu_menu(&mut self) -> Result<(), String> {
        let vendor = cpu_vendor();
        loop {
            match vendor.as_str() {
                "AMD" => self.header("AMD CPU 与功耗", "P-State、EPP/Governor 和频率限制"),
                "Intel" => self.header("Intel CPU 与功耗", "EPP、Governor 和频率限制"),
                "ARM" => self.header("ARM CPU 与功耗", "Governor、频率和功耗状态"),
                _ => self.header("CPU 与功耗", "Governor、频率和功耗状态"),
            }
            self.item("1", "查看 CPU 状态", "型号、驱动、governor、EPP/P-State、频率与封装功耗");
            if vendor == "AMD" {
                self.item("2", "AMD 高性能", "governor performance + EPP performance");
                self.item("3", "AMD 均衡性能", "governor powersave + EPP balance_performance");
                self.item("4", "AMD 均衡省电", "governor powersave + EPP balance_power");
                self.item("5", "AMD 低功耗", "governor powersave + EPP power");
                self.item("6", "手动选择 governor", "按当前内核实际暴露项切换");
                self.item("7", "设置 CPU 主频限制", "设置 scaling_min_freq / scaling_max_freq");
                self.item("8", "AMD P-State 模式", "Passive / Guided / Active");
            } else if vendor == "Intel" {
                self.item("2", "Intel 高性能", "governor performance + EPP performance");
                self.item("3", "Intel 均衡性能", "governor powersave + EPP balance_performance");
                self.item("4", "Intel 均衡省电", "governor powersave + EPP balance_power");
                self.item("5", "Intel 低功耗", "governor powersave + EPP power");
                self.item("6", "手动选择 governor", "按当前内核实际暴露项切换");
                self.item("7", "设置 CPU 主频限制", "设置 scaling_min_freq / scaling_max_freq");
            } else if vendor == "ARM" {
                self.item("2", "手动选择 governor", "按当前内核实际暴露项切换");
                self.item("3", "自动选择推荐 governor", "优先 schedutil");
                self.item("4", "设置 CPU 主频限制", "设置 scaling_min_freq / scaling_max_freq");
            } else {
                self.item("2", "手动选择 governor", "按当前内核实际暴露项切换");
                self.item("3", "自动选择推荐 governor", "优先 schedutil");
                self.item("4", "设置 CPU 主频限制", "设置 scaling_min_freq / scaling_max_freq");
                self.item("5", "AMD P-State 模式", "Passive / Guided / Active");
            }
            self.item("p", "开机应用当前 governor/EPP", "显式保存当前模式，重启时应用；含备份和失败恢复");
            self.item("r", "撤销 CPU 开机应用", "保留当前运行模式，取消工具的开机服务");
            self.item("0", "返回", "回到主菜单");
            let choice = self.prompt("请选择").to_lowercase();
            match choice.trim() {
                "" | "0" => return Ok(()),
                "1" => {
                    let text = cpu_status();
                    self.show_text("CPU 与功耗", &text);
                }
                "2" => match vendor.as_str() {
                    "Intel" => {
                        self.set_cpu_preset("Intel 高性能", "performance", "performance")?;
                        return Ok(());
                    }
                    "AMD" => {
                        self.set_cpu_preset("AMD 高性能", "performance", "performance")?;
                        return Ok(());
                    }
                    _ => {
                        self.governor_menu()?;
                        return Ok(());
                    }
                },
                "3" => match vendor.as_str() {
                    "Intel" => {
                        self.set_cpu_preset("Intel 均衡性能", "powersave", "balance_performance")?;
                        return Ok(());
                    }
                    "AMD" => {
                        self.set_cpu_preset("AMD 均衡性能", "powersave", "balance_performance")?;
                        return Ok(());
                    }
                    _ => {
                        self.set_governor_auto()?;
                        return Ok(());
                    }
                },
                "4" => match vendor.as_str() {
                    "Intel" => {
                        self.set_cpu_preset("Intel 均衡省电", "powersave", "balance_power")?;
                        return Ok(());
                    }
                    "AMD" => {
                        self.set_cpu_preset("AMD 均衡省电", "powersave", "balance_power")?;
                        return Ok(());
                    }
                    _ => {
                        self.set_frequency_limit()?;
                        return Ok(());
                    }
                },
                "5" => match vendor.as_str() {
                    "Intel" => {
                        self.set_cpu_preset("Intel 低功耗", "powersave", "power")?;
                        return Ok(());
                    }
                    "AMD" => {
                        self.set_cpu_preset("AMD 低功耗", "powersave", "power")?;
                        return Ok(());
                    }
                    "ARM" => self.message(&format!("未知选项：{}", choice)),
                    _ => {
                        self.cpu_pstate_menu()?;
                        return Ok(());
                    }
                },
                "6" => {
                    if vendor == "AMD" || vendor == "Intel" {
                        self.governor_menu()?;
                        return Ok(());
                    }
                    self.message(&format!("未知选项：{}", choice));
                }
                "7" => {
                    if vendor == "AMD" || vendor == "Intel" {
                        self.set_frequency_limit()?;
                        return Ok(());
                    }
                    self.message(&format!("未知选项：{}", choice));
                }
                "8" => {
                    if vendor == "AMD" {
                        self.cpu_pstate_menu()?;
                        return Ok(());
                    }
                    self.message(&format!("未知选项：{}", choice));
                }
                "p" => {
                    self.cpu_startup_menu(true)?;
                    return Ok(());
                }
                "r" => {
                    self.cpu_startup_menu(false)?;
                    return Ok(());
                }
                other => self.message(&format!("未知选项：{}", other)),
            }
        }
    }
}

pub fn write_frequency_limits(dirs: &[String], min_khz: Option<u64>, max_khz: Option<u64>) -> Result<(), String> {
    if dirs.is_empty() {
        return Err("没有 CPU policy".to_string());
    }
    let mut olds: Vec<(String, String, String)> = Vec::new();
    for dir in dirs {
        let min_p = format!("{}/scaling_min_freq", dir);
        let max_p = format!("{}/scaling_max_freq", dir);
        let old_min = read_trim(&min_p);
        let old_max = read_trim(&max_p);
        olds.push((min_p, max_p, format!("{}:{}", old_min, old_max)));
    }
    let restore = || {
        for (min_p, max_p, old) in &olds {
            let mut it = old.split(':');
            let om = it.next().unwrap_or("");
            let ox = it.next().unwrap_or("");
            let cur_max = read_trim(max_p).parse::<u64>().unwrap_or(u64::MAX);
            let old_min_val = om.parse::<u64>().unwrap_or(0);
            if old_min_val > cur_max {
                if !ox.is_empty() {
                    let _ = fs::write(max_p, format!("{}\n", ox));
                }
                if !om.is_empty() {
                    let _ = fs::write(min_p, format!("{}\n", om));
                }
            } else {
                if !om.is_empty() {
                    let _ = fs::write(min_p, format!("{}\n", om));
                }
                if !ox.is_empty() {
                    let _ = fs::write(max_p, format!("{}\n", ox));
                }
            }
        }
    };
    let res = (|| -> Result<(), String> {
        for dir in dirs {
            let min_p = format!("{}/scaling_min_freq", dir);
            let max_p = format!("{}/scaling_max_freq", dir);
            let cur_max = read_trim(&max_p).parse::<u64>().unwrap_or(u64::MAX);
            let cur_min = read_trim(&min_p).parse::<u64>().unwrap_or(0);
            let target_min = min_khz.unwrap_or(cur_min);
            let target_max = max_khz.unwrap_or(cur_max);
            if target_min > target_max {
                return Err("最小频率不能高于最大频率".to_string());
            }
            // Write max first when raising min above current max so sysfs never rejects with EINVAL.
            if let Some(mn) = min_khz {
                if mn > cur_max {
                    if let Some(mx) = max_khz {
                        fs::write(&max_p, format!("{}\n", mx)).map_err(|e| e.to_string())?;
                    }
                    fs::write(&min_p, format!("{}\n", mn)).map_err(|e| e.to_string())?;
                } else {
                    fs::write(&min_p, format!("{}\n", mn)).map_err(|e| e.to_string())?;
                    if let Some(mx) = max_khz {
                        fs::write(&max_p, format!("{}\n", mx)).map_err(|e| e.to_string())?;
                    }
                }
            } else if let Some(mx) = max_khz {
                fs::write(&max_p, format!("{}\n", mx)).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    })();
    if let Err(e) = res {
        restore();
        return Err(e);
    }
    Ok(())
}

pub fn cpu_pstate_menu(a: &mut App) -> Result<(), String> {
    a.cpu_pstate_menu()
}

pub fn cpu_menu(a: &mut App) -> Result<(), String> {
    a.cpu_menu()
}
