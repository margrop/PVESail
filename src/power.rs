//! CPU package power sampling (turbostat / powercap) and cache management.

use std::fs;
use std::path::Path;

use crate::util::{
    backup_files, capture_file_snapshots, look_path, restore_file_snapshots, run_live,
    run_with_timeout, write_file_atomic,
};

pub fn validate_package_power(v: f64) -> Result<(), String> {
    if !v.is_finite() || v < 0.0 || v > 2000.0 {
        return Err(format!("功耗数值超出有效范围：{}", v));
    }
    Ok(())
}

pub fn friendly_power_error(err: &str) -> String {
    let e = err.trim();
    if e.is_empty() {
        return "未知错误".to_string();
    }
    if e.contains("timeout") || e.contains("超时") || e.contains("deadline") {
        return "采样超时".to_string();
    }
    let joined = e.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = joined.chars().collect();
    if chars.len() > 120 {
        let mut s: String = chars[..120].iter().collect();
        s.push('…');
        s
    } else {
        joined
    }
}

pub fn run_turbostat_package_power() -> Result<String, String> {
    if look_path("turbostat").is_none() {
        return Err("未安装 turbostat".to_string());
    }
    match run_with_timeout(
        "turbostat",
        &[
            "--quiet",
            "--Summary",
            "--cpu",
            "package",
            "--show",
            "PkgWatt",
            "--interval",
            "0.2",
            "--num_iterations",
            "1",
        ],
        5000,
    ) {
        Ok((true, out)) => Ok(out.trim().to_string()),
        Ok((false, out)) => {
            if out.trim().is_empty() {
                Err("turbostat 采样失败".to_string())
            } else {
                Err(out.trim().to_string())
            }
        }
        Err(e) if e == "timeout" => Err("采样超时".to_string()),
        Err(e) => Err(e),
    }
}

pub fn parse_turbostat_pkg_watt(output: &str) -> Result<f64, String> {
    let text = output.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut col_idx: Option<usize> = None;
    for line in &lines {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if let Some(idx) = fields.iter().position(|f| *f == "PkgWatt") {
            col_idx = Some(idx);
            break;
        }
    }
    let col_idx = match col_idx {
        Some(i) => i,
        None => return Err("输出中没有 PkgWatt 列".to_string()),
    };
    // Find a data row after the header with a numeric value at the PkgWatt column.
    let mut seen_header = false;
    for line in &lines {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if !seen_header {
            if fields.iter().any(|f| *f == "PkgWatt") {
                seen_header = true;
            }
            continue;
        }
        if fields.is_empty() || fields.iter().all(|f| f.chars().all(|c| c == '-' || c == ' ')) {
            continue;
        }
        if col_idx < fields.len() {
            if let Ok(v) = fields[col_idx].parse::<f64>() {
                validate_package_power(v)?;
                return Ok(v);
            }
        }
    }
    Err("PkgWatt 列没有有效数值".to_string())
}

pub fn sample_powercap_package_power() -> Result<f64, String> {
    let before = read_powercap_package_counters()?;
    let start = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let after = read_powercap_package_counters()?;
    let elapsed = start.elapsed().as_secs_f64();
    let watts = calculate_powercap_watts(&before, &after, elapsed)?;
    validate_package_power(watts)?;
    Ok(watts)
}

#[derive(Clone)]
pub struct PowercapReading {
    pub id: String,
    pub energy_uj: u64,
    pub max_uj: u64,
}

fn read_uint_file(path: &str) -> Result<u64, String> {
    let s = fs::read_to_string(path).map_err(|e| e.to_string())?;
    s.trim().parse::<u64>().map_err(|e| e.to_string())
}

pub fn read_powercap_package_counters() -> Result<Vec<PowercapReading>, String> {
    let base = "/sys/class/powercap";
    let mut out = Vec::new();
    let entries = fs::read_dir(base).map_err(|_e| format!("无法读取 {}", base))?;
    for e in entries.flatten() {
        let path = e.path();
        let name = match fs::read_to_string(path.join("name")) {
            Ok(s) => s.trim().to_lowercase(),
            Err(_) => continue,
        };
        if !name.contains("package") || name.contains("-mmio") {
            continue;
        }
        let energy = read_uint_file(&path.join("energy_uj").to_string_lossy())
            .map_err(|er| format!("无法读取 {}：{}", path.to_string_lossy(), er))?;
        let max = read_uint_file(&path.join("max_energy_range_uj").to_string_lossy())
            .map_err(|er| format!("无法读取 {}：{}", path.to_string_lossy(), er))?;
        out.push(PowercapReading {
            id: path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or(name),
            energy_uj: energy,
            max_uj: max,
        });
    }
    if out.is_empty() {
        return Err("未找到可读的 Package energy_uj".to_string());
    }
    Ok(out)
}

pub fn calculate_powercap_watts(
    before: &[PowercapReading],
    after: &[PowercapReading],
    duration_s: f64,
) -> Result<f64, String> {
    if duration_s <= 0.0 {
        return Err("采样时长无效".to_string());
    }
    let mut total_uj: u64 = 0;
    let mut matched = false;
    for a in after {
        if let Some(b) = before.iter().find(|b| b.id == a.id) {
            matched = true;
            let delta = if a.energy_uj >= b.energy_uj {
                a.energy_uj - b.energy_uj
            } else {
                let max_uj = if b.max_uj > 0 { b.max_uj } else { a.max_uj };
                if max_uj == 0 {
                    return Err(format!("{} 计数器回绕但缺少有效最大值", a.id));
                }
                let tail = max_uj.checked_sub(b.energy_uj).ok_or_else(|| {
                    format!(
                        "{} 计数器回绕异常（读数 {} 超过最大值 {}）",
                        a.id, b.energy_uj, max_uj
                    )
                })?;
                tail.checked_add(a.energy_uj)
                    .ok_or_else(|| format!("{} 计数器回绕求和溢出", a.id))?
            };
            total_uj = total_uj
                .checked_add(delta)
                .ok_or_else(|| "powercap 能耗求和溢出".to_string())?;
        }
    }
    if !matched {
        return Err("前后采样没有相同的 Package 计数器".to_string());
    }
    Ok((total_uj as f64) / 1_000_000.0 / duration_s)
}

pub fn sample_package_power_with_deps() -> Result<(f64, String), String> {
    let mut errors: Vec<String> = Vec::new();
    match run_turbostat_package_power().and_then(|out| parse_turbostat_pkg_watt(&out)) {
        Ok(v) => return Ok((v, "turbostat".to_string())),
        Err(e) => errors.push(format!("turbostat: {}", friendly_power_error(&e))),
    }
    match sample_powercap_package_power() {
        Ok(v) => return Ok((v, "powercap".to_string())),
        Err(e) => errors.push(format!("powercap: {}", friendly_power_error(&e))),
    }
    Err(format!("没有可用的 CPU 封装功耗采集方式（{}）", errors.join("；")))
}

pub fn sample_package_power() -> Result<(f64, String), String> {
    sample_package_power_with_deps()
}

pub fn print_package_power_sample() -> Result<(), String> {
    let (w, source) = sample_package_power_with_deps()?;
    println!("pvesail_pkg_power_w: {:.2}", w);
    println!("pvesail_pkg_power_source: {}", source);
    Ok(())
}

pub fn write_package_power_cache_at(path: &str, _prefix: &str) -> Result<(), String> {
    let content = match sample_package_power_with_deps() {
        Ok((w, source)) => {
            if source != "turbostat" && source != "powercap" {
                return Err("未知功耗来源".to_string());
            }
            format!(
                "pvesail_pkg_power_w: {:.2}\npvesail_pkg_power_source: {}\n",
                w, source
            )
        }
        Err(_) => "pvesail_pkg_power_error: unavailable\n".to_string(),
    };
    write_file_atomic(path, content.as_bytes(), 0o644)
}

pub fn read_package_power_cache_at(path: &str) -> Option<String> {
    let p = Path::new(path);
    let md = fs::symlink_metadata(p).ok()?;
    if md.file_type().is_symlink() || !md.is_file() {
        return None;
    }
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let age = now - mtime;
    if age < 0 || age > 30 {
        return None;
    }
    fs::read_to_string(p).ok()
}

pub fn print_overview_package_power() -> Result<(), String> {
    let path = "/run/pvesail-power/package-power-cache";
    if let Some(cache) = read_package_power_cache_at(path) {
        print!("{}", cache);
        return Ok(());
    }
    let (w, source) = sample_package_power_with_deps()?;
    println!("pvesail_pkg_power_w: {:.2}", w);
    println!("pvesail_pkg_power_source: {}", source);
    Ok(())
}

pub const POWER_SERVICE: &str = "# Managed by PVESail: bounded package power cache\n[Unit]\nDescription=PVESail CPU package power sampler\nPartOf=pvesail-package-power.timer\n\n[Service]\nType=exec\nRuntimeDirectory=pvesail-power\nRuntimeDirectoryMode=0755\nExecStartPre=/usr/local/bin/pvesail --cache-package-power\nExecStart=/usr/local/bin/pvesail --watch-package-power\nRestart=on-failure\nRestartSec=5s\nTimeoutStartSec=10\n";
pub const POWER_TIMER: &str = "# Managed by PVESail: bounded package power cache\n[Unit]\nDescription=Refresh PVESail CPU power sample\n\n[Timer]\nOnBootSec=5s\nOnUnitInactiveSec=5s\nAccuracySec=1s\nUnit=pvesail-package-power.service\n\n[Install]\nWantedBy=timers.target\n";
pub const POWER_SERVICE_ONESHOT: &str = "# Managed by PVESail: bounded package power cache\n[Unit]\nDescription=PVESail CPU package power sample\n\n[Service]\nType=oneshot\nExecStart=/usr/local/bin/pvesail --cache-package-power\nTimeoutStartSec=5\n";

pub fn install_package_power_cache_at(backup_root: &str) -> Result<String, String> {
    let service_path = "/etc/systemd/system/pvesail-package-power.service";
    let timer_path = "/etc/systemd/system/pvesail-package-power.timer";
    let files = [service_path.to_string(), timer_path.to_string()];
    for f in &files {
        if let Ok(md) = fs::symlink_metadata(f) {
            if md.file_type().is_symlink() || !md.is_file() {
                return Err(format!("拒绝非普通功耗服务配置：{}", f));
            }
            let existing = fs::read_to_string(f).unwrap_or_default();
            let expected = if f == service_path {
                POWER_SERVICE
            } else {
                POWER_TIMER
            };
            if !existing.is_empty()
                && existing != expected
                && existing != POWER_SERVICE_ONESHOT
                && !existing.starts_with("# Managed by PVESail: bounded package power cache\n")
            {
                return Err(format!("功耗服务已由外部修改：{}", f));
            }
        }
    }
    let _ = backup_files("package-power-cache", &files);
    let snapshots = capture_file_snapshots(&files)?;
    let res = (|| -> Result<(), String> {
        write_file_atomic(service_path, POWER_SERVICE.as_bytes(), 0o644)?;
        write_file_atomic(timer_path, POWER_TIMER.as_bytes(), 0o644)?;
        run_live("systemctl", &["daemon-reload"], &[])?;
        run_live("systemctl", &["enable", "--now", "pvesail-package-power.timer"], &[])?;
        run_live("systemctl", &["restart", "pvesail-package-power.service"], &[])?;
        let active = crate::util::command_output(
            "systemctl",
            &["is-active", "pvesail-package-power.timer"],
        );
        if active.trim() != "active" {
            return Err(format!(
                "无法确认功耗 timer 运行状态 {:?}：{}",
                active.trim(),
                active.trim()
            ));
        }
        let svc = crate::util::command_output(
            "systemctl",
            &["is-active", "pvesail-package-power.service"],
        );
        if svc.trim() != "active" {
            return Err(format!(
                "功耗组件 {} 未运行（{}）",
                "pvesail-package-power.service",
                svc.trim()
            ));
        }
        Ok(())
    })();
    if let Err(e) = res {
        let rb = restore_file_snapshots(&snapshots);
        let _ = run_live("systemctl", &["daemon-reload"], &[]);
        let _ = backup_root;
        return match rb {
            Ok(()) => Err(format!("{}（已回滚功耗服务配置）", e)),
            Err(re) => Err(format!("{}；功耗服务回滚异常：{}", e, re)),
        };
    }
    Ok("package-power-cache".to_string())
}
