//! GPU passthrough workflow: IOMMU base config, Intel whole-GPU VFIO, explicit
//! Intel SR-IOV, VM hostpci/raw args transactions, Synology USB boot args,
//! AMD GPU reset hook, diagnostics, PCI IDs/firmware and integrated assets.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use regex::Regex;

use crate::app::{App, ERR_CANCELLED};
use crate::state::{
    load_passthrough_state, save_passthrough_state, ManagedVmArgs, PassthroughVmChange,
    WholeGpuConfig, PASSTHROUGH_STATE_PATH,
};
use crate::util::{
    backup_files, capture_file_snapshots, command_output, file_sha256, http_fetch,
    now_rfc3339, now_stamp_with_nanos, read_trim, restore_file_snapshots, run_combined,
    run_combined_env, run_live, sha256_hex, write_file_atomic, write_state_event,
};

const GRUB: &str = "/etc/default/grub";
const CMDLINE: &str = "/etc/kernel/cmdline";
const MODULES: &str = "/etc/modules";
const WHOLE_GPU_CONF: &str = "/etc/modprobe.d/99-pvesail-whole-gpu.conf";
const SRIOV_SYSFS: &str = "/etc/sysfs.d/99-pvesail-i915-sriov.conf";
const SRIOV_UDEV: &str = "/etc/udev/rules.d/99-pvesail-i915-vf-vfio.rules";
const AMD_SNIPPET_PREFIX: &str = "/var/lib/vz/snippets/pvesail-amd-gpu-reset-";
const AMD_HOOK_URI_PREFIX: &str = "local:snippets/pvesail-amd-gpu-reset-";

fn bdf_regex() -> Regex {
    Regex::new(r"^[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]$").unwrap()
}

pub fn normalize_bdf(input: &str) -> Result<String, String> {
    let s = input.trim();
    let short = Regex::new(r"^[0-9a-fA-F]{2}:[0-9a-fA-F]{2}\.[0-7]$").unwrap();
    let out = if short.is_match(s) {
        format!("0000:{}", s.to_lowercase())
    } else {
        s.to_lowercase()
    };
    if bdf_regex().is_match(&out) {
        Ok(out)
    } else {
        Err("PCI BDF 格式不正确".to_string())
    }
}

pub fn valid_bdf(s: &str) -> bool {
    bdf_regex().is_match(s)
}

pub fn pci_vendor_and_class(bdf: &str) -> Result<(String, String), String> {
    let base = format!("/sys/bus/pci/devices/{}", bdf);
    if !Path::new(&base).exists() {
        return Err(format!("PCI 设备不存在：{}", bdf));
    }
    let vendor = read_trim(&format!("{}/vendor", base))
        .trim_start_matches("0x")
        .to_lowercase();
    let class = read_trim(&format!("{}/class", base))
        .trim_start_matches("0x")
        .to_lowercase();
    if vendor.is_empty() || class.is_empty() {
        return Err(format!("无法读取 PCI 设备身份：{}", bdf));
    }
    Ok((vendor, class))
}

pub fn pci_iommu_group(bdf: &str) -> String {
    fs::read_link(format!("/sys/bus/pci/devices/{}/iommu_group", bdf))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

pub fn pci_ids_database_path() -> String {
    for p in ["/usr/share/misc/pci.ids", "/usr/share/hwdata/pci.ids"] {
        if Path::new(p).exists() {
            return p.to_string();
        }
    }
    String::new()
}

pub fn same_pci_slot(a: &str, b: &str) -> bool {
    let slot = |x: &str| x.split('.').next().unwrap_or(x).to_lowercase();
    !a.trim().is_empty() && slot(a) == slot(b)
}

pub fn lspci_gpu_bdfs() -> Vec<(String, String)> {
    let out = command_output("lspci", &["-Dnn"]);
    let mut res = Vec::new();
    for line in out.lines() {
        if line.contains("VGA compatible controller")
            || line.contains("Display controller")
            || line.contains("3D controller")
        {
            if let Some(bdf) = line.split_whitespace().next() {
                res.push((bdf.to_string(), line.to_string()));
            }
        }
    }
    res
}

fn normalize_pci_device_id(input: &str) -> String {
    let s = input.trim().to_lowercase();
    let s = s.trim_start_matches("0x");
    match u64::from_str_radix(s, 16) {
        Ok(v) if v <= 0xffff => format!("{:04x}", v),
        _ => String::new(),
    }
}

fn kernel_major_minor(kernel: &str) -> Result<(i32, i32), String> {
    let re = Regex::new(r"^([0-9]+)\.([0-9]+)").unwrap();
    let s = kernel.trim();
    if let Some(m) = re.captures(s) {
        let major = m[1].parse::<i32>().unwrap_or(0);
        let minor = m[2].parse::<i32>().unwrap_or(0);
        return Ok((major, minor));
    }
    Err(format!("无法解析当前内核版本：{}", s))
}

fn select_i915_sriov_release(kernel: &str) -> Result<(String, String), String> {
    if kernel.to_lowercase().contains("-rc") {
        return Err(format!("上游未把 RC 内核列入自动安装范围：{}", kernel));
    }
    let re = Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+-[0-9]+-pve$").unwrap();
    if !re.is_match(kernel.trim()) {
        return Err(format!("需要完整的正式版 PVE 内核名称：{}", kernel));
    }
    let (major, minor) = kernel_major_minor(kernel)?;
    const R_2026_11: (&str, &str) = (
        "2026.11.26",
        "42ede90b40f9c1526f69ef09d067af727a7cf748f98c02642dfcbb237139d58b",
    );
    const R_2026_09: (&str, &str) = (
        "2026.09.16",
        "8c9dd46e28f67a62728686b0490d65610126f940b28c5d53ca100c060ace3aa2",
    );
    const R_2025_12: (&str, &str) = (
        "2025.12.10.2",
        "9cc13f0401df35c348dc6932d5b395440b29c30479e886c3d65d5cdc9ca89845",
    );
    const R_2025_07: (&str, &str) = (
        "2025.07.22",
        "3689d15571ac895ef3f8f1128e9251b9597ccd60deae52f5db637755d0253d53",
    );
    if major == 6 {
        if minor == 17 {
            return Ok((R_2026_09.0.to_string(), R_2026_09.1.to_string()));
        }
        if minor == 18 || minor == 19 {
            return Ok((R_2026_11.0.to_string(), R_2026_11.1.to_string()));
        }
        if (12..=16).contains(&minor) {
            return Ok((R_2025_12.0.to_string(), R_2025_12.1.to_string()));
        }
        if (8..=11).contains(&minor) {
            return Ok((R_2025_07.0.to_string(), R_2025_07.1.to_string()));
        }
    } else if major == 7 && (0..=3).contains(&minor) {
        return Ok((R_2026_11.0.to_string(), R_2026_11.1.to_string()));
    }
    Err(format!(
        "当前内核 {} 不在自动选版范围 6.8.x~6.19.x 或 7.0.x~7.3.x",
        kernel
    ))
}

const INTEL_SRIOV_PLATFORMS: &[(&str, &str, i32)] = &[
    ("Tiger Lake", "9a60 9a68 9a70 9a40 9a49 9a59 9a78 9ac0 9ac9 9ad9 9af8", 8),
    ("Alder Lake-S", "4680 4682 4688 468a 468b 4690 4692 4693", 8),
    ("Alder Lake-P", "46a0 46a1 46a2 46a3 46a6 46a8 46aa 462a 4626 4628 46b0 46b1 46b2 46b3 46c0 46c1 46c2 46c3", 8),
    ("Alder Lake-N", "46d0 46d1 46d2 46d3 46d4", 8),
    ("Raptor Lake-S", "a780 a781 a782 a783 a788 a789 a78a a78b", 8),
    ("Raptor Lake-U", "a721 a7a1 a7a9 a7ac a7ad", 8),
    ("Raptor Lake-P", "a720 a7a0 a7a8 a7aa a7ab", 8),
    ("Meteor Lake", "7d40 7d45 7d55 7d60 7dd5", 12),
    ("Arrow Lake", "7d51 7dd1 7d41 7d67 b640", 12),
];

fn contains_word(text: &str, word: &str) -> bool {
    text.split_whitespace().any(|w| w.eq_ignore_ascii_case(word))
}

fn intel_i915_sriov_platform_for_kernel(device_id: &str, kernel: &str) -> String {
    let dev = normalize_pci_device_id(device_id);
    if dev.is_empty() {
        return String::new();
    }
    let Ok((major, minor)) = kernel_major_minor(kernel) else {
        return String::new();
    };
    for (platform, ids, min_minor) in INTEL_SRIOV_PLATFORMS {
        if contains_word(ids, &dev) {
            if major == 6 && *min_minor > minor {
                return String::new();
            }
            return (*platform).to_string();
        }
    }
    String::new()
}

#[derive(Clone, Debug, Default)]
struct SriovDevice {
    bdf: String,
    device_id: String,
    platform: String,
    driver: String,
    total_vfs: Option<i32>,
    num_vfs: Option<i32>,
    is_vf: bool,
}

#[derive(Clone, Debug, Default)]
struct IntelPf {
    bdf: String,
    device_id: String,
    platform: String,
    max_vfs: i32,
}

fn intel_graphics_sriov_devices(dir: &str) -> Vec<SriovDevice> {
    let kernel = command_output("uname", &["-r"]).trim().to_string();
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let path = e.path();
        if !path.is_dir() {
            continue;
        }
        let bdf = e.file_name().to_string_lossy().into_owned();
        let vendor = read_trim(&format!("{}/vendor", path.to_string_lossy())).to_lowercase();
        let class = read_trim(&format!("{}/class", path.to_string_lossy())).to_lowercase();
        if vendor.trim_start_matches("0x") != "8086" || !class.trim_start_matches("0x").starts_with("03") {
            continue;
        }
        let device_id = normalize_pci_device_id(&read_trim(&format!("{}/device", path.to_string_lossy())));
        let is_vf = path.join("physfn").exists();
        let driver = fs::read_link(path.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "未绑定".to_string());
        let total_vfs = fs::read_to_string(path.join("sriov_totalvfs")).ok().and_then(|s| s.trim().parse::<i32>().ok());
        let num_vfs = fs::read_to_string(path.join("sriov_numvfs")).ok().and_then(|s| s.trim().parse::<i32>().ok());
        let platform = intel_i915_sriov_platform_for_kernel(&device_id, &kernel);
        out.push(SriovDevice { bdf, device_id, platform, driver, total_vfs, num_vfs, is_vf });
    }
    out
}

fn supported_intel_pf_for_kernel(devices: &[SriovDevice], kernel: &str) -> Result<IntelPf, String> {
    for d in devices {
        if d.is_vf {
            continue;
        }
        let platform = intel_i915_sriov_platform_for_kernel(&d.device_id, kernel);
        if platform.is_empty() {
            continue;
        }
        let total = d.total_vfs.unwrap_or(0);
        if total <= 0 {
            continue;
        }
        return Ok(IntelPf {
            bdf: d.bdf.clone(),
            device_id: d.device_id.clone(),
            platform,
            max_vfs: total.min(7),
        });
    }
    Err(format!("未检测到支持目标内核 {} 的 Intel SR-IOV PF", kernel))
}

fn parse_vf_count(input: &str, max_vfs: i32) -> Result<i32, String> {
    let s = input.trim();
    let cap = max_vfs.min(7).max(1);
    if s.is_empty() {
        if max_vfs >= 7 {
            return Ok(7);
        }
        return Err(format!("VF 数量必须在 1-{} 之间", cap));
    }
    let n = s.parse::<i32>().map_err(|_| format!("VF 数量必须在 1-{} 之间", cap))?;
    if n < 1 || n > max_vfs || n > 7 {
        return Err(format!("VF 数量必须在 1-{} 之间", cap));
    }
    Ok(n)
}

fn parse_bdf_parts(bdf: &str) -> Result<(String, String, String, i32), String> {
    let re = Regex::new(r"^([0-9a-f]{4}):([0-9a-f]{2}):([0-9a-f]{2})\.([0-7])$").unwrap();
    let s = bdf.trim().to_lowercase();
    let Some(m) = re.captures(&s) else {
        return Err(format!("PCI BDF 格式不正确：{}", bdf));
    };
    let func = m[4].parse::<i32>().unwrap_or(0);
    Ok((m[1].to_string(), m[2].to_string(), m[3].to_string(), func))
}

fn sriov_sysfs_config_text(pf: &str, vf_count: i32) -> Result<String, String> {
    let (domain, bus, _dev, func) = parse_bdf_parts(pf)?;
    if func != 0 {
        return Err(format!("SR-IOV PF 必须是 function 0：{}", pf));
    }
    Ok(format!(
        "# Managed by PVESail.\ndevices/pci{}:{}/{}/sriov_numvfs = {}\n",
        domain, bus, pf, vf_count
    ))
}

fn sriov_vfio_udev_rule_text(pf: &str, device_id: &str, vf_count: i32) -> Result<String, String> {
    let (domain, bus, dev, _func) = parse_bdf_parts(pf)?;
    let dev_id = normalize_pci_device_id(device_id);
    if dev_id.is_empty() {
        return Err(format!("Intel GPU PCI device ID 无效：{}", device_id));
    }
    if !(1..=7).contains(&vf_count) {
        return Err(format!("VF 数量必须在 1-7 之间：{}", vf_count));
    }
    let mut out = String::from("# Managed by PVESail. Bind only this PF's Intel VFs to vfio-pci.\n");
    for vf_func in 1..=vf_count {
        let vf_bdf = format!("{}:{}:{}.{}", domain, bus, dev, vf_func);
        out.push_str(&format!(
            "ACTION==\"add\", SUBSYSTEM==\"pci\", KERNEL==\"{}\", ATTR{{vendor}}==\"0x8086\", ATTR{{device}}==\"0x{}\", DRIVER!=\"vfio-pci\", RUN+=\"/bin/sh -c 'test ! -L /sys/bus/pci/devices/{}/driver || echo {} > /sys/bus/pci/devices/{}/driver/unbind; echo vfio-pci > /sys/bus/pci/devices/{}/driver_override; /sbin/modprobe vfio-pci; echo {} > /sys/bus/pci/drivers/vfio-pci/bind'\"\n",
            vf_bdf, dev_id, vf_bdf, vf_bdf, vf_bdf, vf_bdf, vf_bdf
        ));
    }
    Ok(out)
}

fn secure_boot_state_from(text: &str) -> String {
    let lower = text.to_lowercase().replace(' ', "");
    if lower.contains("securebootenabled") {
        "enabled".to_string()
    } else if lower.contains("securebootdisabled") {
        "disabled".to_string()
    } else {
        "unknown".to_string()
    }
}

fn secure_boot_state() -> String {
    if !Path::new("/sys/firmware/efi").exists() {
        return "disabled".to_string();
    }
    if crate::util::look_path("mokutil").is_some() {
        let out = command_output("mokutil", &["--sb-state"]);
        return secure_boot_state_from(&out);
    }
    if let Ok(rd) = fs::read_dir("/sys/firmware/efi/efivars") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("SecureBoot-") {
                if let Ok(data) = fs::read(e.path()) {
                    if data.len() >= 5 {
                        return if data[4] == 1 { "enabled".to_string() } else { "disabled".to_string() };
                    }
                }
            }
        }
    }
    "unknown".to_string()
}

fn i915_module_path_for_kernel(kernel: &str) -> Result<String, String> {
    let out = run_combined("modinfo", &["-n", "-k", kernel, "i915"])
        .map_err(|e| format!("modinfo i915 failed: {}", e))?;
    let path = out.trim().to_string();
    if path.is_empty() {
        Err(format!("modinfo i915 failed: {}", out))
    } else {
        Ok(path)
    }
}

fn is_i915_sriov_dkms_module_path(path: &str) -> bool {
    path.contains("/updates/") && path.ends_with("i915.ko")
}

fn dkms_status() -> String {
    if crate::util::look_path("dkms").is_none() {
        return String::new();
    }
    command_output("dkms", &["status"])
}

fn i915_sriov_dkms_installed_versions_for_kernel(status: &str, kernel: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in status.split('\n') {
        let line = line.trim();
        if !line.contains("i915-sriov-dkms/") || !line.contains(": installed") {
            continue;
        }
        if !line.contains(kernel) {
            continue;
        }
        let ver = line
            .trim_start_matches("i915-sriov-dkms/")
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if !ver.is_empty() {
            out.push(ver);
        }
    }
    out
}

fn i915_sriov_dkms_installed_for_kernel(status: &str, kernel: &str) -> Option<String> {
    i915_sriov_dkms_installed_versions_for_kernel(status, kernel).into_iter().last()
}

fn compare_dotted_versions(a: &str, b: &str) -> Result<Ordering, String> {
    let re = Regex::new(r"[0-9]+").unwrap();
    let pa: Vec<u64> = re.find_iter(a).filter_map(|m| m.as_str().parse().ok()).collect();
    let pb: Vec<u64> = re.find_iter(b).filter_map(|m| m.as_str().parse().ok()).collect();
    if pa.is_empty() || pb.is_empty() {
        return Err("版本号无效".to_string());
    }
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y {
            return Ok(x.cmp(&y));
        }
    }
    Ok(Ordering::Equal)
}

fn installed_i915_sriov_package_version() -> String {
    let out = command_output("dpkg-query", &["-W", "-f=${Version}", "i915-sriov-dkms"]);
    let s = out.trim();
    if s.is_empty() || s.contains("no packages found") {
        String::new()
    } else {
        s.to_string()
    }
}

fn check_other_dkms_kernels(status: &str, target_kernel: &str, target_pkg: &str) -> Result<(), String> {
    for line in status.split('\n') {
        let line = line.trim();
        if !line.contains("i915-sriov-dkms/") || !line.contains(": installed") {
            continue;
        }
        let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if parts.len() < 2 {
            continue;
        }
        let kernel = parts[1];
        if kernel == target_kernel {
            continue;
        }
        let modpath = format!("/lib/modules/{}/updates/dkms/i915.ko", kernel);
        if Path::new(&modpath).exists() {
            return Err(format!(
                "内核 {} 已有 SR-IOV 模块，目标软件包 {} 不覆盖该内核。替换整机软件包可能破坏回退内核，已停止。请先核对内核与驱动迁移方案",
                kernel, target_pkg
            ));
        }
    }
    Ok(())
}

fn download_file_limited(url: &str, dest: &str, limit: u64) -> Result<(), String> {
    let resp = http_fetch(url, 0, Some(limit), None)?;
    if resp.status != 200 {
        return Err(format!("HTTP {}", resp.status));
    }
    if resp.body.len() as u64 > limit {
        return Err(format!("下载内容超过 {} bytes 限制", limit));
    }
    fs::write(dest, &resp.body).map_err(|e| e.to_string())
}

fn validate_i915_sriov_deb(path: &str, expected_version: &str) -> Result<(), String> {
    let field = |name: &str| -> Result<String, String> {
        let out = run_combined("dpkg-deb", &["--field", path, name])
            .map_err(|e| format!("读取 DKMS 软件包 {} 字段失败：{}", name, e))?;
        let v = out.trim().to_string();
        if v.is_empty() {
            return Err(format!("读取 DKMS 软件包 {} 字段失败：empty", name));
        }
        Ok(v)
    };
    let pkg = field("Package")?;
    let ver = field("Version")?;
    let arch = field("Architecture")?;
    let checks = [
        ("Package", "i915-sriov-dkms", pkg),
        ("Version", expected_version, ver),
        ("Architecture", "amd64", arch),
    ];
    for (name, expected, actual) in checks {
        if actual != expected {
            return Err(format!(
                "DKMS 软件包 {} 字段不匹配，期望 {}，实际 {}",
                name, expected, actual
            ));
        }
    }
    Ok(())
}

fn uncommented_lines(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|l| l.split('#').next().unwrap_or("").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn text_configures_vfio_pci_id(text: &str, device_id: &str) -> bool {
    let target = format!("8086:{}", device_id.to_lowercase());
    for line in uncommented_lines(text) {
        let norm = line.replace('_', "-");
        for tok in norm.split_whitespace() {
            if tok.starts_with("vfio-pci.ids=") || tok.starts_with("vfio_pci.ids=") {
                let ids = tok.split('=').nth(1).unwrap_or("");
                if ids.split(',').any(|x| x.trim().to_lowercase() == target) {
                    return true;
                }
            }
        }
    }
    false
}

fn text_disables_i915(text: &str) -> bool {
    for line in uncommented_lines(text) {
        let lower = line.to_lowercase();
        if lower.contains("blacklist i915") || lower.contains("module_blacklist=i915") {
            return true;
        }
        if lower.contains("install i915 /bin/false") || lower.contains("install i915 /bin/true") {
            return true;
        }
    }
    false
}

pub fn hostpci_line_references_bdf(line: &str, bdf: &str) -> bool {
    let target = normalize_bdf(bdf).unwrap_or_else(|_| bdf.trim().to_lowercase());
    let short_target = target.strip_prefix("0000:").unwrap_or(&target);
    let lower = line.to_lowercase();
    if lower.contains(&target) {
        return true;
    }
    if let Some((_, rhs)) = lower.split_once(':') {
        let first_val = rhs.trim().split(',').next().unwrap_or("").trim();
        if let Ok(norm) = normalize_bdf(first_val) {
            if norm == target {
                return true;
            }
        }
        if first_val == short_target || first_val == target {
            return true;
        }
    }
    false
}

fn text_references_host_pci(text: &str, bdf: &str, device_id: &str) -> bool {
    let lower = text.to_lowercase();
    hostpci_line_references_bdf(text, bdf)
        || (!device_id.is_empty() && lower.contains(&format!("8086:{}", device_id.to_lowercase())))
}

fn i915_sriov_whole_gpu_conflicts(pf: &str, device_id: &str) -> Vec<String> {
    let mut conflicts = Vec::new();
    let sources = [
        ("当前 /proc/cmdline", read_trim("/proc/cmdline")),
        ("GRUB 配置", grub_default_kernel_args(GRUB)),
        ("/etc/kernel/cmdline", read_trim(CMDLINE)),
    ];
    for (label, text) in sources {
        if text.trim().is_empty() {
            continue;
        }
        if text_configures_vfio_pci_id(&text, device_id) {
            conflicts.push(format!("{} 仍把 8086:{} 绑定给 vfio-pci", label, device_id));
        }
        if text_disables_i915(&text) {
            conflicts.push(format!("{} 仍禁用 i915", label));
        }
    }
    if let Ok(rd) = fs::read_dir("/etc/modprobe.d") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".conf") {
                continue;
            }
            let path = e.path().to_string_lossy().into_owned();
            let text = fs::read_to_string(e.path()).unwrap_or_default();
            if text_configures_vfio_pci_id(&text, device_id) {
                conflicts.push(format!("{} 仍把 8086:{} 绑定给 vfio-pci", path, device_id));
            }
            if text_disables_i915(&text) {
                conflicts.push(format!("{} 仍禁用 i915", path));
            }
        }
    }
    if let Ok(rd) = fs::read_dir("/etc/pve/qemu-server") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".conf") {
                continue;
            }
            let text = fs::read_to_string(e.path()).unwrap_or_default();
            let _vmid = name.trim_end_matches(".conf");
            for line in active_host_pci_lines(&text) {
                if text_references_host_pci(&line, pf, device_id) {
                    conflicts.push(format!("{} 仍以 hostpci 直通 PF {}", e.path().to_string_lossy(), pf));
                }
            }
        }
    }
    conflicts
}

fn prepare_i915_sriov(a: &mut App, pf: &IntelPf, target_kernel: &str, vf_count: i32) -> Result<String, String> {
    let (release, sha) = select_i915_sriov_release(target_kernel)?;
    let arch = command_output("dpkg", &["--print-architecture"]).trim().to_string();
    if arch != "amd64" {
        return Err(format!("上游 release 只提供 amd64 包，当前架构为 {}", arch));
    }
    let platform = intel_i915_sriov_platform_for_kernel(&pf.device_id, target_kernel);
    if platform.is_empty() {
        return Err(format!("未检测到上游源码明确标记 SR-IOV 的受支持 Intel PF：{}", pf.bdf));
    }
    let conflicts = i915_sriov_whole_gpu_conflicts(&pf.bdf, &pf.device_id);
    if !conflicts.is_empty() {
        return Err(format!(
            "检测到整卡直通配置仍占用 Intel PF，请先停止相关 VM 并移除整卡 hostpci/vfio-pci 绑定，再重新进入 SR-IOV 分支：\n- {}",
            conflicts.join("\n- ")
        ));
    }
    match secure_boot_state().as_str() {
        "enabled" => return Err("检测到 Secure Boot 已启用；本工具不会自动签名第三方 DKMS，已停止".to_string()),
        "unknown" => return Err("无法可靠判断 Secure Boot 状态；为避免安装后模块被拒绝加载，已停止".to_string()),
        _ => {}
    }
    let dkms_installed = crate::util::look_path("dkms").is_some();
    if !dkms_installed && Path::new("/var/lib/dkms/i915-sriov-dkms").exists() {
        return Err("检测到已有驱动但无法运行 dkms，请先修复 DKMS".to_string());
    }
    let dkms = if dkms_installed {
        run_combined("dkms", &["status"])
            .map_err(|e| format!("无法确认当前 DKMS 模块状态，已停止：{}", e))?
    } else {
        String::new()
    };
    let installed_versions = i915_sriov_dkms_installed_versions_for_kernel(&dkms, target_kernel);
    let installed_pkg = installed_i915_sriov_package_version();
    if let Some(cur) = installed_versions.last() {
        match compare_dotted_versions(cur, &release) {
            Ok(Ordering::Greater) => {
                return Err(format!(
                    "目标内核已安装比本版选版表更新的 DKMS {}；为避免降级到 {}，已停止，请先更新 PVESail",
                    cur, release
                ));
            }
            Ok(_) => {}
            Err(_) => {
                return Err(format!(
                    "无法安全比较当前 DKMS 版本 {} 与目标版本 {}，已停止",
                    cur, release
                ));
            }
        }
    }
    if installed_versions.iter().any(|v| v == &release) {
        let module_path = i915_module_path_for_kernel(target_kernel).unwrap_or_default();
        if is_i915_sriov_dkms_module_path(&module_path) {
            println!("已检测并复用 i915-sriov-dkms {}：{}", release, module_path);
            return Ok(release);
        }
    }
    if !installed_pkg.is_empty() {
        match compare_dotted_versions(&installed_pkg, &release) {
            Ok(Ordering::Greater) => {
                return Err(format!(
                    "已安装软件包 {} 比目标版本 {} 更新；为避免降级，已停止，请先更新 PVESail",
                    installed_pkg, release
                ));
            }
            Ok(_) => {}
            Err(_) => {
                return Err(format!(
                    "无法安全比较已安装软件包版本 {} 与目标版本 {}，已停止",
                    installed_pkg, release
                ));
            }
        }
    }
    check_other_dkms_kernels(&dkms, target_kernel, &release)?;
    let headers_path = format!("/lib/modules/{}/build", target_kernel);
    let headers_present = Path::new(&headers_path).exists();
    let existing_note = if installed_versions.is_empty() && installed_pkg.is_empty() {
        "未检测到".to_string()
    } else {
        let mut parts = Vec::new();
        if !installed_versions.is_empty() {
            parts.push(format!("目标内核 DKMS {}", installed_versions.join(", ")));
        }
        if !installed_pkg.is_empty() {
            parts.push(format!("软件包 {}", installed_pkg));
        }
        parts.join("；")
    };
    let headers_note = if headers_present {
        "已存在".to_string()
    } else {
        format!("缺失，将安装 proxmox-headers-{}", target_kernel)
    };
    let summary = format!(
        "检测结果：\n- Intel PF：{} 8086:{} ({})\n- 目标内核：{}\n- 目标 headers：{}\n- Secure Boot：disabled\n- 目标 SR-IOV DKMS：{}\n- 将安装的上游固定版本：{}\n- 官方资产 SHA256：{}\n\n将安装构建依赖，只从 strongtz/i915-sriov-dkms 官方 GitHub release 下载并校验精确包。安装会替换目标内核的 i915/xe DKMS 模块；构建或验证失败时不会写启动参数。继续？",
        pf.bdf, pf.device_id, platform, target_kernel, headers_note, existing_note, release, sha
    );
    if !a.confirm(&summary) {
        return Err(ERR_CANCELLED.to_string());
    }
    run_live("apt-get", &["update"], &[]).map_err(|e| format!("更新软件包索引失败，未安装 DKMS：{}", e))?;
    let mut args: Vec<&str> = vec!["install", "-y", "build-essential"];
    if !dkms_installed {
        args.push("dkms");
    }
    let headers_pkg = format!("proxmox-headers-{}", target_kernel);
    if !headers_present {
        args.push(headers_pkg.as_str());
    }
    run_live("apt-get", &args, &[("DEBIAN_FRONTEND", "noninteractive")])
        .map_err(|e| format!("安装 DKMS 构建依赖或目标内核 headers 失败，未写启动参数：{}", e))?;
    if !Path::new(&headers_path).exists() {
        return Err(format!("安装后仍缺少目标内核 headers：{}；未写启动参数", headers_path));
    }
    let tmp_dir = Path::new("/var/lib/pvesail/tmp");
    fs::create_dir_all(tmp_dir).map_err(|e| format!("创建临时目录失败：{}", e))?;
    let _ = fs::set_permissions(tmp_dir, fs::Permissions::from_mode(0o700));
    let deb_path = tmp_dir
        .join(format!(
            "i915-sriov-dkms-{}-{}-{}.deb",
            std::process::id(),
            now_stamp_with_nanos(),
            release
        ))
        .to_string_lossy()
        .into_owned();
    let file_name = format!("i915-sriov-dkms_{}_amd64.deb", release);
    println!("正在从官方 release 下载 {}...", file_name);
    let url = format!(
        "https://github.com/strongtz/i915-sriov-dkms/releases/download/{}/{}",
        release, file_name
    );
    download_file_limited(&url, &deb_path, 32 * 1024 * 1024)
        .map_err(|e| format!("下载官方 DKMS 包失败，未写启动参数：{}", e))?;
    let actual = file_sha256(&deb_path).unwrap_or_default();
    if !actual.eq_ignore_ascii_case(&sha) {
        let _ = fs::remove_file(&deb_path);
        return Err(format!("官方资产 SHA256 不匹配，期望 {}，实际 {}；已停止", sha, actual));
    }
    if let Err(e) = validate_i915_sriov_deb(&deb_path, &release) {
        let _ = fs::remove_file(&deb_path);
        return Err(format!("{}，未写启动参数", e));
    }
    let res = run_live("dpkg", &["-i", &deb_path], &[]);
    let _ = fs::remove_file(&deb_path);
    if let Err(e) = res {
        return Err(format!("DKMS 软件包安装或构建失败，未写启动参数：{}", e));
    }
    let status_after = run_combined("dkms", &["status"])
        .map_err(|e| format!("DKMS 软件包安装或构建失败，未写启动参数：{}", e))?;
    let versions_after = i915_sriov_dkms_installed_versions_for_kernel(&status_after, target_kernel);
    if !versions_after.iter().any(|v| v == &release) {
        run_live(
            "dkms",
            &["install", "-k", target_kernel, &format!("i915-sriov-dkms/{}", release)],
            &[],
        )
        .map_err(|e| format!("目标内核 DKMS 构建未达到 installed 状态，未写启动参数：{}", e))?;
    }
    run_live("depmod", &["-a"], &[])
        .map_err(|e| format!("刷新目标内核模块依赖失败，未写启动参数：{}", e))?;
    let final_status = run_combined("dkms", &["status"])
        .map_err(|e| format!("刷新目标内核模块依赖失败，未写启动参数：{}", e))?;
    let final_versions = i915_sriov_dkms_installed_versions_for_kernel(&final_status, target_kernel);
    if !final_versions.iter().any(|v| v == &release) {
        return Err(format!(
            "安装后未检测到 i915-sriov-dkms/{} 对目标内核 {} 为 installed；未写启动参数",
            release, target_kernel
        ));
    }
    let module_path = i915_module_path_for_kernel(target_kernel).unwrap_or_else(|_| "unknown".to_string());
    if !is_i915_sriov_dkms_module_path(&module_path) {
        return Err(format!(
            "DKMS 状态已安装，但 modinfo 未指向 updates 中的 i915 模块（{}）；未写启动参数",
            module_path
        ));
    }
    write_state_event(
        "passthrough-i915-sriov-dkms-installed",
        &format!("release={},kernel={},pf={}", release, target_kernel, pf.bdf),
    );
    println!("i915-sriov-dkms {} 已为目标内核安装并验证：{}", release, target_kernel);
    let _ = vf_count;
    Ok(release)
}

fn select_intel_gpu_bdf() -> Result<String, String> {
    for (bdf, _line) in lspci_gpu_bdfs() {
        if let Ok((vendor, _)) = pci_vendor_and_class(&bdf) {
            if vendor == "8086" {
                return Ok(bdf);
            }
        }
    }
    Err("未检测到 Intel 核显（vendor=8086）".to_string())
}

#[allow(dead_code)]
fn select_amd_gpu_bdf() -> Result<String, String> {
    for (bdf, _line) in lspci_gpu_bdfs() {
        if let Ok((vendor, _)) = pci_vendor_and_class(&bdf) {
            if vendor == "1002" {
                return Ok(bdf);
            }
        }
    }
    Err("未检测到 AMD 显示控制器（vendor=1002）".to_string())
}

fn require_no_managed_whole_gpu() -> Result<(), String> {
    let st = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    if st.whole_gpu.is_some() || Path::new(WHOLE_GPU_CONF).exists() {
        return Err("存在整卡 VFIO 配置，请先使用“撤销整卡 VFIO”，重启后再切换核显模式".to_string());
    }
    Ok(())
}

pub fn iommu_args_for(arch: &str, cpuinfo: &str) -> String {
    if arch == "arm64" {
        return "iommu.passthrough=1".to_string();
    }
    if cpuinfo.contains("GenuineIntel") {
        "intel_iommu=on iommu=pt".to_string()
    } else if cpuinfo.contains("AuthenticAMD") {
        "amd_iommu=on iommu=pt".to_string()
    } else {
        "iommu=pt".to_string()
    }
}

pub fn iommu_args() -> String {
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    iommu_args_for(&crate::util::host_arch(), &cpuinfo)
}

fn grub_default_kernel_args(path: &str) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let re = Regex::new(r#"(?m)^GRUB_CMDLINE_LINUX_DEFAULT="([^"]*)""#).unwrap();
    re.captures(&text)
        .map(|m| m[1].trim().to_string())
        .unwrap_or_default()
}

fn next_boot_kernel_from_grub(grub_cfg: &str) -> String {
    let complex = Regex::new(r"(?m)^\s*(if|submenu|load_env)\b").unwrap();
    if complex.is_match(grub_cfg) {
        // Still try a simple best-effort parse below.
    }
    let default_re = Regex::new(r"(?m)^\s*set\s+default=(.+)$").unwrap();
    let mut default_val = String::new();
    for m in default_re.captures_iter(grub_cfg) {
        default_val = m[1].trim().trim_matches(|c| c == '"' || c == '\'').to_string();
    }
    let entry_re = Regex::new(r#"(?ms)^\s*menuentry\s+['"]([^'"]+)['"][^\n]*\{\n(.*?)^\s*\}"#).unwrap();
    let entries: Vec<(String, String)> = entry_re
        .captures_iter(grub_cfg)
        .map(|m| (m[1].to_string(), m[2].to_string()))
        .collect();
    let kernel_re = Regex::new(r"(?m)^\s*linux(?:efi)?\s+/(?:boot/)?vmlinuz-([a-zA-Z0-9.+_-]+)\s").unwrap();
    if entries.is_empty() {
        return String::new();
    }
    let selected_body = if !default_val.is_empty()
        && !default_val.contains('$')
        && !default_val.contains('>')
        && !default_val.contains('{')
        && !default_val.contains('}')
    {
        if let Ok(idx) = default_val.parse::<usize>() {
            entries.get(idx).map(|e| e.1.clone())
        } else {
            entries
                .iter()
                .find(|(title, _)| title == &default_val)
                .map(|e| e.1.clone())
        }
    } else {
        None
    };
    let body = selected_body.unwrap_or_else(|| entries[0].1.clone());
    kernel_re
        .captures(&body)
        .map(|m| m[1].to_string())
        .unwrap_or_default()
}

fn detected_next_boot_kernel() -> String {
    let mut saved = String::new();
    if Path::new("/sys/firmware/efi").exists() {
        let env = fs::read_to_string("/boot/grub/grubenv").unwrap_or_default();
        for line in env.lines() {
            let line = line.trim();
            if let Some(v) = line.strip_prefix("next_entry=") {
                if !v.is_empty() {
                    saved = v.to_string();
                }
            } else if saved.is_empty() {
                if let Some(v) = line.strip_prefix("saved_entry=") {
                    saved = v.to_string();
                }
            }
        }
    }
    let grub_cfg = fs::read_to_string("/boot/grub/grub.cfg").unwrap_or_default();
    if saved.matches('-').count() >= 1 && saved.contains("pve") && !grub_cfg.is_empty() {
        return saved;
    }
    next_boot_kernel_from_grub(&grub_cfg)
}

fn installed_pve_kernels() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir("/boot") {
        let re = Regex::new(r"^[0-9][a-zA-Z0-9.+_-]*-pve$").unwrap();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(k) = name.strip_prefix("vmlinuz-") {
                if re.is_match(k) {
                    out.push(k.to_string());
                }
            }
        }
    }
    out.sort();
    out
}

fn select_target_boot_kernel(a: &mut App) -> Result<String, String> {
    let installed = installed_pve_kernels();
    if installed.is_empty() {
        return Err("未找到已安装的 PVE 内核，未修改配置".to_string());
    }
    let pbt = if crate::util::look_path("proxmox-boot-tool").is_some() {
        command_output("proxmox-boot-tool", &["kernel", "list"])
    } else {
        String::new()
    };
    let detected = detected_next_boot_kernel();
    let pbt_note = if pbt.trim().is_empty() { "无法可靠自动确定" } else { pbt.trim() };
    let detected_note = if detected.trim().is_empty() { "无法可靠自动确定" } else { detected.trim() };
    let info = format!(
        "已安装：\n{}\n\n启动器记录：\n{}\n简单 GRUB 解析结果：{}\n请核对 GRUB/EFI 的固定及单次启动项；当前运行内核不代表下次内核。",
        installed.join("\n"),
        pbt_note,
        detected_note
    );
    a.show_text("目标启动内核", &info);
    let input = a.prompt("请输入实际计划启动的完整内核版本（不自动切换启动项；回车取消）");
    let input = input.trim();
    if input.is_empty() {
        return Ok(String::new());
    }
    let re = Regex::new(r"^[0-9][a-zA-Z0-9.+_-]*-pve$").unwrap();
    if !re.is_match(input) || !installed.iter().any(|k| k == input) {
        return Err("所选版本不是已安装的 PVE 内核".to_string());
    }
    Ok(input.to_string())
}

fn grub_kernel_line_has_args(grub_cfg: &str, kernel: &str, args: &[String]) -> bool {
    let kernel_re = Regex::new(&format!(
        r"(?m)^\s*linux(?:efi)?\s+/(?:boot/)?vmlinuz-{}\s",
        regex::escape(kernel)
    ))
    .unwrap();
    for line in grub_cfg.lines() {
        if kernel_re.is_match(line) {
            return args.iter().all(|a| line.split_whitespace().any(|w| w == a));
        }
    }
    false
}

fn set_grub_kernel_args(path: &str, args: &[String]) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let re = Regex::new(r#"(?m)^GRUB_CMDLINE_LINUX_DEFAULT="([^"]*)""#).unwrap();
    let new_text = re
        .replace_all(&text, |caps: &regex::Captures| {
            let mut parts: Vec<String> = caps[1]
                .split_whitespace()
                .filter(|w| {
                    !w.starts_with("i915.enable_guc=")
                        && !w.starts_with("i915.max_vfs=")
                        && *w != "module_blacklist=xe"
                })
                .map(|s| s.to_string())
                .collect();
            for a in args {
                if !parts.iter().any(|p| p == a) {
                    parts.push(a.clone());
                }
            }
            format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{}\"", parts.join(" "))
        })
        .into_owned();
    let final_text = if new_text == text && !re.is_match(&text) {
        format!("{}\nGRUB_CMDLINE_LINUX_DEFAULT=\"{}\"\n", text.trim_end_matches('\n'), args.join(" "))
    } else {
        new_text
    };
    write_file_atomic(path, final_text.as_bytes(), 0o644)
}

fn set_kernel_cmdline_args(path: &str, args: &[String]) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut parts: Vec<String> = text
        .split_whitespace()
        .filter(|w| {
            !w.starts_with("i915.enable_guc=")
                && !w.starts_with("i915.max_vfs=")
                && *w != "module_blacklist=xe"
        })
        .map(|s| s.to_string())
        .collect();
    for a in args {
        if !parts.iter().any(|p| p == a) {
            parts.push(a.clone());
        }
    }
    let mut content = parts.join(" ");
    content.push('\n');
    write_file_atomic(path, content.as_bytes(), 0o644)
}

fn ensure_modules_checked(path: &str, modules: &[&str]) -> Result<(), String> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    for m in modules {
        if !lines.iter().any(|l| l == m) {
            lines.push((*m).to_string());
        }
    }
    let content = format!("{}\n", lines.join("\n"));
    write_file_atomic(path, content.as_bytes(), 0o644)
}

fn refresh_passthrough_boot_files(kernel: &str) -> Result<(), String> {
    if kernel.trim().is_empty() {
        return Err("目标启动内核为空".to_string());
    }
    run_live("update-initramfs", &["-u", "-k", kernel], &[])
        .map_err(|e| format!("刷新 {} initramfs 失败：{}", kernel, e))?;
    if Path::new(GRUB).exists() {
        run_live("update-grub", &[], &[]).map_err(|e| format!("更新 GRUB 失败：{}", e))?;
    }
    if crate::util::look_path("proxmox-boot-tool").is_some() {
        run_live("proxmox-boot-tool", &["refresh"], &[])
            .map_err(|e| format!("刷新 Proxmox Boot Tool 失败：{}", e))?;
    }
    Ok(())
}

pub fn enable_iommu(a: &mut App) -> Result<(), String> {
    require_no_managed_whole_gpu()?;
    let st = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    if st.mode.contains("sriov") || st.pf.contains("sriov") || st.stage.contains("sriov") {
        return Err("检测到 PVESail 管理的 SR-IOV 状态；请从直通菜单显式执行“停用 SR-IOV”，高手推荐不会暗中拆除 VF".to_string());
    }
    let args = iommu_args();
    let words: Vec<String> = args.split_whitespace().map(|s| s.to_string()).collect();
    let cleanup = if crate::util::host_arch() == "amd64" {
        "，清理旧 i915 SR-IOV 启动参数"
    } else {
        "（arm64 SMMU 由固件/ACPI 启用，无需 intel_iommu/amd_iommu）"
    };
    if !a.confirm(&format!(
        "将写入纯 IOMMU/VFIO 基础参数：{}，{}并向 /etc/modules 加入 vfio 模块。该操作需要重启后生效，继续？",
        words.join(" "),
        cleanup
    )) {
        return Err(ERR_CANCELLED.to_string());
    }
    let kernel = select_target_boot_kernel(a)?;
    if kernel.is_empty() {
        return Err("目标启动内核为空，未修改配置".to_string());
    }
    let mut paths = vec![GRUB.to_string(), MODULES.to_string()];
    if Path::new(CMDLINE).exists() {
        paths.push(CMDLINE.to_string());
    }
    let backup = backup_files("passthrough-iommu-base", &paths)
        .map_err(|e| format!("IOMMU 配置失败（备份：未创建）：{}", e))?;
    let snapshots = capture_file_snapshots(&paths)?;
    let res = (|| -> Result<(), String> {
        if Path::new(GRUB).exists() {
            set_grub_kernel_args(GRUB, &words)?;
        }
        if Path::new(CMDLINE).exists() {
            set_kernel_cmdline_args(CMDLINE, &words)?;
        }
        ensure_modules_checked(MODULES, &["vfio", "vfio_iommu_type1", "vfio_pci"])?;
        refresh_passthrough_boot_files(&kernel)?;
        Ok(())
    })();
    if let Err(e) = res {
        let mut notes = Vec::new();
        if let Err(re) = restore_file_snapshots(&snapshots) {
            notes.push(format!("恢复文件快照失败：{}", re));
        }
        if let Err(be) = refresh_passthrough_boot_files(&kernel) {
            notes.push(format!("回滚刷新 initramfs/启动项失败：{}", be));
        }
        if notes.is_empty() {
            return Err(format!("IOMMU 配置失败（已回滚，备份：{}）：{}", backup, e));
        }
        return Err(format!(
            "IOMMU 配置失败（回滚不完整，请勿重启；{}；备份：{}）：{}",
            notes.join("；"),
            backup,
            e
        ));
    }
    write_state_event(
        "passthrough-iommu-base-reboot-required",
        &format!("kernel={},backup={}", kernel, backup),
    );
    a.message(&format!(
        "IOMMU/VFIO 基础配置已写入。备份：{}。目标启动内核：{}。请重启 PVE 后验证。",
        backup, kernel
    ));
    Ok(())
}

// ---- Intel whole-GPU VFIO ----

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct WholeGpuCandidate {
    bdf: String,
    device_id: String,
}

fn whole_gpu_managed_config(device_id: &str) -> Result<String, String> {
    let text = fs::read_to_string(WHOLE_GPU_CONF)
        .map_err(|_| "整卡 VFIO 状态存在，但管理配置已丢失，请先核对备份".to_string())?;
    let expected = format!(
        "# Managed by PVESail: Intel whole-GPU VFIO.\noptions vfio-pci ids=8086:{}\nsoftdep i915 pre: vfio-pci\nsoftdep xe pre: vfio-pci\nblacklist i915\nblacklist xe\n",
        device_id
    );
    if text.trim() != expected.trim() {
        return Err("整卡 VFIO 配置已被外部修改或没有匹配的管理状态，拒绝覆盖/删除".to_string());
    }
    Ok(text)
}

fn whole_gpu_candidate(bdf: &str) -> Result<WholeGpuCandidate, String> {
    if !valid_bdf(bdf) {
        return Err("PCI BDF 格式不正确".to_string());
    }
    let base = format!("/sys/bus/pci/devices/{}", bdf);
    let vendor = read_trim(&format!("{}/vendor", base)).to_lowercase();
    let class = read_trim(&format!("{}/class", base)).to_lowercase();
    if vendor.trim_start_matches("0x") != "8086" || !class.trim_start_matches("0x").starts_with("03") {
        return Err("自动整卡 VFIO 配置当前仅支持 Intel 显示控制器".to_string());
    }
    if Path::new(&format!("{}/physfn", base)).exists() {
        return Err("请选择整张 GPU（PF），不能选择 SR-IOV VF".to_string());
    }
    if let Ok(n) = fs::read_to_string(format!("{}/sriov_numvfs", base)) {
        if n.trim() != "0" {
            return Err("设备仍启用了 VF，请先停用 SR-IOV".to_string());
        }
    }
    let device = read_trim(&format!("{}/device", base)).to_lowercase();
    let device_id = device.trim_start_matches("0x").to_string();
    let re_dev = Regex::new(r"^[0-9a-f]{4}$").unwrap();
    if !re_dev.is_match(&device_id) {
        return Err("无法读取有效 Intel PCI device ID".to_string());
    }
    if let Ok(rd) = fs::read_dir("/sys/bus/pci/devices") {
        for e in rd.flatten() {
            let other = e.file_name().to_string_lossy().into_owned();
            if other == bdf {
                continue;
            }
            if e.path().join("physfn").exists() {
                continue;
            }
            let ov = read_trim(&e.path().join("vendor").to_string_lossy()).to_lowercase();
            if ov.trim_start_matches("0x") != "8086" {
                continue;
            }
            let oc = read_trim(&e.path().join("class").to_string_lossy()).to_lowercase();
            let od = read_trim(&e.path().join("device").to_string_lossy())
                .to_lowercase()
                .trim_start_matches("0x")
                .to_string();
            if oc.trim_start_matches("0x").starts_with("03") || od == device_id {
                return Err(format!(
                    "检测到其他 Intel 显示控制器或相同 PCI ID 设备 {}；自动绑定会影响其他设备，请使用针对设备的手动配置",
                    other
                ));
            }
        }
    }
    Ok(WholeGpuCandidate { bdf: bdf.to_string(), device_id })
}

fn validate_whole_gpu_vfio_options(device_id: &str, text: &str) -> Result<(), String> {
    let target = format!("8086:{}", device_id.to_lowercase());
    for line in uncommented_lines(text) {
        let norm = line.replace('_', "-");
        for tok in norm.split_whitespace() {
            if tok.starts_with("vfio-pci.ids=") || tok.starts_with("vfio_pci.ids=") {
                let ids = tok.split('=').nth(1).unwrap_or("");
                if ids.split(',').all(|x| x.trim().to_lowercase() == target) {
                    continue;
                }
                return Err("启动参数已有其他 vfio-pci.ids，拒绝覆盖现有直通配置".to_string());
            }
        }
        let lower = norm.to_lowercase();
        if lower.contains("8086:") && lower.contains("vfio") && !lower.contains(&target) {
            return Err("已有其他 vfio-pci ids 配置，自动配置可能覆盖其他设备绑定，请先核对现有直通配置".to_string());
        }
    }
    Ok(())
}

fn active_host_pci_lines(text: &str) -> Vec<String> {
    let re = Regex::new(r"^hostpci[0-9]+\s*:").unwrap();
    let mut out = Vec::new();
    for line in text.split('\n') {
        let trimmed = line.trim();
        if !re.is_match(trimmed) {
            continue;
        }
        let value = trimmed.split_once(':').map(|(_, v)| v.trim()).unwrap_or("");
        if value.eq_ignore_ascii_case("pending") {
            continue;
        }
        out.push(trimmed.to_string());
    }
    out
}

fn whole_gpu_vm_conflicts(pf: &str, device_id: &str) -> Result<(), String> {
    let rd = fs::read_dir("/etc/pve/qemu-server")
        .map_err(|e| format!("无法核对 VM PCI 分配：{}", e))?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".conf") {
            continue;
        }
        let vmid = name.trim_end_matches(".conf");
        let text = fs::read_to_string(e.path())
            .map_err(|err| format!("无法读取 VM {}：{}", vmid, err))?;
        for line in active_host_pci_lines(&text) {
            if line.contains("mapping=") {
                return Err(format!(
                    "VM {} 使用 PCI 资源映射，需先确认映射不包含目标核显；自动配置已停止",
                    vmid
                ));
            }
            if text_references_host_pci(&line, pf, device_id) {
                return Err(format!(
                    "VM {} 已分配目标核显，请先停止该 VM 并通过向导卸载对应 hostpci",
                    vmid
                ));
            }
        }
    }
    Ok(())
}

fn whole_gpu_file_paths() -> Vec<String> {
    // Always include PASSTHROUGH_STATE_PATH so a first-time rollback removes a newly created state file.
    let mut paths = vec![
        WHOLE_GPU_CONF.to_string(),
        MODULES.to_string(),
        PASSTHROUGH_STATE_PATH.to_string(),
    ];
    for p in [GRUB, CMDLINE] {
        if Path::new(p).exists() {
            paths.push(p.to_string());
        }
    }
    paths
}

fn boot_file_transaction<F>(
    reason: &str,
    paths: &[String],
    rollback_kernel: &str,
    mutate: F,
) -> Result<String, String>
where
    F: FnOnce() -> Result<(), String>,
{
    for p in paths {
        if let Ok(md) = fs::symlink_metadata(p) {
            if md.file_type().is_symlink() || !md.is_file() {
                return Err(format!("配置路径不是普通文件，拒绝替换：{}", p));
            }
        }
    }
    let snapshots = capture_file_snapshots(paths)?;
    let backup_dir = Path::new("/var/lib/pvesail/backups").join(format!(
        "{}-{}-{}",
        now_stamp_with_nanos(),
        reason,
        std::process::id()
    ));
    fs::create_dir_all(&backup_dir).map_err(|e| e.to_string())?;
    let manifest = serde_json::json!({
        "Version": 1,
        "Reason": reason,
        "Snapshots": snapshots,
    });
    let mut data = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    data.push(b'\n');
    write_file_atomic(&backup_dir.join("snapshot.json").to_string_lossy(), &data, 0o644)
        .map_err(|e| format!("备份失败：{}", e))?;
    if let Err(e) = mutate() {
        let mut rb_errs = Vec::new();
        if let Err(re) = restore_file_snapshots(&snapshots) {
            rb_errs.push(re);
        }
        if !rollback_kernel.trim().is_empty() {
            if let Err(be) = refresh_passthrough_boot_files(rollback_kernel) {
                rb_errs.push(format!("回滚刷新 initramfs/启动项失败：{}", be));
            }
        }
        if rb_errs.is_empty() {
            return Err(format!("{}，已回滚，备份 {}", e, backup_dir.to_string_lossy()));
        }
        return Err(format!(
            "{}；回滚未完整成功，请勿重启，备份：{}（{}）",
            e,
            backup_dir.to_string_lossy(),
            rb_errs.join("；")
        ));
    }
    Ok(backup_dir.to_string_lossy().into_owned())
}

fn write_whole_gpu_preparation(
    state: &mut crate::state::PassthroughState,
    device_id: &str,
    pf: &str,
    boot_id: &str,
) -> Result<(), String> {
    if pf.is_empty() {
        return Err("缺少整卡目标设备".to_string());
    }
    let content = format!(
        "# Managed by PVESail: Intel whole-GPU VFIO.\noptions vfio-pci ids=8086:{}\nsoftdep i915 pre: vfio-pci\nsoftdep xe pre: vfio-pci\nblacklist i915\nblacklist xe\n",
        device_id
    );
    write_file_atomic(WHOLE_GPU_CONF, content.as_bytes(), 0o644)?;
    ensure_modules_checked(MODULES, &["vfio", "vfio_iommu_type1", "vfio_pci"])?;
    let words: Vec<String> = iommu_args().split_whitespace().map(|s| s.to_string()).collect();
    if Path::new(GRUB).exists() {
        set_grub_kernel_args(GRUB, &words)?;
    }
    if Path::new(CMDLINE).exists() {
        set_kernel_cmdline_args(CMDLINE, &words)?;
    }
    state.version = 1;
    state.mode = "whole-gpu".to_string();
    state.stage = "reboot-required".to_string();
    state.pf = pf.to_string();
    state.device_id = device_id.to_string();
    state.whole_gpu = Some(WholeGpuConfig {
        bdf: pf.to_string(),
        device_id: device_id.to_string(),
        boot_id: boot_id.to_string(),
    });
    state.updated_at = now_rfc3339();
    save_passthrough_state(PASSTHROUGH_STATE_PATH, state)
}

fn remove_whole_gpu_preparation(state: &mut crate::state::PassthroughState) -> Result<(), String> {
    let _ = fs::remove_file(WHOLE_GPU_CONF);
    state.whole_gpu = None;
    if state.mode == "whole-gpu" {
        state.mode = "host".to_string();
    }
    state.stage = "reboot-required".to_string();
    state.updated_at = now_rfc3339();
    save_passthrough_state(PASSTHROUGH_STATE_PATH, state)
}

fn whole_gpu_ready_at(pf: &str) -> Result<(), String> {
    let base = format!("/sys/bus/pci/devices/{}", pf);
    if let Ok(n) = fs::read_to_string(format!("{}/sriov_numvfs", base)) {
        if n.trim() != "0" {
            return Err(format!("整卡 {} 仍创建了 VF，请先停用 SR-IOV", pf));
        }
    }
    let driver = fs::read_link(format!("{}/driver", base))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "未绑定".to_string());
    if driver != "vfio-pci" {
        return Err(format!(
            "整卡 {} 当前驱动为 {}，尚未绑定 vfio-pci。Intel 核显请返回“系统 IOMMU / 核显模式配置”→“配置 Intel 整卡 VFIO 直通”，完成后重启 PVE，再运行“验证整卡 VFIO 状态”",
            pf, driver
        ));
    }
    if !Path::new(&format!("{}/iommu_group", base)).exists() {
        return Err(format!("整卡 {} 没有 IOMMU group", pf));
    }
    Ok(())
}

fn verify_whole_gpu(
    state: &crate::state::PassthroughState,
    boot_id: &str,
    config_text: &str,
) -> Result<(), String> {
    let Some(cfg) = state.whole_gpu.as_ref() else {
        return Err("尚未通过工具配置 Intel 整卡 VFIO".to_string());
    };
    let candidate = whole_gpu_candidate(&cfg.bdf)?;
    if candidate.device_id != cfg.device_id {
        return Err("目标设备 PCI ID 已改变，请重新核对设备".to_string());
    }
    let expected = format!(
        "# Managed by PVESail: Intel whole-GPU VFIO.\noptions vfio-pci ids=8086:{}\nsoftdep i915 pre: vfio-pci\nsoftdep xe pre: vfio-pci\nblacklist i915\nblacklist xe\n",
        cfg.device_id
    );
    if config_text.trim() != expected.trim() {
        return Err("整卡 VFIO 配置丢失或已被修改，请重新核对配置".to_string());
    }
    if cfg.boot_id == boot_id {
        return Err("整卡 VFIO 配置尚未通过重启验证，请重启 PVE 宿主机（不是仅重启 VM）".to_string());
    }
    whole_gpu_ready_at(&cfg.bdf)
}

fn whole_gpu_ready_for_assignment() -> Result<(), String> {
    let state = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    let Some(cfg) = state.whole_gpu.as_ref() else {
        return Err("尚未通过工具配置 Intel 整卡 VFIO".to_string());
    };
    let boot_id = read_trim("/proc/sys/kernel/random/boot_id");
    let config = read_trim(WHOLE_GPU_CONF);
    verify_whole_gpu(&state, &boot_id, &config)?;
    whole_gpu_ready_at(&cfg.bdf)
}

pub fn configure_intel_whole_gpu(a: &mut App) -> Result<(), String> {
    crate::util::require_amd64("Intel 整卡 VFIO 直通")?;
    let mut state = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    if let Some(cfg) = state.whole_gpu.as_ref() {
        if whole_gpu_managed_config(&cfg.device_id).is_ok() {
            return Err("请先撤销已管理设备的整卡 VFIO 配置".to_string());
        }
    }
    if Path::new(SRIOV_SYSFS).exists() || Path::new(SRIOV_UDEV).exists() {
        return Err("请先在核显模式菜单中停用 SR-IOV，并重启 PVE 后再配置整卡 VFIO".to_string());
    }
    let lspci = command_output("lspci", &["-nnk"]);
    a.show_text("PCI 显示设备", &lspci);
    let input = a.prompt("请输入要整卡直通的 Intel GPU BDF，例如 0000:00:02.0；回车取消");
    let input = input.trim();
    if input.is_empty() {
        return Ok(());
    }
    let bdf = normalize_bdf(input).map_err(|_| "PCI BDF 格式不正确".to_string())?;
    let candidate = whole_gpu_candidate(&bdf)?;
    whole_gpu_vm_conflicts(&bdf, &candidate.device_id)?;
    let modprobe = run_combined("modprobe", &["--showconfig"])
        .map_err(|e| format!("无法核对已有 VFIO 配置：{}", e))?;
    let cmdline_text = format!(
        "{}\n{}\n{}\n{}",
        read_trim("/proc/cmdline"),
        grub_default_kernel_args(GRUB),
        read_trim(CMDLINE),
        modprobe
    );
    validate_whole_gpu_vfio_options(&candidate.device_id, &cmdline_text)?;
    let boot_id = read_trim("/proc/sys/kernel/random/boot_id");
    let kernel = select_target_boot_kernel(a)?;
    if boot_id.is_empty() || kernel.is_empty() {
        return Err("无法确定当前启动 ID 或下次启动内核，未修改配置".to_string());
    }
    if !Path::new(GRUB).exists() && !Path::new(CMDLINE).exists() {
        return Err("未找到支持的启动配置，未修改系统".to_string());
    }
    if !a.confirm(&format!(
        "将配置 {} [8086:{}] 为整卡 VFIO：\n- 禁用宿主机 i915/xe，开机绑定 vfio-pci；不会安装 DKMS。\n- 这张核显的宿主机本地显示、LXC/宿主机转码将不可用，请先停止相关使用。\n- 确认可通过 PVE Web/SSH 管理；下次内核 {}，备份后刷新所有已安装内核的 initramfs 与启动配置。\n- 可通过“撤销整卡 VFIO”恢复宿主机驱动。\n\n继续？",
        bdf, candidate.device_id, kernel
    )) {
        return Err(ERR_CANCELLED.to_string());
    }
    let paths = whole_gpu_file_paths();
    let backup = boot_file_transaction("whole-gpu", &paths, &kernel, || {
        write_whole_gpu_preparation(&mut state, &candidate.device_id, &bdf, &boot_id)?;
        refresh_passthrough_boot_files(&kernel)?;
        Ok(())
    })?;
    a.message(&format!(
        "整卡 VFIO 配置已写入，尚未验证生效。\n设备：{}\n备份：{}\n\n请重启 PVE → 核显模式菜单“验证整卡 VFIO 状态” → VM GPU 向导“分配整张 GPU”。",
        bdf, backup
    ));
    Ok(())
}

pub fn verify_intel_whole_gpu(a: &mut App) -> Result<(), String> {
    crate::util::require_amd64("Intel 整卡 VFIO 验证")?;
    let mut state = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    let boot_id = read_trim("/proc/sys/kernel/random/boot_id");
    let config = read_trim(WHOLE_GPU_CONF);
    match verify_whole_gpu(&state, &boot_id, &config) {
        Ok(()) => {
            // Preserve cfg.boot_id (the boot_id at configuration time) so subsequent checks
            // in this same post-reboot session keep seeing boot_id != cfg.boot_id.
            state.stage = "verified".to_string();
            state.updated_at = now_rfc3339();
            save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut state)?;
            let bdf = state.whole_gpu.as_ref().map(|c| c.bdf.clone()).unwrap_or_default();
            a.message(&format!(
                "整卡 VFIO 验证通过：{}，驱动 vfio-pci，有 IOMMU group，未创建 VF。\n现在可进入 VM GPU 向导分配整张 GPU。",
                bdf
            ));
            Ok(())
        }
        Err(e) => {
            state.stage = "not-ready".to_string();
            state.updated_at = now_rfc3339();
            let _ = save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut state);
            Err(e)
        }
    }
}

pub fn disable_intel_whole_gpu(a: &mut App) -> Result<(), String> {
    crate::util::require_amd64("Intel 整卡 VFIO 撤销")?;
    let mut state = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    let Some(cfg) = state.whole_gpu.clone() else {
        return Err("没有工具管理的整卡 VFIO 配置".to_string());
    };
    let _ = whole_gpu_managed_config(&cfg.device_id)?;
    whole_gpu_vm_conflicts(&cfg.bdf, &cfg.device_id)?;
    let kernel = select_target_boot_kernel(a)?;
    if kernel.is_empty() {
        return Err("无法确定下次启动内核".to_string());
    }
    if !a.confirm("撤销本工具的整卡 VFIO 绑定及 i915/xe 黑名单，保留通用 IOMMU/VFIO 模块。\n将备份并刷新启动配置，重启 PVE 后恢复宿主机驱动；外部手工直通配置需另行检查。继续？") {
        return Err(ERR_CANCELLED.to_string());
    }
    let paths = whole_gpu_file_paths();
    let backup = boot_file_transaction("whole-gpu", &paths, &kernel, || {
        remove_whole_gpu_preparation(&mut state)?;
        refresh_passthrough_boot_files(&kernel)?;
        Ok(())
    })?;
    a.message(&format!(
        "已撤销本工具的整卡 VFIO 配置。备份：{}\n请重启 PVE 后检查 lspci -nnk，确认 Intel GPU 已恢复 i915/xe。",
        backup
    ));
    Ok(())
}

// ---- Whole-GPU ROM validation ----

fn validate_whole_gpu_rom_data(data: &[u8], vendor: u16, device: u16) -> Result<(), String> {
    if data.len() < 512 || data.len() > 8 * 1024 * 1024 {
        return Err("ROM 大小必须为 512 字节至 8 MiB".to_string());
    }
    let mut off = 0usize;
    let mut found = false;
    while off < data.len() {
        if off + 0x1a > data.len() || data[off] != 0x55 || data[off + 1] != 0xaa {
            return Err("缺少 PCI Option ROM 55AA 头".to_string());
        }
        let pcir_off = u16::from_le_bytes([data[off + 0x18], data[off + 0x19]]) as usize;
        let pcir = off + pcir_off;
        if pcir + 0x18 > data.len() || &data[pcir..pcir + 4] != b"PCIR" {
            return Err("ROM PCIR 结构无效".to_string());
        }
        let image_len = (u16::from_le_bytes([data[pcir + 0x10], data[pcir + 0x11]]) as usize) * 512;
        if image_len == 0 || off + image_len > data.len() || off + image_len < pcir + 0x18 {
            return Err("ROM 镜像长度无效".to_string());
        }
        let v = u16::from_le_bytes([data[pcir + 4], data[pcir + 5]]);
        let d = u16::from_le_bytes([data[pcir + 6], data[pcir + 7]]);
        if v == vendor && d == device {
            found = true;
        }
        let code_type = data[pcir + 0x15];
        if code_type & 0x80 != 0 {
            if found {
                return Ok(());
            }
            return Err(format!("ROM PCI ID 不匹配目标 {:04x}:{:04x}", vendor, device));
        }
        off += image_len;
    }
    Err("ROM 镜像链没有结束标记".to_string())
}

fn validate_whole_gpu_rom_at(
    dir: &str,
    path: &str,
    sha: &str,
    vendor: u16,
    device: u16,
) -> Result<(), String> {
    let clean_path = Path::new(path).canonicalize().map_err(|e| e.to_string())?;
    let clean_dir = Path::new(dir).canonicalize().map_err(|e| e.to_string())?;
    if clean_path.parent() != Some(clean_dir.as_path()) {
        return Err(format!("ROM 必须直接位于 {}", dir));
    }
    let base = clean_path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let name_re = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$").unwrap();
    if !name_re.is_match(&base) {
        return Err("ROM 文件名只允许字母、数字、点、下划线和连字符".to_string());
    }
    let md = fs::symlink_metadata(&clean_path).map_err(|e| e.to_string())?;
    if md.file_type().is_symlink() || !md.is_file() || md.permissions().mode() & 0o022 != 0 {
        return Err("ROM 必须为非组/全员可写的普通文件，禁止链接".to_string());
    }
    let sha_re = Regex::new(r"^[0-9a-fA-F]{64}$").unwrap();
    if !sha_re.is_match(sha) {
        return Err("必须输入可信来源提供的 ROM SHA-256".to_string());
    }
    let data = fs::read(&clean_path).map_err(|e| e.to_string())?;
    if !sha256_hex(&data).eq_ignore_ascii_case(sha) {
        return Err("ROM SHA-256 不匹配".to_string());
    }
    validate_whole_gpu_rom_data(&data, vendor, device)?;
    Ok(())
}

fn whole_gpu_rom_option(a: &mut App, bdf: &str) -> Result<String, String> {
    let path = a.prompt("可选：输入与目标 GPU 匹配的 /usr/share/kvm/*.rom 绝对路径；回车不添加 ROM（不要使用 Windows VF 的通用 GOP）");
    let path = path.trim();
    if path.is_empty() {
        return Ok(String::new());
    }
    let sha = a.prompt("请输入可信来源给出的 ROM SHA-256；无法确认来源/设备匹配时请取消");
    let base = format!("/sys/bus/pci/devices/{}", bdf);
    let vendor = u16::from_str_radix(read_trim(&format!("{}/vendor", base)).trim_start_matches("0x"), 16)
        .map_err(|_| "无法确认目标 GPU PCI ID".to_string())?;
    let device = u16::from_str_radix(read_trim(&format!("{}/device", base)).trim_start_matches("0x"), 16)
        .map_err(|_| "无法确认目标 GPU PCI ID".to_string())?;
    validate_whole_gpu_rom_at("/usr/share/kvm", path, sha.trim(), vendor, device)?;
    if !a.confirm(&format!(
        "ROM 文件、SHA-256 和 PCI ID 已通过校验；这不代表该硬件/固件组合已完成实机验证。确认使用 {}？",
        path
    )) {
        return Err(ERR_CANCELLED.to_string());
    }
    Ok(path.to_string())
}

// ---- Intel SR-IOV configure/status ----

fn vf_bdfs_for_pf(pf: &str) -> Result<Vec<String>, String> {
    let base = format!("/sys/bus/pci/devices/{}", pf);
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(&base) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with("virtfn") {
                continue;
            }
            if let Ok(target) = fs::read_link(e.path()) {
                if let Some(bdf) = target.file_name().map(|n| n.to_string_lossy().into_owned()) {
                    if valid_bdf(&bdf) {
                        out.push(bdf);
                    } else {
                        return Err(format!("无效 VF 地址：{}", bdf));
                    }
                }
            }
        }
    }
    if out.is_empty() {
        if let Ok(n) = fs::read_to_string(format!("{}/sriov_numvfs", base)) {
            if n.trim().parse::<i32>().unwrap_or(0) > 0 {
                return Err("无法确定待停用 VF 的地址范围，拒绝停用 SR-IOV".to_string());
            }
        }
    }
    out.sort();
    Ok(out)
}

fn require_unused_sriov_vfs(pf: &str) -> Result<(), String> {
    let vfs = vf_bdfs_for_pf(pf)?;
    for vf in vfs {
        let mut conflicts = Vec::new();
        if let Ok(rd) = fs::read_dir("/etc/pve/qemu-server") {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".conf") {
                    continue;
                }
                let text = fs::read_to_string(e.path()).unwrap_or_default();
                for line in active_host_pci_lines(&text) {
                    if line.to_lowercase().contains(&vf.to_lowercase()) {
                        conflicts.push(name.trim_end_matches(".conf").to_string());
                    }
                }
            }
        }
        if !conflicts.is_empty() {
            return Err(format!(
                "VF {} 已分配给 VM：{}，拒绝停用 SR-IOV",
                vf,
                conflicts.join("、")
            ));
        }
    }
    Ok(())
}

fn reserved_intel_vfs() -> Result<(), String> {
    let pf = select_intel_gpu_bdf().map_err(|_| "无法确定 Intel PF，拒绝停用 SR-IOV".to_string())?;
    require_unused_sriov_vfs(&pf)
}

pub fn configure_sriov(a: &mut App) -> Result<(), String> {
    crate::util::require_amd64("Intel 核显 SR-IOV")?;
    require_no_managed_whole_gpu()?;
    let target_kernel = select_target_boot_kernel(a)?;
    if target_kernel.is_empty() {
        return Err("目标启动内核为空，未修改配置".to_string());
    }
    let devices = intel_graphics_sriov_devices("/sys/bus/pci/devices");
    let pf = supported_intel_pf_for_kernel(&devices, &target_kernel)?;
    let prompt = format!("请输入 VF 数量 [1-{}，直接回车默认 7]", pf.max_vfs.min(7));
    let input = a.prompt(&prompt);
    let vf_count = parse_vf_count(&input, pf.max_vfs)?;
    let dkms_version = prepare_i915_sriov(a, &pf, &target_kernel, vf_count)?;
    let mut args: Vec<String> = iommu_args().split_whitespace().map(|s| s.to_string()).collect();
    args.extend(
        format!(
            "i915.enable_guc=3 i915.max_vfs={} module_blacklist=xe",
            vf_count
        )
        .split_whitespace()
        .map(|s| s.to_string()),
    );
    if !a.confirm(&format!(
        "SR-IOV 最终写入确认：\n- PF：{} 8086:{} ({})\n- 下次启动内核：{}\n- DKMS：{}\n- VF 数量：{}\n- 启动参数：{}\n\n将安装 sysfsutils、创建 VF 持久化和 VF->vfio-pci 规则。继续？",
        pf.bdf,
        pf.device_id,
        pf.platform,
        target_kernel,
        dkms_version,
        vf_count,
        args.join(" ")
    )) {
        return Err(ERR_CANCELLED.to_string());
    }
    run_live(
        "apt-get",
        &["install", "-y", "sysfsutils"],
        &[("DEBIAN_FRONTEND", "noninteractive")],
    )
    .map_err(|e| format!("安装 sysfsutils 失败：{}", e))?;
    let mut files = vec![GRUB.to_string(), MODULES.to_string(), SRIOV_SYSFS.to_string(), SRIOV_UDEV.to_string()];
    if Path::new(CMDLINE).exists() {
        files.push(CMDLINE.to_string());
    }
    let snapshots = capture_file_snapshots(&files)?;
    let backup = backup_files("passthrough-sriov", &files)
        .map_err(|e| format!("备份直通启动配置失败：{}", e))?;
    let res = (|| -> Result<(), String> {
        if Path::new(GRUB).exists() {
            set_grub_kernel_args(GRUB, &args)?;
        }
        if Path::new(CMDLINE).exists() {
            set_kernel_cmdline_args(CMDLINE, &args)?;
        }
        ensure_modules_checked(MODULES, &["vfio", "vfio_iommu_type1", "vfio_pci"])?;
        let sysfs_text = sriov_sysfs_config_text(&pf.bdf, vf_count)?;
        let udev_text = sriov_vfio_udev_rule_text(&pf.bdf, &pf.device_id, vf_count)?;
        write_file_atomic(SRIOV_SYSFS, sysfs_text.as_bytes(), 0o644)?;
        write_file_atomic(SRIOV_UDEV, udev_text.as_bytes(), 0o644)?;
        run_live("udevadm", &["control", "--reload"], &[])
            .map_err(|e| format!("刷新 udev 规则失败：{}", e))?;
        refresh_passthrough_boot_files(&target_kernel)?;
        if Path::new("/boot/grub/grub.cfg").exists() {
            let cfg = fs::read_to_string("/boot/grub/grub.cfg").map_err(|e| e.to_string())?;
            if !grub_kernel_line_has_args(&cfg, &target_kernel, &args) {
                return Err(format!(
                    "GRUB 中目标内核 {} 未包含完整 SR-IOV 参数，已恢复原配置",
                    target_kernel
                ));
            }
        }
        Ok(())
    })();
    if let Err(e) = res {
        let mut rb_errs = Vec::new();
        if let Err(re) = restore_file_snapshots(&snapshots) {
            rb_errs.push(re);
        }
        if let Err(be) = refresh_passthrough_boot_files(&target_kernel) {
            rb_errs.push(format!("回滚刷新 initramfs/启动项失败：{}", be));
        }
        if rb_errs.is_empty() {
            return Err(format!("{}（已回滚，备份：{}）", e, backup));
        }
        return Err(format!(
            "{}（回滚不完整，请勿重启；{}；备份：{}）",
            e,
            rb_errs.join("；"),
            backup
        ));
    }
    let mut state = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    state.version = 1;
    state.mode = "sriov".to_string();
    state.stage = "reboot-required".to_string();
    state.pf = pf.bdf.clone();
    state.device_id = pf.device_id.clone();
    state.platform = pf.platform.clone();
    state.vf_count = vf_count;
    state.target_kernel = target_kernel.clone();
    state.dkms_version = dkms_version.clone();
    state.owned_files = vec![SRIOV_SYSFS.to_string(), SRIOV_UDEV.to_string()];
    state.updated_at = now_rfc3339();
    save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut state)?;
    write_state_event(
        "passthrough-sriov-reboot-required",
        &format!(
            "pf={},vfs={},kernel={},dkms={},backup={}",
            pf.bdf, vf_count, target_kernel, dkms_version, backup
        ),
    );
    a.message(&format!(
        "SR-IOV 主机准备已完成，尚未生效。\n目标内核：{}\nVF 数量：{}\n\n请重启 PVE，随后进入状态页完成硬验证；验证通过前不要向 VM 分配 VF。",
        target_kernel, vf_count
    ));
    Ok(())
}

pub fn configure_whole_gpu_mode(a: &mut App, purge_dkms: bool) -> Result<(), String> {
    crate::util::require_amd64("Intel 核显 SR-IOV 停用")?;
    require_no_managed_whole_gpu()?;
    let mut state = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    let devices = intel_graphics_sriov_devices("/sys/bus/pci/devices");
    let running = command_output("uname", &["-r"]).trim().to_string();
    let pf = supported_intel_pf_for_kernel(&devices, &running)?;
    let _ = vf_bdfs_for_pf(&pf.bdf)?;
    reserved_intel_vfs()?;
    require_unused_sriov_vfs(&pf.bdf)?;
    let prompt = if purge_dkms {
        "停用 SR-IOV、恢复整卡主机模式并彻底卸载 DKMS"
    } else {
        "停用 SR-IOV 并恢复整卡主机模式（保留 DKMS 软件包）"
    };
    if !a.confirm(&format!(
        "{}{}",
        prompt,
        "。\n\n将清零当前 VF、删除 PVESail 的 sysfs/udev 文件、移除 i915 SR-IOV 启动参数并刷新启动配置。继续？"
    )) {
        return Err(ERR_CANCELLED.to_string());
    }
    require_unused_sriov_vfs(&pf.bdf)?;
    let target_kernel = select_target_boot_kernel(a)?;
    if target_kernel.is_empty() {
        return Err("目标启动内核为空，未修改配置".to_string());
    }
    let files = vec![
        GRUB.to_string(),
        MODULES.to_string(),
        SRIOV_SYSFS.to_string(),
        SRIOV_UDEV.to_string(),
    ];
    let mut all_files = files.clone();
    if Path::new(CMDLINE).exists() {
        all_files.push(CMDLINE.to_string());
    }
    let snapshots = capture_file_snapshots(&all_files)?;
    let backup = backup_files("passthrough-whole-gpu", &all_files)
        .map_err(|e| format!("备份直通启动配置失败：{}", e))?;
    let res = (|| -> Result<(), String> {
        require_unused_sriov_vfs(&pf.bdf)?;
        let num_path = format!("/sys/bus/pci/devices/{}/sriov_numvfs", pf.bdf);
        if Path::new(&num_path).exists() {
            if read_trim(&num_path) != "0" {
                fs::write(&num_path, "0").map_err(|e| format!("清零 VF 失败：{}", e))?;
            }
        }
        if Path::new(SRIOV_SYSFS).exists() {
            fs::remove_file(SRIOV_SYSFS).map_err(|e| e.to_string())?;
        }
        if Path::new(SRIOV_UDEV).exists() {
            fs::remove_file(SRIOV_UDEV).map_err(|e| e.to_string())?;
        }
        let words: Vec<String> = iommu_args().split_whitespace().map(|s| s.to_string()).collect();
        if Path::new(GRUB).exists() {
            set_grub_kernel_args(GRUB, &words)?;
        }
        if Path::new(CMDLINE).exists() {
            set_kernel_cmdline_args(CMDLINE, &words)?;
        }
        ensure_modules_checked(MODULES, &["vfio", "vfio_iommu_type1", "vfio_pci"])?;
        if purge_dkms {
            run_live("dpkg", &["-P", "i915-sriov-dkms"], &[])
                .map_err(|e| format!("卸载 i915-sriov-dkms 失败：{}", e))?;
        }
        refresh_passthrough_boot_files(&target_kernel)?;
        Ok(())
    })();
    if let Err(e) = res {
        let mut rb_errs = Vec::new();
        if let Err(re) = restore_file_snapshots(&snapshots) {
            rb_errs.push(re);
        }
        if let Err(be) = refresh_passthrough_boot_files(&target_kernel) {
            rb_errs.push(format!("回滚刷新 initramfs/启动项失败：{}", be));
        }
        if rb_errs.is_empty() {
            return Err(format!("{}（已回滚，备份：{}）", e, backup));
        }
        return Err(format!(
            "{}（回滚不完整，请勿重启；{}；备份：{}）",
            e,
            rb_errs.join("；"),
            backup
        ));
    }
    state.version = 1;
    state.mode = "host".to_string();
    state.stage = "reboot-required".to_string();
    state.pf = pf.bdf.clone();
    state.device_id = pf.device_id.clone();
    state.platform = pf.platform.clone();
    state.owned_files.clear();
    state.updated_at = now_rfc3339();
    if let Err(e) = save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut state) {
        return Err(format!("DKMS 已卸载且整卡配置已写入，但状态文件保存失败：{}", e));
    }
    write_state_event(
        "passthrough-whole-gpu-reboot-required",
        &format!("pf={},purge={},backup={}", pf.bdf, purge_dkms, backup),
    );
    a.message("SR-IOV 已停用。请重启 PVE 后确认 PF 不再创建 VF。\n如需整卡直通，请继续“配置 Intel 整卡 VFIO 直通”，完成配置并重启验证后再分配给 VM。");
    Ok(())
}

fn i915_sriov_status_text() -> String {
    let running = command_output("uname", &["-r"]).trim().to_string();
    let dkms = dkms_status();
    let installed = i915_sriov_dkms_installed_for_kernel(&dkms, &running);
    let devices = intel_graphics_sriov_devices("/sys/bus/pci/devices");
    let current_cmdline = read_trim("/proc/cmdline");
    let release = select_i915_sriov_release(&running);
    let mut out = String::new();
    out.push_str(&format!("Running kernel: {}\n", running));
    match &release {
        Ok((r, _)) => out.push_str(&format!("Recommended compatible DKMS: {}\n", r)),
        Err(e) => out.push_str(&format!("Recommended compatible DKMS: unavailable ({})\n", e)),
    }
    if Path::new(&format!("/lib/modules/{}/build", running)).exists() {
        out.push_str("Current kernel headers: present\n");
    } else {
        out.push_str("Current kernel headers: missing\n");
    }
    out.push_str(&format!("Secure Boot: {}\n", secure_boot_state()));
    match i915_module_path_for_kernel(&running) {
        Ok(p) => out.push_str(&format!("Resolved i915 module: {}\n", p)),
        Err(_) => out.push_str("Resolved i915 module: unknown\n"),
    }
    out.push_str(&format!("Current cmdline: {}\n", current_cmdline));
    out.push_str(&format!("Configured GRUB args: {}\n", grub_default_kernel_args(GRUB)));
    out.push_str(&format!("Configured /etc/kernel/cmdline: {}\n", read_trim(CMDLINE)));
    out.push_str("\nDKMS for current kernel: ");
    if installed.is_some() {
        out.push_str("installed\n");
    } else {
        out.push_str("not detected\n");
    }
    let entries: Vec<String> = dkms
        .lines()
        .filter(|l| l.to_lowercase().contains("i915-sriov"))
        .map(|l| l.trim().to_string())
        .collect();
    if entries.is_empty() {
        out.push_str("DKMS entries: none\n");
    } else {
        out.push_str(&format!("DKMS entries:\n  {}\n", entries.join("\n  ")));
    }
    out.push_str("\nIntel display devices:\n");
    for d in &devices {
        let role = if d.is_vf { "VF" } else { "PF" };
        let platform = if d.platform.is_empty() { "not in safe auto-install table" } else { &d.platform };
        out.push_str(&format!(
            "  {} {} device=8086:{} platform={}\n",
            d.bdf, role, d.device_id.to_uppercase(), platform
        ));
        match d.total_vfs {
            Some(total) => {
                out.push_str(&format!(
                    "  {} driver={} sriov_totalvfs={} sriov_numvfs={}\n",
                    d.bdf, d.driver, total, d.num_vfs.unwrap_or(0)
                ));
            }
            None => {
                out.push_str(&format!("  {} driver={} sriov_totalvfs=not exposed\n", d.bdf, d.driver));
            }
        }
    }
    if let Some(pf) = devices.iter().find(|d| !d.is_vf && d.total_vfs.is_some()) {
        let conflicts = i915_sriov_whole_gpu_conflicts(&pf.bdf, &pf.device_id);
        if !conflicts.is_empty() {
            out.push_str(&format!(
                "\nWhole-GPU conflicts that must be removed before SR-IOV:\n  {}\n",
                conflicts.join("\n  ")
            ));
        }
        if pf.num_vfs.unwrap_or(0) == 0 {
            out.push_str("PF 已暴露 SR-IOV 能力，但 sriov_numvfs=0，当前尚未创建 VF。\n");
        } else {
            out.push_str(&format!(
                "检测到 {} 个已创建 VF；仍需确认分配给 VM 的是 VF 而不是 PF。\n",
                pf.num_vfs.unwrap_or(0)
            ));
        }
    }
    if installed.is_none() && devices.iter().all(|d| d.total_vfs.is_none()) {
        out.push_str("当前内核未检测到已安装的 i915-sriov-dkms，不能把 i915.max_vfs 参数视为 SR-IOV 已生效。\n");
    } else if installed.is_some() && devices.iter().all(|d| d.total_vfs.is_none()) {
        out.push_str("当前内核已有 DKMS 记录，但 Intel PF 未暴露可用 sriov_totalvfs；需要检查驱动绑定、启动参数、Secure Boot 和内核日志。\n");
    }
    out.push_str("\n\nUpstream guide:\nhttps://github.com/strongtz/i915-sriov-dkms/blob/master/docs/install-pve-host.md");
    out
}

fn sriov_state_ready_for_vf(vf: &str) -> Result<(), String> {
    let state = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    if state.stage != "verified" || state.mode != "sriov" {
        return Err(format!(
            "SR-IOV 尚未通过重启后硬验证（当前 stage={}），禁止分配 VF",
            if state.stage.is_empty() { "unset" } else { &state.stage }
        ));
    }
    let base = format!("/sys/bus/pci/devices/{}", vf);
    if !Path::new(&format!("{}/physfn", base)).exists() {
        return Err(format!("所选设备不是 VF：{}", vf));
    }
    let pf = fs::read_link(format!("{}/physfn", base))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    if pf != state.pf {
        return Err(format!("VF {} 不属于已验证 PF {}", vf, state.pf));
    }
    let pf_base = format!("/sys/bus/pci/devices/{}", state.pf);
    let pf_driver = fs::read_link(format!("{}/driver", pf_base))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    if pf_driver != "i915" {
        return Err(format!("PF {} 当前未绑定 i915，禁止分配 VF", state.pf));
    }
    let num = read_trim(&format!("{}/sriov_numvfs", pf_base));
    if num != state.vf_count.to_string() {
        return Err(format!("PF {} 当前 VF 数量与已验证状态不一致", state.pf));
    }
    let vf_driver = fs::read_link(format!("{}/driver", base))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    if vf_driver != "vfio-pci" {
        return Err(format!("VF {} 当前未绑定 vfio-pci，禁止分配", vf));
    }
    if !Path::new(&format!("{}/iommu_group", base)).exists() {
        return Err(format!("VF {} 当前没有 IOMMU group，禁止分配", vf));
    }
    Ok(())
}

fn extended_i915_sriov_status_text() -> String {
    let mut out = i915_sriov_status_text();
    let mut state = match load_passthrough_state(PASSTHROUGH_STATE_PATH) {
        Ok(s) => s,
        Err(e) => {
            out.push_str(&format!("\n\nPVESail staged state:\n  读取失败：{}\n", e));
            return out;
        }
    };
    let running = command_output("uname", &["-r"]).trim().to_string();
    let next_kernel = detected_next_boot_kernel();
    let unset = |v: &str| if v.is_empty() { "unset".to_string() } else { v.to_string() };
    out.push_str("\n\nPVESail staged state:\n");
    out.push_str(&format!(
        "  mode={} stage={} pf={} vf_count={} target_kernel={} dkms={}\n",
        unset(&state.mode),
        unset(&state.stage),
        unset(&state.pf),
        state.vf_count,
        unset(&state.target_kernel),
        unset(&state.dkms_version)
    ));
    out.push_str(&format!(
        "  running_kernel={} next_boot_kernel={}\n",
        running,
        if next_kernel.is_empty() { "unknown" } else { &next_kernel }
    ));
    match select_i915_sriov_release(&next_kernel) {
        Ok((release, _)) => out.push_str(&format!(
            "  下次内核建议 DKMS {}（实验路线，需验证 headers、PF 和重启结果）\n",
            release
        )),
        Err(e) => out.push_str(&format!("  {}\n", e)),
    }
    if state.mode == "sriov" && !state.pf.is_empty() && state.vf_count > 0 {
        let devices = intel_graphics_sriov_devices("/sys/bus/pci/devices");
        let hardware_ok = if let Some(pf) = devices.iter().find(|d| !d.is_vf && d.bdf == state.pf) {
            let vfs = vf_bdfs_for_pf(&pf.bdf).unwrap_or_default();
            pf.driver == "i915"
                && pf.num_vfs.unwrap_or(0) == state.vf_count
                && vfs.len() == state.vf_count as usize
                && vfs.iter().all(|vf| {
                    fs::read_link(format!("/sys/bus/pci/devices/{}/driver", vf))
                        .ok()
                        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                        .map(|n| n == "vfio-pci")
                        .unwrap_or(false)
                })
        } else {
            false
        };
        if hardware_ok {
            if state.stage != "verified" {
                state.stage = "verified".to_string();
                state.updated_at = now_rfc3339();
                if let Err(e) = save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut state) {
                    out.push_str(&format!(
                        "  verification=NOT READY; hardware passed but verified state could not be saved: {}\n",
                        e
                    ));
                    return out;
                }
            }
            out.push_str("  verification=READY (PF=i915, VF count and vfio-pci bindings match)\n");
        } else {
            if state.stage == "verified" {
                state.stage = "not-ready".to_string();
                state.updated_at = now_rfc3339();
                if let Err(e) = save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut state) {
                    out.push_str(&format!(
                        "  verification=NOT READY; hardware mismatch and state downgrade could not be saved: {}\n",
                        e
                    ));
                    return out;
                }
            }
            out.push_str("  verification=NOT READY; do not assign VFs to VMs\n");
        }
    } else {
        out.push_str("  verification=NOT READY; do not assign VFs to VMs\n");
    }
    out
}

// ---- VM transactions ----

fn validate_vmid(v: &str) -> Result<String, String> {
    let t = v.trim();
    match t.parse::<u64>() {
        Ok(n) if n >= 100 && n <= 999_999_999 => Ok(t.to_string()),
        _ => Err(format!("VMID 必须是 100-999999999 之间的整数：{}", t)),
    }
}

fn vm_node_name() -> String {
    command_output("hostname", &[]).trim().to_string()
}

fn vm_exists(vmid: &str) -> bool {
    Path::new(&format!("/etc/pve/qemu-server/{}.conf", vmid)).exists()
}

fn vm_is_stopped(vmid: &str) -> Result<(), String> {
    let out = run_combined("qm", &["status", vmid])
        .map_err(|e| format!("无法查询 VM {} 状态：{}", vmid, e))?;
    if out.contains("status: stopped") {
        Ok(())
    } else {
        Err(format!("VM {} 未停止，拒绝写入", vmid))
    }
}

fn read_pve_vm_config(vmid: &str) -> Result<serde_json::Value, String> {
    let node = vm_node_name();
    let out = run_combined(
        "pvesh",
        &[
            "get",
            &format!("/nodes/{}/qemu/{}/config", node, vmid),
            "--output-format",
            "json",
        ],
    )
    .map_err(|e| format!("读取 VM {} 配置失败：{}", vmid, e))?;
    let v: serde_json::Value = serde_json::from_str(&out)
        .map_err(|e| format!("解析 VM {} 配置失败：{}", vmid, e))?;
    if v.get("digest").and_then(|x| x.as_str()).unwrap_or("").is_empty() {
        return Err(format!("VM {} 配置缺少 digest", vmid));
    }
    Ok(v)
}

fn config_string_map(v: &serde_json::Value) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            let s = match val {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Null => String::new(),
                other => other.to_string(),
            };
            out.insert(k.clone(), s);
        }
    }
    out
}

fn validate_raw_vm_args(args: &str) -> Result<String, String> {
    if args.len() > 16 * 1024 {
        return Err("VM args 超过 16 KiB 限制".to_string());
    }
    if args.contains('\0') || args.contains('\n') || args.contains('\r') {
        return Err("VM args 不能包含 NUL 或换行".to_string());
    }
    Ok(args.trim().to_string())
}

fn run_qm_set(vmid: &str, digest: &str, changes: &HashMap<String, String>) -> Result<(), String> {
    let mut keys: Vec<&String> = changes.keys().collect();
    keys.sort();
    let mut args: Vec<String> = vec![
        "set".to_string(),
        vmid.to_string(),
        "--digest".to_string(),
        digest.to_string(),
    ];
    for k in keys {
        let v = &changes[k];
        if v.is_empty() {
            args.push("--delete".to_string());
            args.push(k.clone());
        } else {
            args.push(format!("--{}={}", k, v));
        }
    }
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    run_combined("qm", &refs).map_err(|e| format!("qm set VM {} 失败：{}", vmid, e.trim()))?;
    Ok(())
}

fn backup_vm_properties(
    vmid: &str,
    digest: &str,
    props: &HashMap<String, String>,
) -> Result<String, String> {
    let stamp = now_stamp_with_nanos();
    let dir = Path::new("/var/lib/pvesail/backups").join(format!(
        "{}-vm-{}-{}",
        stamp,
        vmid,
        std::process::id()
    ));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut prop_json = serde_json::Map::new();
    for (k, v) in props {
        let exists = !v.is_empty();
        prop_json.insert(
            k.clone(),
            serde_json::json!({"exists": exists, "value": v}),
        );
    }
    let data = serde_json::json!({
        "vmid": vmid,
        "digest": digest,
        "properties": prop_json,
    });
    let mut bytes = serde_json::to_vec_pretty(&data).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    write_file_atomic(&dir.join("properties.json").to_string_lossy(), &bytes, 0o644)?;
    Ok(dir.to_string_lossy().into_owned())
}

fn format_vm_change_summary(
    vmid: &str,
    before: &HashMap<String, String>,
    changes: &HashMap<String, String>,
) -> String {
    let mut keys: Vec<&String> = changes.keys().collect();
    keys.sort();
    let mut out = format!("VM {} 将执行以下属性变更：\n", vmid);
    for k in keys {
        let orig = match before.get(k) {
            Some(v) if !v.is_empty() => v.clone(),
            _ => "<不存在>".to_string(),
        };
        let newv = if changes[k].is_empty() {
            "<删除>".to_string()
        } else {
            changes[k].clone()
        };
        out.push_str(&format!("- {}\n  原值：{}\n  新值：{}\n", k, orig, newv));
    }
    out
}

fn rollback_vm_changes(
    vmid: &str,
    before: &HashMap<String, String>,
    after: &HashMap<String, String>,
    strict_after_check: bool,
) -> Result<(), String> {
    vm_is_stopped(vmid).map_err(|e| format!("拒绝回滚：{}", e))?;
    let cfg = read_pve_vm_config(vmid)?;
    let latest_digest = cfg
        .get("digest")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if latest_digest.is_empty() {
        return Err(format!("VM {} 缺少最新 digest，无法安全回滚", vmid));
    }
    if strict_after_check {
        let current = config_string_map(&cfg);
        for key in after.keys() {
            let expected_after = after.get(key).cloned().unwrap_or_default();
            let cur = current.get(key).cloned().unwrap_or_default();
            if cur != expected_after {
                return Err(format!(
                    "VM {} 属性 {} 已变化，拒绝覆盖外部修改；请核对备份",
                    vmid, key
                ));
            }
        }
    }
    let mut restore = HashMap::new();
    for key in after.keys() {
        restore.insert(key.clone(), before.get(key).cloned().unwrap_or_default());
    }
    run_qm_set(vmid, &latest_digest, &restore)
}

fn format_rollback_note(res: Result<(), String>) -> String {
    match res {
        Ok(()) => "已自动回滚 VM 配置".to_string(),
        Err(re) => format!("自动回滚失败（{}），请根据备份手动核对", re),
    }
}

fn apply_vm_config_transaction(
    vmid: &str,
    expected_digest: &str,
    changes: &HashMap<String, String>,
) -> Result<String, String> {
    vm_is_stopped(vmid)?;
    let cfg = read_pve_vm_config(vmid)?;
    let digest = cfg.get("digest").and_then(|x| x.as_str()).unwrap_or("").to_string();
    if digest != expected_digest {
        return Err("VM 配置在计划/确认期间已改变，已停止；请重新读取配置并确认差异".to_string());
    }
    if changes.is_empty() {
        return Err("没有 VM 配置变更".to_string());
    }
    let before = config_string_map(&cfg);
    let mut backup_props = HashMap::new();
    for k in changes.keys() {
        backup_props.insert(k.clone(), before.get(k).cloned().unwrap_or_default());
    }
    let backup_dir = backup_vm_properties(vmid, &digest, &backup_props)?;
    if let Err(e) = run_qm_set(vmid, &digest, changes) {
        return Err(format!("{}（备份：{}）", e, backup_dir));
    }
    let verify = run_combined("qm", &["showcmd", vmid, "--pretty"]);
    if let Err(e) = verify {
        let rb = format_rollback_note(rollback_vm_changes(vmid, &backup_props, changes, false));
        return Err(format!("qm showcmd 验证失败：{}（{}；备份：{}）", e.trim(), rb, backup_dir));
    }
    let cfg_after = match read_pve_vm_config(vmid) {
        Ok(v) => v,
        Err(e) => {
            let rb = format_rollback_note(rollback_vm_changes(vmid, &backup_props, changes, false));
            return Err(format!("{}；{}（备份：{}）", e, rb, backup_dir));
        }
    };
    let after = config_string_map(&cfg_after);
    let mut keys: Vec<&String> = changes.keys().collect();
    keys.sort();
    for k in keys {
        let want = &changes[k];
        let got = after.get(k).cloned().unwrap_or_default();
        if want.is_empty() && !got.is_empty() {
            let rb = format_rollback_note(rollback_vm_changes(vmid, &backup_props, changes, false));
            return Err(format!("VM {} 属性 {} 删除后仍存在（{}；备份：{}）", vmid, k, rb, backup_dir));
        }
        if !want.is_empty() && got != *want {
            let rb = format_rollback_note(rollback_vm_changes(vmid, &backup_props, changes, false));
            return Err(format!("VM {} 属性 {} 写入值不匹配（{}；备份：{}）", vmid, k, rb, backup_dir));
        }
    }
    Ok(backup_dir)
}

fn apply_vm_changes(
    a: &mut App,
    vmid: &str,
    reason: &str,
    changes: &HashMap<String, String>,
) -> Result<(), String> {
    vm_is_stopped(vmid)?;
    let cfg = read_pve_vm_config(vmid)?;
    let digest = cfg.get("digest").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let before = config_string_map(&cfg);
    let summary = format_vm_change_summary(vmid, &before, changes);
    if !a.confirm(&format!(
        "{}\n将使用 qm + digest 应用并验证；冲突时停止，仅在属性未被外部修改时回滚。继续？",
        summary
    )) {
        return Err(ERR_CANCELLED.to_string());
    }
    let backup = match apply_vm_config_transaction(vmid, &digest, changes) {
        Ok(b) => b,
        Err(e) => {
            return Err(format!(
                "VM 配置事务失败（备份：{}）：{}",
                if e.contains("备份：") { "" } else { "未创建" },
                e
            ));
        }
    };
    let mut state = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
    let mut before_map = HashMap::new();
    let mut after_map = HashMap::new();
    for k in changes.keys() {
        before_map.insert(k.clone(), before.get(k).cloned().unwrap_or_default());
        after_map.insert(k.clone(), changes.get(k).cloned().unwrap_or_default());
    }
    state.vm_changes.push(PassthroughVmChange {
        vmid: vmid.to_string(),
        reason: reason.to_string(),
        before: before_map.clone(),
        after: after_map.clone(),
        backup: backup.clone(),
        updated_at: now_rfc3339(),
    });
    state.updated_at = now_rfc3339();
    if let Err(e) = save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut state) {
        let rb = format_rollback_note(rollback_vm_changes(vmid, &before_map, &after_map, true));
        return Err(format!("保存直通状态失败（{}；备份：{}）：{}", rb, backup, e));
    }
    write_state_event(
        "passthrough-vm-transaction",
        &format!("vmid={},reason={},backup={}", vmid, reason, backup),
    );
    a.message(&format!("VM {} 配置已通过 qm showcmd 验证。备份：{}", vmid, backup));
    Ok(())
}

fn validate_intel_gop_hash(hash: &str) -> bool {
    hash.trim().eq_ignore_ascii_case("131c32cadb6716dba59d13891bb70213c6ee931dd1e8b1a5593dee6f3a4c2cbd")
}

fn validate_intel_gop(path: &str) -> Result<String, String> {
    let resolved = fs::canonicalize(path).map_err(|e| format!("GOP 文件不存在：{}", e))?;
    let dir = fs::canonicalize("/usr/share/kvm").map_err(|e| e.to_string())?;
    if resolved.parent() != Some(dir.as_path()) {
        return Err("GOP 文件必须直接位于 /usr/share/kvm".to_string());
    }
    let md = fs::metadata(&resolved).map_err(|e| e.to_string())?;
    if !md.is_file() || md.len() == 0 {
        return Err("GOP 必须是非空普通文件".to_string());
    }
    let data = fs::read(&resolved).map_err(|e| e.to_string())?;
    let hash = sha256_hex(&data);
    if !validate_intel_gop_hash(&hash) {
        return Err(format!(
            "Intel GOP SHA256 不匹配，期望 {}，实际 {}",
            "131c32cadb6716dba59d13891bb70213c6ee931dd1e8b1a5593dee6f3a4c2cbd", hash
        ));
    }
    Ok(resolved.to_string_lossy().into_owned())
}

fn validate_intel_gop_for_bdf(gop: &str, bdf: &str) -> Result<String, String> {
    let path = validate_intel_gop(gop)?;
    let base = format!("/sys/bus/pci/devices/{}", bdf);
    let pf = if Path::new(&format!("{}/physfn", base)).exists() {
        fs::read_link(format!("{}/physfn", base))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| bdf.to_string())
    } else {
        bdf.to_string()
    };
    let device_id = normalize_pci_device_id(&read_trim(&format!("/sys/bus/pci/devices/{}/device", pf)));
    let kernel = command_output("uname", &["-r"]).trim().to_string();
    let platform = intel_i915_sriov_platform_for_kernel(&device_id, &kernel);
    let allowed = matches!(platform.as_str(), "Alder Lake-S" | "Raptor Lake-S");
    if !allowed {
        return Err(format!(
            "GOP 只允许已匹配的 UHD 730/770 桌面平台，当前 PF device={} platform={}",
            device_id,
            if platform.is_empty() { "unsupported" } else { &platform }
        ));
    }
    Ok(path)
}

fn vm_supports_pcie_gpu(vmid: &str) -> Result<(), String> {
    let cfg = read_pve_vm_config(vmid)?;
    let machine_raw = cfg.get("machine").and_then(|v| v.as_str()).unwrap_or("");
    let bios_raw = cfg.get("bios").and_then(|v| v.as_str()).unwrap_or("");
    if !machine_raw.to_lowercase().contains("q35") {
        let shown = if machine_raw.is_empty() { "默认 i440fx" } else { machine_raw };
        return Err(format!("VM machine 必须是 q35，当前为 {}", shown));
    }
    if !bios_raw.eq_ignore_ascii_case("ovmf") {
        let shown = if bios_raw.is_empty() { "SeaBIOS" } else { bios_raw };
        return Err(format!("VM BIOS 必须是 OVMF，当前为 {}", shown));
    }
    Ok(())
}

fn first_free_host_pci_slot(vmid: &str) -> Result<u8, String> {
    let conf = fs::read_to_string(format!("/etc/pve/qemu-server/{}.conf", vmid)).unwrap_or_default();
    for i in 0..32u8 {
        if !conf.lines().any(|l| l.trim_start().starts_with(&format!("hostpci{}:", i))) {
            return Ok(i);
        }
    }
    Err("VM 没有空闲 hostpci 槽位".to_string())
}

fn normalized_host_pci_slot(input: &str) -> Result<Option<u8>, String> {
    let s = input.trim().to_lowercase();
    if s.is_empty() {
        return Ok(None);
    }
    let s = s.strip_prefix("hostpci").unwrap_or(&s);
    match s.parse::<u8>() {
        Ok(n) if n <= 31 => Ok(Some(n)),
        _ => Err("hostpci 槽位必须是 0-31".to_string()),
    }
}

fn bdf_assigned_elsewhere(vmid: &str, bdf: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let rd = fs::read_dir("/etc/pve/qemu-server").map_err(|e| e.to_string())?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".conf") {
            continue;
        }
        let other = name.trim_end_matches(".conf");
        if other == vmid {
            continue;
        }
        let text = fs::read_to_string(e.path())
            .map_err(|err| format!("无法核实 VM {} 的 PCI 引用：{}", other, err))?;
        for line in active_host_pci_lines(&text) {
            if line.contains("mapping=") {
                return Err(format!(
                    "VM {} 使用 PCI mapping，无法安全排除设备占用",
                    other
                ));
            }
            if hostpci_line_references_bdf(&line, bdf) {
                out.push(other.to_string());
            }
        }
    }
    Ok(out)
}

fn host_pci_assignment_report() -> String {
    let mut out = String::new();
    if let Ok(rd) = fs::read_dir("/etc/pve/qemu-server") {
        let mut files: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".conf"))
            .collect();
        files.sort();
        for f in files {
            let text = fs::read_to_string(format!("/etc/pve/qemu-server/{}", f)).unwrap_or_default();
            let lines = active_host_pci_lines(&text);
            for l in lines {
                out.push_str(&format!("VM {}  {}\n", f.trim_end_matches(".conf"), l));
            }
        }
    }
    if out.trim().is_empty() {
        "未检测到 VM hostpci 配置。".to_string()
    } else {
        out.trim_end().to_string()
    }
}

// ---- VM GPU wizard / raw args ----

pub fn vm_gpu_wizard(a: &mut App) -> Result<(), String> {
    loop {
        a.header("VM GPU / SR-IOV 向导", "所有写入都要求 VM 已停止，并使用 qm digest + showcmd 验证");
        a.item("1", "分配整张 GPU", "PF + pcie=1,x-vga=1；要求 Q35 + OVMF");
        a.item("2", "分配 Linux/FNOS VF", "只允许已验证 PF 的 VF；pcie=1");
        a.item("3", "分配 Windows VF", "已验证 VF + Intel GOP + x-vga=1 + vga none");
        a.item("4", "卸载指定 hostpci", "只删除明确选择的 hostpci 属性");
        a.item("5", "查看所有 VM hostpci", "只读清单");
        a.item("0", "返回", "不修改配置");
        let choice = a.prompt("请选择");
        match choice.trim() {
            "" | "0" => return Ok(()),
            "5" => {
                let text = host_pci_assignment_report();
                a.show_text("VM hostpci 清单", &text);
            }
            "1" | "2" | "3" => {
                crate::util::require_amd64("VM GPU / SR-IOV 分配向导")?;
                let vmid = validate_vmid(&a.prompt("请输入 VMID"))?;
                if !vm_exists(&vmid) {
                    return Err(format!("VM {} 不存在", vmid));
                }
                vm_is_stopped(&vmid)?;
                vm_supports_pcie_gpu(&vmid)?;
                let bdf_input = a.prompt("请输入 PCI BDF，例如 0000:00:02.1");
                let bdf = normalize_bdf(&bdf_input)?;
                let (vendor, class) = pci_vendor_and_class(&bdf)?;
                if !class.starts_with("03") {
                    return Err(format!(
                        "所选设备不是显示控制器：vendor={} class={}",
                        vendor, class
                    ));
                }
                if choice.trim() == "1" {
                    if Path::new(&format!("/sys/bus/pci/devices/{}/physfn", bdf)).exists() {
                        return Err(format!("整卡模式不能选择 VF：{}", bdf));
                    }
                    whole_gpu_ready_for_assignment()?;
                    let state = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
                    if let Some(cfg) = state.whole_gpu.as_ref() {
                        if cfg.bdf != bdf {
                            return Err(format!("所选设备不是已通过验证的整卡 VFIO 设备：{}", bdf));
                        }
                    }
                } else {
                    if !Path::new(&format!("/sys/bus/pci/devices/{}/physfn", bdf)).exists() {
                        return Err(format!("所选设备不是 VF：{}", bdf));
                    }
                    if vendor != "8086" {
                        return Err(format!(
                            "当前 SR-IOV 配置档只支持 Intel VF，实际 vendor={}",
                            vendor
                        ));
                    }
                    sriov_state_ready_for_vf(&bdf)?;
                }
                let assigned = bdf_assigned_elsewhere(&vmid, &bdf)?;
                if !assigned.is_empty() {
                    return Err(format!(
                        "PCI 设备 {} 已分配给其他 VM：{}",
                        bdf,
                        assigned.join("、")
                    ));
                }
                let slot_input = a.prompt("请输入 hostpci 槽位 0-31；直接回车自动选择，已有同设备槽位可重应用");
                let slot = match normalized_host_pci_slot(&slot_input)? {
                    Some(s) => s,
                    None => first_free_host_pci_slot(&vmid)?,
                };
                let mut changes: HashMap<String, String> = HashMap::new();
                let value = match choice.trim() {
                    "1" => {
                        let rom = whole_gpu_rom_option(a, &bdf)?;
                        if rom.is_empty() {
                            format!("{},pcie=1,x-vga=1", bdf)
                        } else {
                            format!("{},pcie=1,x-vga=1,romfile={}", bdf, rom)
                        }
                    }
                    "2" => format!("{},pcie=1", bdf),
                    "3" => {
                        let gop = a.prompt("请输入 /usr/share/kvm 下的 Intel GOP 文件绝对路径");
                        let gop = validate_intel_gop_for_bdf(gop.trim(), &bdf)?;
                        changes.insert("vga".to_string(), "none".to_string());
                        format!("{},pcie=1,x-vga=1,romfile={}", bdf, gop)
                    }
                    _ => unreachable!(),
                };
                changes.insert(format!("hostpci{}", slot), value);
                apply_vm_changes(a, &vmid, "gpu-profile", &changes)?;
            }
            "4" => {
                let vmid = validate_vmid(&a.prompt("请输入 VMID"))?;
                if !vm_exists(&vmid) {
                    return Err(format!("VM {} 不存在", vmid));
                }
                vm_is_stopped(&vmid)?;
                let slot_input = a.prompt("请输入要卸载的槽位，例如 hostpci2 或 2");
                let slot = normalized_host_pci_slot(&slot_input)?
                    .ok_or_else(|| "hostpci 槽位必须是 0-31".to_string())?;
                let mut changes = HashMap::new();
                changes.insert(format!("hostpci{}", slot), String::new());
                apply_vm_changes(a, &vmid, &format!("remove-{}", slot), &changes)?;
            }
            other => a.message(&format!("未知选项：{}", other)),
        }
    }
}

pub fn vm_raw_args_menu(a: &mut App) -> Result<(), String> {
    let vmid = validate_vmid(&a.prompt("请输入 VMID"))?;
    if !vm_exists(&vmid) {
        return Err(format!("VM {} 不存在", vmid));
    }
    let cfg = read_pve_vm_config(&vmid)?;
    let current = cfg.get("args").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let shown = if current.is_empty() { "<未设置>" } else { &current };
    a.show_text("当前 VM args", shown);
    loop {
        a.header("高级 VM raw args", "原始 QEMU 参数；写入前后均运行 qm showcmd");
        a.item("1", "追加", "保留当前 args，在末尾追加");
        a.item("2", "替换", "用新值替换当前 args");
        a.item("3", "清空", "删除 args 属性");
        a.item("0", "返回", "不修改");
        let choice = a.prompt("请选择");
        match choice.trim() {
            "" | "0" => return Ok(()),
            "1" | "2" | "3" => {
                let value = if choice.trim() == "3" {
                    String::new()
                } else {
                    let raw = a.prompt("请输入 raw args，不要包含 args: 前缀");
                    let raw = raw.trim();
                    if raw.is_empty() {
                        return Err("未输入 raw args".to_string());
                    }
                    let raw = validate_raw_vm_args(raw)?;
                    if choice.trim() == "1" {
                        if current.is_empty() {
                            raw
                        } else {
                            validate_raw_vm_args(&format!("{} {}", current, raw))?
                        }
                    } else {
                        raw
                    }
                };
                let mut changes = HashMap::new();
                changes.insert("args".to_string(), value);
                apply_vm_changes(a, &vmid, "raw-qemu-args", &changes)?;
                return Ok(());
            }
            other => a.message(&format!("未知选项：{}", other)),
        }
    }
}

// ---- Synology USB boot args ----

pub fn safe_synology_image(path: &str) -> Result<String, String> {
    let p = path.trim();
    if !p.starts_with('/') {
        return Err("群晖 img 必须使用绝对路径".to_string());
    }
    let re = Regex::new(r"^[A-Za-z0-9_./:+-]+$").unwrap();
    if !re.is_match(p) {
        return Err("img 路径包含空格、逗号或其他不安全字符，请先重命名".to_string());
    }
    let md = fs::metadata(p).map_err(|_| "img 必须是非空普通文件".to_string())?;
    if !md.is_file() || md.len() == 0 {
        return Err("img 必须是非空普通文件".to_string());
    }
    let out = run_combined("qemu-img", &["info", "--output=json", p])
        .map_err(|e| format!("qemu-img 无法读取镜像：{}", e))?;
    let v: serde_json::Value = serde_json::from_str(&out)
        .map_err(|e| format!("qemu-img 无法读取镜像：{}", e))?;
    let format = v.get("format").and_then(|x| x.as_str()).unwrap_or("unknown");
    if format != "raw" {
        return Err(format!("群晖引导镜像必须是 raw，实际为 {}", format));
    }
    Ok(p.to_string())
}

pub fn next_free_boot_index(args: &str) -> usize {
    let re = Regex::new(r"bootindex=([0-9]+)").unwrap();
    let mut max = 0usize;
    for c in re.captures_iter(args) {
        if let Ok(n) = c[1].parse::<usize>() {
            if n >= max {
                max = n + 1;
            }
        }
    }
    max.max(1)
}

pub fn synology_managed_segment(image: &str, idx: usize, bootindex: usize) -> String {
    format!(
        "-device nec-usb-xhci,id=pvesail-xhci-{idx} -drive file={image},if=none,format=raw,id=pvesail-synoboot-{idx} -device usb-storage,bus=pvesail-xhci-{idx}.0,drive=pvesail-synoboot-{idx},bootindex={bootindex}"
    )
}

fn remove_managed_args_segment(args: &str, segment: &str) -> Result<String, String> {
    if segment.trim().is_empty() {
        return Err("缺少已记录的管理参数段".to_string());
    }
    let count = args.matches(segment).count();
    if count > 1 {
        return Err("当前 VM args 出现重复管理段，拒绝自动处理".to_string());
    }
    if count == 0 {
        return Err("当前 VM args 已被外部修改，找不到 PVESail 原管理段；已停止以免误删".to_string());
    }
    Ok(args.replace(segment, "").trim().to_string())
}

fn reconcile_managed_vm_args(args: &str, managed: &ManagedVmArgs) -> Result<String, String> {
    let action = managed.pending_action.trim();
    if action.is_empty() {
        return Ok(args.to_string());
    }
    let has_segment = !managed.segment.is_empty() && args.contains(&managed.segment);
    match action {
        "remove" => {
            if has_segment {
                return remove_managed_args_segment(args, &managed.segment);
            }
            if args.trim() == managed.previous_segment.trim() {
                return Ok(args.to_string());
            }
            Err("群晖 USB 参数与事务状态均不匹配，请人工检查 VM args".to_string())
        }
        "add" | "update" => {
            if has_segment {
                return Ok(args.to_string());
            }
            if !managed.previous_segment.is_empty() && args.trim() == managed.previous_segment.trim() {
                return Ok(args.to_string());
            }
            Err("群晖 USB 参数与事务状态均不匹配，请人工检查 VM args".to_string())
        }
        other => Err(format!("未知群晖 USB pending action：{}", other)),
    }
}

pub fn synology_usb_menu(a: &mut App) -> Result<(), String> {
    loop {
        a.header("群晖虚拟 USB 引导", "只管理 PVESail 自己生成的参数段，不覆盖其他 VM args");
        a.item("1", "添加或更新", "校验 raw img 后追加唯一 USB 引导段");
        a.item("2", "卸载", "只删除状态文件记录的管理段");
        a.item("0", "返回", "不修改");
        let choice = a.prompt("请选择");
        match choice.trim() {
            "" | "0" => return Ok(()),
            "1" => {
                let vmid = validate_vmid(&a.prompt("请输入 VMID"))?;
                if !vm_exists(&vmid) {
                    return Err(format!("VM {} 不存在", vmid));
                }
                let cfg = read_pve_vm_config(&vmid)?;
                let args = cfg.get("args").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let mut st = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
                if let Some(old) = st.synology.get(&vmid).cloned() {
                    if !old.pending_action.is_empty() {
                        let reconciled = reconcile_managed_vm_args(&args, &old)
                            .map_err(|e| format!("恢复上次未完成的群晖 USB 事务失败：{}", e))?;
                        if reconciled != args {
                            let mut ch = HashMap::new();
                            ch.insert("args".to_string(), reconciled.clone());
                            apply_vm_changes(a, &vmid, "synology-usb-reconcile", &ch)?;
                        }
                        if let Some(m) = st.synology.get_mut(&vmid) {
                            m.pending_action.clear();
                            m.previous_segment = reconciled.clone();
                        }
                        st.updated_at = now_rfc3339();
                        save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut st)?;
                    }
                }
                let img = safe_synology_image(&a.prompt("请输入 raw img 文件绝对路径"))?;
                let st_now = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
                let cfg_latest = read_pve_vm_config(&vmid)?;
                let current_args = cfg_latest.get("args").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let mut base = current_args.clone();
                if let Some(old) = st_now.synology.get(&vmid) {
                    if !old.segment.is_empty() && current_args.contains(&old.segment) {
                        base = remove_managed_args_segment(&current_args, &old.segment)?;
                    }
                }
                if base.contains("pvesail-xhci-") || base.contains("pvesail-synoboot-") {
                    return Err("当前 VM args 出现重复管理段，拒绝自动处理".to_string());
                }
                let bootindex = next_free_boot_index(&base);
                let idx = bootindex;
                let segment = synology_managed_segment(&img, idx, bootindex);
                let new_args = if base.trim().is_empty() {
                    segment.clone()
                } else {
                    format!("{} {}", base.trim(), segment)
                };
                validate_raw_vm_args(&new_args)?;
                let mut st = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
                let prev = st.synology.get(&vmid).cloned();
                st.synology.insert(
                    vmid.clone(),
                    ManagedVmArgs {
                        segment: segment.clone(),
                        image_path: img.clone(),
                        previous_segment: prev.as_ref().map(|x| x.previous_segment.clone()).unwrap_or_else(|| current_args.clone()),
                        previous_image_path: prev.as_ref().map(|x| x.image_path.clone()).unwrap_or_default(),
                        pending_action: "add".to_string(),
                        updated_at: now_rfc3339(),
                    },
                );
                st.updated_at = now_rfc3339();
                save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut st)?;
                let mut ch = HashMap::new();
                ch.insert("args".to_string(), new_args);
                let res = apply_vm_changes(a, &vmid, "synology-usb", &ch);
                if let Err(e) = res {
                    if let Ok(mut st) = load_passthrough_state(PASSTHROUGH_STATE_PATH) {
                        if e == ERR_CANCELLED {
                            match prev {
                                Some(p) => {
                                    st.synology.insert(vmid.clone(), p);
                                }
                                None => {
                                    st.synology.remove(&vmid);
                                }
                            }
                        } else if let Some(m) = st.synology.get_mut(&vmid) {
                            m.pending_action = "remove".to_string();
                        }
                        let _ = save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut st);
                    }
                    return Err(e);
                }
                let mut st = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
                if let Some(m) = st.synology.get_mut(&vmid) {
                    m.pending_action.clear();
                    m.previous_segment = current_args;
                    m.updated_at = now_rfc3339();
                }
                st.updated_at = now_rfc3339();
                save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut st)?;
                a.message(&format!("群晖 USB 引导段已写入 VM {}。\n镜像：{}", vmid, img));
            }
            "2" => {
                let vmid = validate_vmid(&a.prompt("请输入 VMID"))?;
                if !vm_exists(&vmid) {
                    return Err(format!("VM {} 不存在", vmid));
                }
                let cfg = read_pve_vm_config(&vmid)?;
                let args = cfg.get("args").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let st = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
                let Some(old) = st.synology.get(&vmid).cloned() else {
                    return Err(format!("VM {} 没有 PVESail 管理的群晖参数段", vmid));
                };
                if old.segment.trim().is_empty() {
                    return Err(format!("VM {} 没有 PVESail 管理的群晖参数段", vmid));
                }
                let new_args = remove_managed_args_segment(&args, &old.segment)?;
                validate_raw_vm_args(&new_args)?;
                let mut st = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
                if let Some(m) = st.synology.get_mut(&vmid) {
                    m.pending_action = "remove".to_string();
                    m.previous_segment = args.clone();
                }
                st.updated_at = now_rfc3339();
                save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut st)?;
                let mut ch = HashMap::new();
                ch.insert("args".to_string(), new_args);
                let res = apply_vm_changes(a, &vmid, "synology-usb-remove", &ch);
                if let Err(e) = res {
                    if e == ERR_CANCELLED {
                        if let Ok(mut st) = load_passthrough_state(PASSTHROUGH_STATE_PATH) {
                            st.synology.insert(vmid.clone(), old);
                            let _ = save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut st);
                        }
                    }
                    return Err(e);
                }
                let mut st = load_passthrough_state(PASSTHROUGH_STATE_PATH)?;
                st.synology.remove(&vmid);
                st.updated_at = now_rfc3339();
                save_passthrough_state(PASSTHROUGH_STATE_PATH, &mut st)?;
                a.message(&format!("群晖 USB 引导段已从 VM {} 移除。", vmid));
            }
            other => a.message(&format!("未知选项：{}", other)),
        }
    }
}

// ---- PCI IDs / Intel firmware / integrated assets ----

pub fn update_pci_ids(a: &mut App) -> Result<(), String> {
    if !a.confirm("将执行 update-pciids 更新 PCI 设备 ID 数据库。继续？") {
        return Err(ERR_CANCELLED.to_string());
    }
    let before_path = pci_ids_database_path();
    let before = if before_path.is_empty() {
        "首次安装".to_string()
    } else {
        file_sha256(&before_path).unwrap_or_default()
    };
    if crate::util::look_path("update-pciids").is_none() {
        run_live("apt-get", &["update"], &[]).map_err(|e| format!("更新 APT 索引失败：{}", e))?;
        run_live(
            "apt-get",
            &["install", "-y", "pciutils"],
            &[("DEBIAN_FRONTEND", "noninteractive")],
        )
        .map_err(|e| format!("安装 pciutils 失败：{}", e))?;
    }
    run_live("update-pciids", &[], &[]).map_err(|e| format!("update-pciids 失败：{}", e))?;
    let path = pci_ids_database_path();
    if path.is_empty() {
        return Err("update-pciids 完成后仍未找到可用 pci.ids 数据库".to_string());
    }
    let verify = command_output("lspci", &["-Dnn"]);
    if verify.trim().is_empty() {
        return Err("pci.ids 更新后 lspci -Dnn 无输出".to_string());
    }
    let after = file_sha256(&path).unwrap_or_default();
    write_state_event(
        "passthrough-update-pciids",
        &format!("path={},before={},after={}", path, before, after),
    );
    a.message(&format!(
        "PCI ID 数据库已更新并通过 lspci 验证。\n路径：{}\n更新前 SHA256：{}\n更新后 SHA256：{}",
        path, before, after
    ));
    Ok(())
}

pub fn update_intel_firmware(a: &mut App) -> Result<(), String> {
    crate::util::require_amd64("Intel 核显固件更新")?;
    let provider = if Path::new("/usr/share/proxmox-ve/pve-apt-hook").exists() {
        "pve-firmware"
    } else {
        "firmware-misc-nonfree"
    };
    if !a.confirm(&format!(
        "将安装/更新 Intel 核显固件提供包 {}，并验证 GuC/HuC。继续？",
        provider
    )) {
        return Err(ERR_CANCELLED.to_string());
    }
    run_live("apt-get", &["update"], &[]).map_err(|e| format!("更新 APT 索引失败：{}", e))?;
    run_live(
        "apt-get",
        &["install", "-y", "--no-remove", provider],
        &[("DEBIAN_FRONTEND", "noninteractive")],
    )
    .map_err(|e| format!("安装/更新 {} 失败：{}", provider, e))?;
    let ver = command_output("dpkg-query", &["-W", "-f=${Version}", provider]);
    let ver = ver.trim().to_string();
    if ver.is_empty() || ver.contains("no packages found") {
        return Err(format!("{} 安装后无法读取版本", provider));
    }
    let mut guc = 0usize;
    let mut huc = 0usize;
    if let Ok(rd) = fs::read_dir("/lib/firmware/i915") {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.contains("guc") {
                guc += 1;
            }
            if n.contains("huc") {
                huc += 1;
            }
        }
    }
    run_live("update-initramfs", &["-u", "-k", "all"], &[])
        .map_err(|e| format!("刷新 initramfs 失败：{}", e))?;
    write_state_event(
        "passthrough-intel-firmware",
        &format!("package={},version={},guc={},huc={}", provider, ver, guc, huc),
    );
    a.message(&format!(
        "Intel 核显固件已更新并验证。\n固件提供包：{} {}\nGuC 文件：{}\nHuC 文件：{}",
        provider, ver, guc, huc
    ));
    Ok(())
}

pub fn export_integrated_assets(a: &mut App) -> Result<(), String> {
    let differ = crate::assets::integrated_assets_differ();
    if !differ.is_empty() {
        if !a.confirm(&format!(
            "以下已导出文件与内置版本不同，将先备份再覆盖：\n- {}\n\n继续？",
            differ.join("\n- ")
        )) {
            return Err(ERR_CANCELLED.to_string());
        }
    }
    crate::assets::ensure_integrated_assets()?;
    write_state_event("passthrough-integrated-assets-exported", "ok");
    let report = crate::assets::integrated_assets_report();
    a.show_text("内置附件（仅导出，不自动安装）", &report);
    Ok(())
}

// ---- AMD GPU reset hook + diagnostics ----

fn local_snippets_enabled() -> bool {
    let Ok(text) = fs::read_to_string("/etc/pve/storage.cfg") else { return false };
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if line.trim() == "dir: local" {
            for l in lines.iter().skip(i + 1).take(30) {
                if l.trim_start().starts_with("dir:") || l.trim_start().starts_with("lvmthin:") || l.trim_start().starts_with("zfspool:") || l.trim_start().starts_with("rbd:") {
                    break;
                }
                if let Some((k, v)) = l.trim().split_once(' ') {
                    if k == "content" {
                        let wrapped = format!(",{},", v.replace(' ', ""));
                        if wrapped.contains(",snippets,") {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

fn local_snippets_status() -> String {
    match fs::read_to_string("/etc/pve/storage.cfg") {
        Err(_) => "未能读取 /etc/pve/storage.cfg，无法确认 local 是否启用 snippets".to_string(),
        Ok(_) => {
            if local_snippets_enabled() {
                "local 存储已启用 snippets，可使用 local:snippets hookscript".to_string()
            } else {
                "警告：local 存储未确认启用 snippets；如 VM 启动提示 hookscript volume 不存在，请先在 PVE 存储中启用 snippets 内容类型".to_string()
            }
        }
    }
}

pub fn amd_gpu_reset_hook_script(vmid: &str, gpu_bdf: &str, audio_bdf: &str, disable_d3cold: bool) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\"'\"'"));
    let template = crate::assets::AMD_GPU_RESET_HOOK_TEMPLATE;
    let mut out = template.to_string();
    out = out.replace("VMID=%q", &format!("VMID={}", quote(vmid)));
    out = out.replace("GPU_BDF=%q", &format!("GPU_BDF={}", quote(gpu_bdf)));
    out = out.replace("AUDIO_BDF=%q", &format!("AUDIO_BDF={}", quote(audio_bdf)));
    out = out.replace(
        "DISABLE_D3COLD=%q",
        &format!("DISABLE_D3COLD={}", if disable_d3cold { "1" } else { "0" }),
    );
    out
}

fn validate_generated_hook_script(script: &str) -> Result<(), String> {
    if script.contains("%%") {
        return Err("生成的 hookscript 包含未转义的 %% 占位符".to_string());
    }
    let path = std::env::temp_dir().join(format!(
        "pvesail-amd-hook-{}-{}.sh",
        std::process::id(),
        now_stamp_with_nanos()
    ));
    let p = path.to_string_lossy().into_owned();
    write_file_atomic(&p, script.as_bytes(), 0o755)?;
    let syntax = run_combined("bash", &["-n", &p]);
    if let Err(e) = syntax {
        let _ = fs::remove_file(&p);
        return Err(format!("生成的 hookscript 语法无效：{}", e.trim()));
    }
    let dry = run_combined_env("bash", &[&p, "100", "pre-start"], &[("PVESAIL_DRY_RUN", "1")]);
    let _ = fs::remove_file(&p);
    let out = match dry {
        Ok(o) => o,
        Err(e) => return Err(format!("生成的 hookscript dry-run 失败：{}", e.trim())),
    };
    if out.contains("%s") || !out.contains("phase=pre-start") {
        return Err(format!("生成的 hookscript dry-run 输出异常：{}", out.trim()));
    }
    Ok(())
}

fn pci_device_report(label: &str, bdf: &str) -> String {
    let base = format!("/sys/bus/pci/devices/{}", bdf);
    let vendor = read_trim(&format!("{}/vendor", base)).to_lowercase();
    let device = read_trim(&format!("{}/device", base)).to_lowercase();
    let class = read_trim(&format!("{}/class", base)).to_lowercase();
    let mut out = format!(
        "{} {} vendor={} device={} class={}\n",
        label,
        bdf,
        vendor.trim_start_matches("0x"),
        device.trim_start_matches("0x"),
        class.trim_start_matches("0x")
    );
    let lspci = command_output("lspci", &["-s", bdf, "-nn"]);
    let lspci = lspci.trim();
    if lspci.is_empty() {
        out.push_str("  lspci: 未读取到 lspci 输出\n");
    } else {
        out.push_str(&format!("  lspci: {}\n", lspci));
    }
    let driver = fs::read_link(format!("{}/driver", base))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "未绑定".to_string());
    out.push_str(&format!("  driver: {}\n", driver));
    let group = fs::read_link(format!("{}/iommu_group", base))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    match group {
        Some(g) => out.push_str(&format!("  iommu_group: {}\n", g)),
        None => out.push_str("  iommu_group: 未读取到\n"),
    }
    let d3 = fs::read_to_string(format!("{}/d3cold_allowed", base));
    match d3 {
        Ok(v) => out.push_str(&format!("  d3cold_allowed: {}\n", v.trim())),
        Err(_) => out.push_str("  d3cold_allowed: 不支持或不可读\n"),
    }
    let reset = format!("{}/reset", base);
    if Path::new(&reset).exists() && fs::metadata(&reset).map(|m| m.permissions().mode() & 0o200 != 0).unwrap_or(false) {
        out.push_str("  reset: sysfs reset 文件可写（hook 默认不直接写 reset，避免放大 hang 风险）\n");
    } else {
        out.push_str("  reset: 未发现可写 sysfs reset 文件\n");
    }
    out
}

fn amd_gpu_reset_diagnostic_report(vmid: &str, gpu_bdf: &str, audio_bdf: &str) -> String {
    let mut out = String::new();
    let conf_path = format!("/etc/pve/qemu-server/{}.conf", vmid);
    out.push_str("VM 配置摘录：\n");
    match fs::read_to_string(&conf_path) {
        Ok(text) => {
            let mut seen = false;
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("hostpci") || trimmed.starts_with("hookscript:") {
                    out.push_str(trimmed);
                    out.push('\n');
                    seen = true;
                }
            }
            if !seen {
                out.push_str("未在 VM 配置中看到 hostpci/hookscript 行，请确认该 VM 已配置 PCI 直通。\n");
            }
        }
        Err(_) => out.push_str(&format!("无法读取 {}\n", conf_path)),
    }
    out.push_str("\nlocal snippets 状态：\n");
    out.push_str(&local_snippets_status());
    out.push('\n');
    out.push_str("\nPCI 设备状态：\n");
    out.push_str(&pci_device_report("GPU", gpu_bdf));
    if !audio_bdf.trim().is_empty() {
        out.push_str(&pci_device_report("Audio", audio_bdf));
    }
    out.push_str("\n近期内核相关日志：\n");
    let cmd = "journalctl -k -n 160 --no-pager 2>/dev/null | grep -Ei 'vfio|amdgpu|iommu|reset|d3cold|amd' | tail -n 35 || true";
    let logs = command_output("sh", &["-c", cmd]);
    if logs.trim().is_empty() {
        out.push_str("未读取到相关内核日志。\n");
    } else {
        out.push_str(logs.trim_end());
        out.push('\n');
    }
    out
}

fn vm_hostpci_references_bdf(vmid: &str, bdf: &str) -> Result<bool, String> {
    let conf = format!("/etc/pve/qemu-server/{}.conf", vmid);
    let text = fs::read_to_string(&conf).map_err(|_| format!("VM 配置不存在：{}", vmid))?;
    for line in active_host_pci_lines(&text) {
        if hostpci_line_references_bdf(&line, bdf) {
            return Ok(true);
        }
        let dev = read_trim(&format!("/sys/bus/pci/devices/{}/device", bdf))
            .to_lowercase()
            .trim_start_matches("0x")
            .to_string();
        if !dev.is_empty() && line.to_lowercase().contains(&format!("1002:{}", dev)) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn amd_gpu_reset_hook_wizard(a: &mut App) -> Result<(), String> {
    let lspci = command_output("lspci", &["-Dnn"]);
    let mut amd_lines = Vec::new();
    for line in lspci.lines() {
        let lower = line.to_lowercase();
        if lower.contains("amd") || lower.contains("ati") || lower.contains("1002:") || lower.contains("radeon") {
            amd_lines.push(line.to_string());
        }
    }
    if amd_lines.is_empty() {
        return Err("未读取到 AMD/ATI PCI 设备。".to_string());
    }
    let intro = "AMD 核显/GPU 重置保护用于处理这类场景：GPU 直通第一次能用，VM 关机或重启后 HDMI/DP 物理输出失效、VM 起不来，甚至宿主机卡死。\n\n该功能会为指定 VM 创建 hookscript：\n- pre-start：先尝试让指定 AMD GPU/HDMI Audio 回到宿主机驱动完成一次 PCIe 初始化，再明确交给 vfio-pci。\n- post-stop：把设备从 vfio-pci 解绑定，并尝试回绑 amdgpu/snd_hda_intel，让设备回到更接近宿主机启动后的状态。\n- hook 使用 driver_override 明确切换驱动，并把日志写入 /var/log/pvesail-amd-gpu-reset-<vmid>.log。\n- 可选：对指定 PCI 设备设置 d3cold_allowed=0，减少低电源状态恢复失败。\n\n限制：在来宾系统内部点击重启通常不会完整触发 Proxmox post-stop；如果必须支持 Windows 内部重启，还需要配合来宾侧关机/重启脚本先禁用 AMD 显示设备，开机后再启用。\n\n风险：BDF 填错、GPU 已卡死、宿主机正在使用该 GPU、或平台 reset 支持差，都可能导致宿主机失去显示、VM 启动失败或系统 hang。这个入口只给已经遇到 AMD reset 问题的用户手动使用。\n\n验收状态：代码、假 sysfs dry-run 和回滚测试已完成；当前 PVE 现场没有 AMD GPU，因此尚未完成 AMD 真实硬件验证。\n\n当前 AMD/ATI PCI 设备：\n";
    a.show_text("AMD 核显/GPU 重置保护", &format!("{}{}", intro, amd_lines.join("\n")));
    let vmid = validate_vmid(&a.prompt("请输入要挂载 hookscript 的 VMID"))?;
    if !vm_exists(&vmid) {
        return Err(format!("VM 配置不存在：{}", vmid));
    }
    vm_is_stopped(&vmid)?;
    let cfg = read_pve_vm_config(&vmid)?;
    let expected_hook = format!("{}{}.sh", AMD_HOOK_URI_PREFIX, vmid);
    let existing_hook = cfg.get("hookscript").and_then(|v| v.as_str()).unwrap_or("");
    if !existing_hook.is_empty() && existing_hook != expected_hook {
        return Err(format!("VM {} 已配置其他 hookscript，拒绝覆盖：{}", vmid, existing_hook));
    }
    if !local_snippets_enabled() {
        return Err("local 存储未启用 snippets 内容类型，拒绝创建无法加载的 hookscript".to_string());
    }
    let gpu_input = a.prompt("请输入 AMD GPU BDF，例如 0000:10:00.0 或 10:00.0");
    let gpu = normalize_bdf(&gpu_input).map_err(|_| "GPU BDF 格式不正确".to_string())?;
    if !Path::new(&format!("/sys/bus/pci/devices/{}", gpu)).exists() {
        return Err(format!("PCI 设备不存在：{}", gpu));
    }
    let (gpu_vendor, gpu_class) = pci_vendor_and_class(&gpu)?;
    if gpu_vendor != "1002" || !gpu_class.starts_with("03") {
        return Err(format!(
            "所选 GPU 不是 AMD 显示控制器：vendor={} class={}",
            gpu_vendor, gpu_class
        ));
    }
    let audio_input = a.prompt("请输入 HDMI/DP Audio BDF，可留空，例如 0000:10:00.1");
    let audio = if audio_input.trim().is_empty() {
        String::new()
    } else {
        let a_bdf = normalize_bdf(&audio_input).map_err(|_| "Audio BDF 格式不正确".to_string())?;
        if !Path::new(&format!("/sys/bus/pci/devices/{}", a_bdf)).exists() {
            return Err(format!("PCI 设备不存在：{}", a_bdf));
        }
        let (av, ac) = pci_vendor_and_class(&a_bdf)?;
        if av != "1002" || !ac.starts_with("04") {
            return Err(format!(
                "所选 Audio 不是 AMD HDMI/DP audio：vendor={} class={}",
                av, ac
            ));
        }
        if !same_pci_slot(&gpu, &a_bdf) {
            return Err(format!("GPU {} 与 Audio {} 不属于同一个 PCI slot", gpu, a_bdf));
        }
        let gpu_group = pci_iommu_group(&gpu);
        let audio_group = pci_iommu_group(&a_bdf);
        if gpu_group == "unknown" || audio_group == "unknown" || gpu_group != audio_group {
            return Err(format!(
                "GPU/audio IOMMU group 不一致或不可读：gpu={} audio={}",
                gpu_group, audio_group
            ));
        }
        a_bdf
    };
    if !vm_hostpci_references_bdf(&vmid, &gpu)? {
        return Err(format!("VM {} 的 hostpci 未引用 GPU {}", vmid, gpu));
    }
    if !audio.is_empty() && !vm_hostpci_references_bdf(&vmid, &audio)? {
        return Err(format!("VM {} 的 hostpci 未引用 Audio {}", vmid, audio));
    }
    let answer = a.prompt("是否在 hook 中设置 d3cold_allowed=0？[y/N]");
    let disable_d3cold = matches!(answer.trim().to_lowercase().as_str(), "y" | "yes");
    a.show_text("AMD GPU 直通诊断", &amd_gpu_reset_diagnostic_report(&vmid, &gpu, &audio));
    let script = amd_gpu_reset_hook_script(&vmid, &gpu, &audio, disable_d3cold);
    validate_generated_hook_script(&script)?;
    let snippet = format!("{}{}.sh", AMD_SNIPPET_PREFIX, vmid);
    let uri = format!("{}{}.sh", AMD_HOOK_URI_PREFIX, vmid);
    let mut plan = format!(
        "将执行以下操作：\n- 创建 {}\n- 备份并修改 /etc/pve/qemu-server/{}.conf\n- 设置 VM hookscript: {}\n- hook 日志: /var/log/pvesail-amd-gpu-reset-{}.log\n- GPU: {}\n- Audio: {}\n",
        snippet, vmid, uri, vmid, gpu, if audio.is_empty() { "(none)" } else { &audio }
    );
    if disable_d3cold {
        plan.push_str("- hook 中会设置 d3cold_allowed=0\n");
    }
    plan.push_str(&format!("\n{}\n请确认这些 BDF 属于要直通给该 VM 的 AMD GPU 及其 HDMI/DP Audio。", local_snippets_status()));
    if !a.confirm(&format!("{}\n继续？", plan)) {
        return Err(ERR_CANCELLED.to_string());
    }
    let conf = format!("/etc/pve/qemu-server/{}.conf", vmid);
    let backup = backup_files("amd-gpu-reset-hook", &[conf, snippet.clone()])?;
    // Only snapshot the snippet file; VM config rollback is handled by qm + digest in apply_vm_changes.
    let snippet_snaps = capture_file_snapshots(&[snippet.clone()])?;
    write_file_atomic(&snippet, script.as_bytes(), 0o755)?;
    let mut ch = HashMap::new();
    ch.insert("hookscript".to_string(), uri);
    if let Err(e) = apply_vm_changes(a, &vmid, "amd-gpu-reset-hook", &ch) {
        let _ = restore_file_snapshots(&snippet_snaps);
        return Err(e);
    }
    write_state_event(
        "passthrough-amd-gpu-reset-hook",
        &format!("vmid={},gpu={},audio={},backup={}", vmid, gpu, audio, backup),
    );
    a.message(&format!(
        "AMD GPU 重置保护 hookscript 已写入并挂载到 VM {}。\n\nVM 属性备份与变更已记录到直通状态文件。\n日志：/var/log/pvesail-amd-gpu-reset-{}.log\n\n建议先完整关闭 VM，再启动测试；如果 GPU 已经卡死，可能需要先重启宿主机恢复。来宾系统内部重启不一定触发 Proxmox post-stop，Windows 场景建议再配合来宾侧禁用/启用 AMD 显示设备脚本。",
        vmid, vmid
    ));
    Ok(())
}

fn remove_amd_reset_hook(a: &mut App) -> Result<(), String> {
    let vmid = validate_vmid(&a.prompt("请输入 VMID"))?;
    if !vm_exists(&vmid) {
        return Err(format!("VM 配置不存在：{}", vmid));
    }
    vm_is_stopped(&vmid)?;
    let cfg = read_pve_vm_config(&vmid)?;
    let hook = cfg.get("hookscript").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let expected = format!("{}{}.sh", AMD_HOOK_URI_PREFIX, vmid);
    if hook != expected {
        let shown = if hook.is_empty() { "未设置" } else { &hook };
        return Err(format!(
            "VM {} 当前 hookscript 不是 PVESail 管理值，拒绝删除：{}",
            vmid, shown
        ));
    }
    let conf = format!("/etc/pve/qemu-server/{}.conf", vmid);
    let snippet = format!("{}{}.sh", AMD_SNIPPET_PREFIX, vmid);
    let files = vec![conf, snippet.clone()];
    let backup = backup_files("amd-gpu-reset-hook-remove", &files)?;
    let mut ch = HashMap::new();
    ch.insert("hookscript".to_string(), String::new());
    apply_vm_changes(a, &vmid, "amd-reset-hook-remove", &ch)?;
    if Path::new(&snippet).exists() {
        if let Err(e) = fs::remove_file(&snippet) {
            let mut rb = HashMap::new();
            rb.insert("hookscript".to_string(), hook);
            let _ = apply_vm_changes(a, &vmid, "amd-reset-hook-remove-rollback", &rb);
            return Err(format!("删除 hookscript 文件失败，已尝试恢复 VM hookscript 属性：{}", e));
        }
    }
    write_state_event(
        "passthrough-amd-gpu-reset-hook-removed",
        &format!("vmid={},backup={}", vmid, backup),
    );
    a.message(&format!("VM {} 的 PVESail AMD reset hookscript 已卸载。", vmid));
    Ok(())
}

pub fn amd_gpu_reset_menu(a: &mut App) -> Result<(), String> {
    loop {
        a.header("AMD GPU 重置保护（高风险）", "当前主机无 AMD GPU：功能已做代码/模拟验收，AMD 实机未验证");
        a.item("1", "安装重置 hookscript", "严格验证 AMD GPU/audio、VM 引用和 snippets");
        a.item("2", "卸载 PVESail hookscript", "只删除本工具管理的 hookscript 属性和文件");
        a.item("0", "返回", "不修改");
        let choice = a.prompt("请选择");
        match choice.trim() {
            "" | "0" => return Ok(()),
            "1" => {
                if let Err(e) = amd_gpu_reset_hook_wizard(a) {
                    a.message(&format!("错误：{}", e));
                }
            }
            "2" => {
                if let Err(e) = remove_amd_reset_hook(a) {
                    a.message(&format!("错误：{}", e));
                }
            }
            other => a.message(&format!("未知选项：{}", other)),
        }
    }
}

impl App {
    pub fn passthrough_menu(&mut self) -> Result<(), String> {
        loop {
            self.header("PVE 直通设置", "IOMMU、整卡直通、显式 SR-IOV、群晖 USB 引导");
            self.item("1", "系统 IOMMU / 核显模式配置", "整卡直通与 SR-IOV 分支选择；默认不启用 SR-IOV");
            self.item("2", "更新 PVE 系统的 PCI 设备 ID", "update-pciids");
            self.item("3", "更新 PVE 系统的 Intel 核显固件", "PVE 使用 pve-firmware，避免移除 proxmox-ve");
            self.item("4", "虚拟机 GPU 直通或 SR-IOV 向导", "整卡、Linux/FNOS VF、Windows VF 的事务配置");
            self.item("5", "高级 VM raw args", "查看、追加、替换、清空，qm showcmd 验证");
            self.item("6", "群晖虚拟 USB 引导", "只增删 PVESail 管理的 USB boot args 段");
            self.item("7", "AMD 核显/GPU 重置保护（高风险，未实机验证）", "已完成模拟/回滚测试；当前现场无 AMD GPU");
            self.item("8", "导出内置附件（不自动安装）", "附来源、版本、许可证和 SHA256 manifest");
            self.item("0", "返回", "回到主菜单");
            let choice = self.prompt("请选择");
            match choice.trim() {
                "" | "0" => return Ok(()),
                "1" => self.passthrough_gpu_mode_menu()?,
                "2" => {
                    if let Err(e) = update_pci_ids(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "3" => {
                    if let Err(e) = update_intel_firmware(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "4" => {
                    if let Err(e) = vm_gpu_wizard(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "5" => {
                    if let Err(e) = vm_raw_args_menu(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "6" => {
                    if let Err(e) = synology_usb_menu(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "7" => self.amd_gpu_reset_menu()?,
                "8" => {
                    if let Err(e) = export_integrated_assets(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                other => self.message(&format!("未知选项：{}", other)),
            }
        }
    }

    pub fn passthrough_gpu_mode_menu(&mut self) -> Result<(), String> {
        loop {
            self.header("IOMMU / 核显模式", "整卡直通与 SR-IOV 必须明确选择；直接回车不执行");
            self.item("1", "配置 Intel 整卡 VFIO 直通", "选择核显、备份并配置驱动绑定；重启后验证");
            self.item("2", "查看/验证 Intel 核显 SR-IOV 状态", "当前/下次内核、DKMS、PF/VF 驱动、数量和阶段");
            self.item("3", "安装/续跑 Intel 核显 SR-IOV", "按 GPU 与下次启动内核选版，运行时选择 1-7 个 VF");
            self.item("4", "停用 SR-IOV 并保留 DKMS", "清理 VF 与 SR-IOV 配置；不配置整卡 VFIO 绑定");
            self.item("5", "彻底卸载 SR-IOV DKMS", "清理 SR-IOV 配置与 i915-sriov-dkms 软件包");
            self.item("6", "验证整卡 VFIO 状态", "重启后检查目标设备、vfio-pci 驱动、IOMMU 与 VF");
            self.item("7", "撤销整卡 VFIO，恢复宿主机核显", "移除工具管理的绑定与黑名单，重启后恢复");
            self.item("8", "仅配置 IOMMU / VFIO 基础参数", "保留通用入口；不绑定显卡，不等于整卡 VFIO 已就绪");
            self.item("0", "返回", "不修改系统");
            let choice = self.prompt("请选择");
            match choice.trim() {
                "" | "0" => return Ok(()),
                "1" => {
                    if let Err(e) = configure_intel_whole_gpu(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "2" => {
                    if let Err(e) = crate::util::require_amd64("Intel 核显 SR-IOV 状态") {
                        self.message(&format!("错误：{}", e));
                    } else {
                        let text = extended_i915_sriov_status_text();
                        self.show_text("Intel 核显 SR-IOV 状态", &text);
                    }
                }
                "3" => {
                    if let Err(e) = configure_sriov(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "4" => {
                    if let Err(e) = configure_whole_gpu_mode(self, false) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "5" => {
                    if let Err(e) = configure_whole_gpu_mode(self, true) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "6" => {
                    if let Err(e) = verify_intel_whole_gpu(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "7" => {
                    if let Err(e) = disable_intel_whole_gpu(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "8" => {
                    if let Err(e) = enable_iommu(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                other => self.message(&format!("未知选项：{}", other)),
            }
        }
    }

    pub fn amd_gpu_reset_menu(&mut self) -> Result<(), String> {
        amd_gpu_reset_menu(self)
    }
}

pub fn passthrough_menu(a: &mut App) -> Result<(), String> {
    a.passthrough_menu()
}
