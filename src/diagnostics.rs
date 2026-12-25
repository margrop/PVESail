//! Diagnostics: network probe, health report, power/UPS/CPU startup readouts.

use std::fs;
use std::path::Path;

use crate::util::{http_fetch, look_path, read_trim, run_with_timeout};

pub fn diagnostic_output(timeout_ms: u64, name: &str, args: &[&str]) -> Result<String, String> {
    match run_with_timeout(name, args, timeout_ms) {
        Ok((true, out)) => Ok(out.trim().to_string()),
        Ok((false, out)) => {
            if out.trim().is_empty() {
                Err("exit status 1".to_string())
            } else {
                Err(out.trim().to_string())
            }
        }
        Err(e) => Err(e),
    }
}

#[allow(dead_code)]
pub fn diagnostic_unit(args: &[&str]) -> Result<String, String> {
    diagnostic_output(2000, "systemctl", args)
}

pub fn web_access(path: &str) -> String {
    let p = Path::new(path);
    let md = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "未生成".to_string(),
        Err(_) => return "文件异常".to_string(),
    };
    if md.file_type().is_symlink() || !md.is_file() {
        return "文件异常".to_string();
    }
    if look_path("runuser").is_none() {
        return "缺少 runuser，无法验证".to_string();
    }
    match diagnostic_output(2000, "runuser", &["-u", "www-data", "--", "/usr/bin/test", "-r", path]) {
        Ok(_) => "可读".to_string(),
        Err(_) => "不可读或验证失败，请核对 www-data 和父目录权限".to_string(),
    }
}

pub fn probe_network(url: &str) -> (bool, String) {
    let resp = match http_fetch(url, 12, Some(1024 * 1024), None) {
        Ok(r) => r,
        Err(e) => {
            let msg = if e.contains("DNS") {
                "DNS 解析失败或超时。检查节点 DNS、上游解析和默认路由。".to_string()
            } else if e.contains("超时") || e.contains("timeout") {
                "连接或响应超时，检查出口和代理。".to_string()
            } else if e.contains("TLS") || e.contains("tls:") || e.contains("x509:") {
                "TLS 校验失败，检查系统时间与 CA 证书。".to_string()
            } else {
                "HTTPS 连接失败，检查路由、代理与防火墙。".to_string()
            };
            return (false, msg);
        }
    };
    if resp.status != 200 {
        return (
            false,
            format!("HTTP {}，检查镜像可用性或访问限制。", resp.status),
        );
    }
    let text = String::from_utf8_lossy(&resp.body);
    if !text.contains("-----BEGIN PGP SIGNED MESSAGE-----") {
        return (false, "镜像未返回预期的 InRelease 文件。".to_string());
    }
    (true, "HTTPS 及响应格式正常。".to_string())
}

pub fn network_report() -> (String, bool) {
    let targets = [
        (
            "Debian 镜像",
            "https://mirrors.ustc.edu.cn/debian/dists/trixie/InRelease".to_string(),
        ),
        (
            "PVE 镜像",
            "https://mirrors.ustc.edu.cn/proxmox/debian/pve/dists/trixie/InRelease".to_string(),
        ),
    ];
    let mut lines = Vec::new();
    let mut all_ok = true;
    for (label, url) in &targets {
        let (ok, msg) = probe_network(url);
        if !ok {
            all_ok = false;
        }
        lines.push(format!("{} · {}", label, msg));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out.push_str("只读检查，不修改 DNS 或软件源。响应格式检查不能替代安装时的哈希与签名验证。");
    (out, all_ok)
}

pub fn power_cache_report(path: &str) -> String {
    let p = Path::new(path);
    let md = match fs::symlink_metadata(p) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => m,
        _ => return "缓存缺失或异常，请检查功耗服务".to_string(),
    };
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let age = now - mtime;
    let web = web_access(path);
    let mut out = format!("缓存年龄 {} 秒，www-data {}", age, web);
    if age < 0 {
        out.push_str("，时间异常");
    } else if age > 60 {
        out.push_str("，已过期，请检查采样服务和定时器");
    }
    let content = fs::read_to_string(path).unwrap_or_default();
    if content.contains("pvesail_pkg_power_error: unavailable") {
        out.push_str("，采样不可用，请在 6 → 1 核对硬件和采集工具");
    } else {
        let mut power = None;
        let mut source = None;
        for line in content.split('\n') {
            if let Some(v) = line.strip_prefix("pvesail_pkg_power_w: ") {
                power = Some(v.trim().to_string());
            } else if let Some(v) = line.strip_prefix("pvesail_pkg_power_source: ") {
                source = Some(v.trim().to_string());
            }
        }
        if let Some(pw) = power {
            out.push_str(&format!("，功耗 {} W", pw));
            if let Some(src) = source {
                out.push_str(&format!("，来源 {}", src));
            }
        } else {
            out.push_str("，采样不可用，请在 6 → 1 核对硬件和采集工具");
        }
    }
    out
}

pub fn power_health() -> String {
    let svc = diagnostic_output(
        2000,
        "systemctl",
        &["is-active", "pvesail-package-power.service"],
    )
    .unwrap_or_default();
    let svc_state = if svc.trim() == "active" {
        "active".to_string()
    } else if svc.trim().is_empty() {
        "未运行或无法查询".to_string()
    } else {
        svc.trim().to_string()
    };
    let path = "/run/pvesail-power/package-power-cache";
    let web = web_access(path);
    let cache = power_cache_report(path);
    format!("CPU 功耗服务 {}，www-data {}，{}", svc_state, web, cache)
}

fn read_policy_dirs() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/devices/system/cpu/cpufreq") {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("policy") {
                out.push(e.path().to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    out
}

pub fn cpu_startup_report() -> String {
    let mut out = String::new();
    let settings = crate::state::load_cpu_startup_settings(crate::state::CPU_SETTINGS_PATH);
    let settings = match settings {
        Ok(Some(s)) if s.version == 1 && !s.governor.is_empty() => s,
        Ok(_) => {
            out.push_str("未保存开机策略，使用 6 → p 可显式保存当前模式。\n");
            return out;
        }
        Err(_) => {
            out.push_str("开机配置无效或不可读，请先核对保存的设置。\n");
            return out;
        }
    };
    let epp_display = if settings.epp.is_empty() {
        "不指定".to_string()
    } else {
        settings.epp.clone()
    };
    out.push_str(&format!(
        "开机目标 governor={} EPP={}\n",
        settings.governor, epp_display
    ));
    let enabled = diagnostic_output(
        2000,
        "systemctl",
        &["is-enabled", "pvesail-cpu-settings.service"],
    )
    .unwrap_or_default();
    if enabled.trim() != "enabled" {
        out.push_str("开机服务未启用或无法确认，请核对 6 → p。\n");
    }
    let show = diagnostic_output(
        2000,
        "systemctl",
        &[
            "show",
            "-p",
            "Result",
            "-p",
            "ExecMainStartTimestampMonotonic",
            "-p",
            "ExecMainStatus",
            "pvesail-cpu-settings.service",
        ],
    )
    .unwrap_or_default();
    let mut props: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for line in show.split('\n') {
        if let Some((k, v)) = line.split_once('=') {
            props.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    match props.get("Result").map(|s| s.as_str()) {
        None => out.push_str("本次启动结果无法查询。\n"),
        Some("success") => {}
        Some(_) => out.push_str("本次启动服务失败，请检查 systemctl status pvesail-cpu-settings.service。\n"),
    }
    if props
        .get("ExecMainStartTimestampMonotonic")
        .map(|s| s.as_str())
        .unwrap_or("0")
        == "0"
    {
        out.push_str("本次启动尚无执行记录，保存后需在维护窗口重启复验。\n");
    }
    match props.get("ExecMainStatus").map(|s| s.as_str()) {
        Some("0") => out.push_str("本次启动周期服务最近执行成功。\n"),
        Some(_) => out.push_str("开机服务退出状态异常或未知。\n"),
        None => out.push_str("开机服务退出状态异常或未知。\n"),
    }
    let dirs = read_policy_dirs();
    if dirs.is_empty() {
        out.push_str("未检测到 cpufreq 策略目录，无法比对。\n");
    } else {
        let mut diff = 0usize;
        for dir in &dirs {
            let gov = read_trim(&format!("{}/scaling_governor", dir));
            let epp = read_trim(&format!("{}/energy_performance_preference", dir));
            let gov_ok = gov == settings.governor;
            let epp_ok = settings.epp.is_empty() || epp == settings.epp;
            if !gov_ok || !epp_ok {
                diff += 1;
                let name = Path::new(dir).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                out.push_str(&format!(
                    "{} 与目标不一致，当前 governor={} EPP={}\n",
                    name,
                    if gov.is_empty() { "未知" } else { &gov },
                    if epp.is_empty() { "未知" } else { &epp }
                ));
            }
        }
        out.push_str(&format!("比对 {} 项策略，差异或不可读 {} 项。\n", dirs.len(), diff));
    }
    for svc in [
        "power-profiles-daemon.service",
        "tuned.service",
        "tlp.service",
        "cpufrequtils.service",
        "ondemand.service",
        "auto-cpufreq.service",
    ] {
        let st = diagnostic_output(2000, "systemctl", &["is-active", svc]).unwrap_or_default();
        if st.trim() == "active" {
            out.push_str(&format!("{} 正在运行，可能覆盖策略，请核对。未修改服务。\n", svc));
        }
    }
    out
}

#[allow(dead_code)]
pub fn ups_diagnostic(status_text: &str) -> String {
    let map: &[(&str, &str)] = &[
        ("COMMLOST", "通信中断"),
        ("NOBATT", "未检测到电池"),
        ("ONLINE", "在线"),
        ("OL", "在线"),
        ("OB", "电池供电"),
        ("ONBATT", "电池供电"),
        ("LB", "低电量"),
        ("LOWBATT", "低电量"),
        ("FSD", "强制关机"),
        ("RB", "需更换电池"),
        ("REMOTE_UNAVAILABLE", "远程 NUT 不可用"),
        ("CONFIG_UNREADABLE", "配置目录不可读"),
        ("USB_DETECTED", "仅识别到 USB 设备"),
        ("CHRG", "充电"),
        ("DISCHRG", "放电"),
        ("OFF", "离线"),
        ("OVER", "过载"),
    ];
    let mut labels = Vec::new();
    for line in status_text.split('\n') {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("ups.status") {
                for token in v.trim().to_uppercase().split_whitespace() {
                    let label = map
                        .iter()
                        .find(|(code, _)| *code == token)
                        .map(|(_, l)| *l)
                        .unwrap_or("其他状态");
                    if !labels.contains(&label.to_string()) {
                        labels.push(label.to_string());
                    }
                }
            }
        }
    }
    if labels.is_empty() {
        "无数据，请检查 UPS 服务、连接和字段开关".to_string()
    } else {
        labels.join(" / ")
    }
}

pub fn overview_readout() -> String {
    let mut out = String::new();
    let conf = "/var/lib/pvesail/overview.conf";
    out.push_str(&format!(
        "显示配置 www-data {}（无配置时采用默认值）\n",
        web_access(conf)
    ));
    if let Ok(md) = fs::symlink_metadata(conf) {
        if md.is_file() && !md.file_type().is_symlink() {
            if let Ok(text) = fs::read_to_string(conf) {
                out.push_str(&text);
                if !text.ends_with('\n') {
                    out.push('\n');
                }
            }
        }
    }
    out.push_str(&power_health());
    out.push('\n');
    let nut = crate::nut::saved_nut("/var/lib/pvesail/nut-target").unwrap_or_default();
    if !nut.is_empty() {
        out.push_str(&format!(
            "来源为远程 NUT，目标配置 www-data {}，仅需 upsc\n",
            web_access("/var/lib/pvesail/nut-target")
        ));
    } else {
        out.push_str("来源为本地自动检测\n");
    }
    // Extract the UPS collector template from our embedded trusted patch rather than
    // slicing arbitrary shell code out of /usr/share/perl5/PVE/API2/Nodes.pm.
    let nodes = crate::assets::NODES_OVERVIEW_PATCH;
    let marker = "$res->{ups_info} = $pvesail_run_shell->(2, q@";
    let template = nodes
        .find(marker)
        .and_then(|i| {
            let rest = &nodes[i + marker.len()..];
            rest.find("@);").map(|j| rest[..j].to_string())
        });
    match template {
        None => out.push_str("无法识别采集模板\n"),
        Some(tpl) => {
            let cmd = format!(
                "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin; export PATH\n{}",
                tpl
            );
            let res = run_with_timeout(
                "runuser",
                &[
                    "-u",
                    "www-data",
                    "--",
                    "/usr/bin/timeout",
                    "2s",
                    "/bin/sh",
                    "-c",
                    &cmd,
                ],
                3000,
            );
            match res {
                Ok((true, text)) => {
                    out.push_str("UPS 新版采集器低权限试读：\n");
                    out.push_str(&text);
                }
                _ => out.push_str("UPS 低权限试读失败或超时，请检查 www-data 和监控服务。\n"),
            }
        }
    }
    out
}

pub fn health_report() -> String {
    let cmds: &[(&str, &[&str])] = &[
        ("uname", &["-a"]),
        ("pveversion", &["-v"]),
        ("pvesm", &["status"]),
        ("lsblk", &["-o", "NAME,TYPE,SIZE,FSTYPE,MOUNTPOINTS,MODEL"]),
        ("sensors", &[]),
        ("nvme", &["list"]),
        ("qm", &["list"]),
        ("pct", &["list"]),
        ("systemctl", &["is-active", "pveproxy", "pvedaemon"]),
    ];
    let mut out = String::new();
    for (name, args) in cmds {
        let cmdline = if args.is_empty() {
            name.to_string()
        } else {
            format!("{} {}", name, args.join(" "))
        };
        let out_text = match run_with_timeout(name, args, 8000) {
            Ok((_, text)) => text,
            Err(e) if e == "timeout" => "(命令执行超时 8s，已跳过)".to_string(),
            Err(e) => format!("(执行失败: {})", e),
        };
        out.push_str(&format!("\n$ {}\n{}\n", cmdline, out_text.trim()));
    }
    out
}
