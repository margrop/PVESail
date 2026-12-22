//! Embedded assets, scripts and manifest handling.

use std::fs;
use std::path::Path;

use crate::util::{backup_files, format_bytes, now_rfc3339, sha256_hex, write_file_atomic};

pub const ASSETS_DIR: &str = "/var/lib/pvesail/assets";

pub const OVERVIEW_BASELINE_SCRIPT: &str = include_str!("templates/overview_baseline_cache.sh");
pub const DISK_SMART_CACHE_SCRIPT: &str = include_str!("templates/disk_smart_cache.sh");
pub const AMD_GPU_RESET_HOOK_TEMPLATE: &str = include_str!("templates/amd_gpu_reset_hook.sh");

/// (file name, Chinese description) — matches the original embedded asset table.
pub const ASSET_LIST: &[(&str, &str)] = &[
    (
        "it87-20f2f2f4c92c.tar.gz",
        "IT87/IT86xx Super I/O 风扇传感器 DKMS 源码归档（仅导出，不自动安装）",
    ),
    (
        "nct6687d-4d1600ba5662.tar.gz",
        "NCT6687D 风扇传感器 DKMS 源码归档（仅导出，不自动安装）",
    ),
    (
        "it5571-ec-hwmon-0.1.tar.gz",
        "IT5571 EC hwmon 实验源码归档（仅导出，默认流程禁用）",
    ),
    (
        "amd-lucienne-cezanne-barcelo-gop-vbios.rom",
        "AMD Lucienne/Cezanne/Barcelo GOP vBIOS",
    ),
    ("amd-phoenix-gop-vbios.rom", "AMD Phoenix GOP vBIOS"),
    ("amd-raphael-gop-vbios.rom", "AMD Raphael GOP vBIOS"),
    (
        "radeon-reset-bug-fix-service-v0.1.7.zip",
        "Windows 来宾侧 RadeonResetBugFixService v0.1.7",
    ),
];

pub fn asset_data(name: &str) -> Option<&'static [u8]> {
    match name {
        "it87-20f2f2f4c92c.tar.gz" => {
            Some(include_bytes!("../assets/it87-20f2f2f4c92c.tar.gz"))
        }
        "nct6687d-4d1600ba5662.tar.gz" => {
            Some(include_bytes!("../assets/nct6687d-4d1600ba5662.tar.gz"))
        }
        "it5571-ec-hwmon-0.1.tar.gz" => {
            Some(include_bytes!("../assets/it5571-ec-hwmon-0.1.tar.gz"))
        }
        "amd-lucienne-cezanne-barcelo-gop-vbios.rom" => {
            Some(include_bytes!("../assets/amd-lucienne-cezanne-barcelo-gop-vbios.rom"))
        }
        "amd-phoenix-gop-vbios.rom" => {
            Some(include_bytes!("../assets/amd-phoenix-gop-vbios.rom"))
        }
        "amd-raphael-gop-vbios.rom" => {
            Some(include_bytes!("../assets/amd-raphael-gop-vbios.rom"))
        }
        "radeon-reset-bug-fix-service-v0.1.7.zip" => {
            Some(include_bytes!("../assets/radeon-reset-bug-fix-service-v0.1.7.zip"))
        }
        _ => None,
    }
}

/// Returns (source, version, license) for an embedded asset.
pub fn integrated_asset_provenance(name: &str) -> (&'static str, &'static str, &'static str) {
    let base = Path::new(name)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    if base.starts_with("it87-") {
        (
            "https://github.com/frankcrawford/it87",
            "20f2f2f4c92c",
            "GPL-2.0-or-later (COPYING v2; dkms.conf modified)",
        )
    } else if base.starts_with("nct6687d-") {
        (
            "https://github.com/Fred78290/nct6687d",
            "4d1600ba5662",
            "GPL-2.0-or-later (LICENSE v2)",
        )
    } else if base.starts_with("it5571-ec-hwmon-") {
        (
            "PVE Assist internal driver (no public upstream)",
            "0.1",
            "GPL-2.0-only (COPYING lacks full license text)",
        )
    } else if base.starts_with("radeon-reset-") {
        (
            "https://github.com/inga-lovinde/RadeonResetBugFix/releases/tag/v0.1.7",
            "0.1.7",
            "Apache-2.0 (EXE; custom BAT wrapper unlicensed)",
        )
    } else if base == "amd-lucienne-cezanne-barcelo-gop-vbios.rom" {
        (
            "PVE Assist composite ROM: AMD Barcelo/Lucienne/Cezanne VBIOS + AMD GOP 2.23.0.17.10 (no public upstream)",
            "VER017.010.000.031 / GOP 2.23.0.17.10",
            "AMD binary license (modified composite; redistribution unverified)",
        )
    } else if base == "amd-phoenix-gop-vbios.rom" {
        (
            "PVE Assist composite ROM: AMD Phoenix VBIOS + AMD GOP 3.8.8 (no public upstream)",
            "VER022.012.000.027 / GOP 3.8.8",
            "AMD binary license (modified composite; redistribution unverified)",
        )
    } else if base == "amd-raphael-gop-vbios.rom" {
        (
            "PVE Assist composite ROM: AMD Raphael VBIOS + AMD GOP 3.8.8 (closest public: isc30/ryzen-gpu-passthrough-proxmox)",
            "VER032.019.000.008 / GOP 3.8.8",
            "AMD binary license (modified composite; redistribution unverified)",
        )
    } else {
        (
            "embedded",
            "unknown",
            "upstream binary terms; review before redistribution",
        )
    }
}

pub fn integrated_assets_manifest_data() -> String {
    #[derive(serde::Serialize)]
    struct Entry {
        name: String,
        description: String,
        source: String,
        version: String,
        license: String,
        sha256: String,
        size: usize,
    }
    #[derive(serde::Serialize)]
    struct Manifest {
        schema: i32,
        generated_at: String,
        notice: String,
        assets: Vec<Entry>,
    }
    let mut assets = Vec::new();
    for (name, desc) in ASSET_LIST {
        let data = asset_data(name).unwrap_or(&[]);
        let (source, version, license) = integrated_asset_provenance(name);
        assets.push(Entry {
            name: format!("assets/{}", name),
            description: desc.to_string(),
            source: source.to_string(),
            version: version.to_string(),
            license: license.to_string(),
            sha256: sha256_hex(data),
            size: data.len(),
        });
    }
    let manifest = Manifest {
        schema: 1,
        generated_at: now_rfc3339(),
        notice: "Export only. PVESail does not automatically install these files from the passthrough asset menu.".to_string(),
        assets,
    };
    let mut s = serde_json::to_string_pretty(&manifest).unwrap_or_default();
    s.push('\n');
    s
}

/// Returns names of embedded assets whose exported copy exists and differs.
pub fn integrated_assets_differ() -> Vec<String> {
    let mut out = Vec::new();
    for (name, _) in ASSET_LIST {
        let dest = Path::new(ASSETS_DIR).join(name);
        if let Ok(existing) = fs::read(&dest) {
            let embedded = asset_data(name).unwrap_or(&[]);
            if sha256_hex(&existing) != sha256_hex(embedded) {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// Extract all embedded assets into `/var/lib/pvesail/assets`, backing up
/// differing existing files first, then write manifest.json and remove stale
/// files that are not part of the embedded set.
pub fn ensure_integrated_assets() -> Result<(), String> {
    fs::create_dir_all(ASSETS_DIR).map_err(|e| e.to_string())?;
    for (name, _) in ASSET_LIST {
        let data = asset_data(name).unwrap_or(&[]);
        let dest = Path::new(ASSETS_DIR).join(name);
        if let Ok(existing) = fs::read(&dest) {
            if existing != data {
                let _ = backup_files("integrated-asset", &[dest.to_string_lossy().into_owned()]);
            }
        }
        write_file_atomic(&dest.to_string_lossy(), data, 0o644)?;
    }
    let manifest = integrated_assets_manifest_data();
    let manifest_path = Path::new(ASSETS_DIR).join("manifest.json");
    write_file_atomic(&manifest_path.to_string_lossy(), manifest.as_bytes(), 0o644)?;
    // remove stale files
    if let Ok(entries) = fs::read_dir(ASSETS_DIR) {
        for e in entries.flatten() {
            let fname = e.file_name().to_string_lossy().into_owned();
            if fname == "manifest.json" {
                continue;
            }
            if !ASSET_LIST.iter().any(|(n, _)| *n == fname) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    Ok(())
}

pub fn integrated_assets_report() -> String {
    let mut out = format!("已释放到：{}\n\n", ASSETS_DIR);
    for (name, desc) in ASSET_LIST {
        let dest = Path::new(ASSETS_DIR).join(name);
        let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
        let size_str = if dest.exists() {
            format_bytes(size)
        } else {
            "未知大小".to_string()
        };
        out.push_str(&format!("- {} ({})\n  {}\n", name, size_str, desc));
    }
    out.push_str(&format!(
        "- manifest：{}\n",
        Path::new(ASSETS_DIR).join("manifest.json").to_string_lossy()
    ));
    out.push_str("（来源、版本、许可证、SHA256）\n");
    out.push_str("- 本入口只导出附件，不自动安装任何驱动、ROM 或 Windows 服务。\n");
    out.push_str("- 概要页只读取系统已经暴露的标准 hwmon/IPMI 数据，不访问原始 EC I/O 端口。\n");
    out.push_str("- RadeonResetBugFixService v0.1.7 需要复制到 Windows 来宾系统内，以管理员权限安装。\n");
    out.push_str("- GOP vBIOS 只释放文件，不自动写入 VM 配置；请按 CPU/GPU 代号手动选择对应 ROM。\n");
    out.push_str("- IT87/IT86xx、NCT6687D 和 IT5571 EC 源码仅作为附件导出；概要增强不会自动安装、加载或探测这些驱动。\n");
    out
}
