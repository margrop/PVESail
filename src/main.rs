//! PVESail · 轻舟 — Proxmox VE 9 node diagnostics and management.

mod app;
mod apt;
mod assets;
mod cpu;
mod diagnostics;
mod kernel;
mod lxc;
mod nut;
mod ntp;
mod overview;
mod passthrough;
mod power;
mod state;
mod storage;
mod uninstall;
mod util;

use std::process::exit;

use app::{App, ERR_UNINSTALLED};
use util::{command_output, getenv, require_pve9, require_root, VERSION};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 {
        let flag = args[1].as_str();
        match flag {
            "-v" | "--version" => {
                println!("PVESail {}", VERSION);
                return;
            }
            "--diagnose-cpu" | "--diagnose-overview" => {
                if let Err(e) = require_root() {
                    eprintln!("{}", e);
                    exit(1);
                }
                if let Err(e) = require_pve9() {
                    eprintln!("{}", e);
                    exit(1);
                }
                if flag == "--diagnose-cpu" {
                    print!("{}", cpu::cpu_status());
                } else {
                    print!("{}", overview::overview_status());
                }
                return;
            }
            "--uninstall" | "--uninstall-preview" => {
                let mut a = App::new();
                a.no_color = true;
                let preview = flag == "--uninstall-preview";
                match uninstall::uninstall(&mut a, preview) {
                    Ok(()) => return,
                    Err(e) if e == ERR_UNINSTALLED => return,
                    Err(e) => {
                        eprintln!("{}", e);
                        exit(1);
                    }
                }
            }
            "--diagnose-lxc" => {
                if args.len() > 4 {
                    eprintln!("--diagnose-lxc [模板文件名] [存储 ID]");
                    exit(2);
                }
                let template = args.get(2).map(|s| s.as_str()).unwrap_or("");
                let storage = args.get(3).map(|s| s.as_str()).unwrap_or("");
                let (text, ok) = lxc::lxc_report(template, storage);
                println!("{}", text);
                if !ok {
                    exit(1);
                }
                return;
            }
            "--read-remote-nut" => {
                let target = match nut::saved_nut("/var/lib/pvesail/nut-target") {
                    Ok(t) if !t.is_empty() => t,
                    _ => exit(1),
                };
                match nut::query_nut(&target, 1_500_000_000) {
                    Ok(out) => println!("{}", out),
                    Err(_) => exit(1),
                }
                return;
            }
            "--diagnose-network" => {
                let (text, ok) = diagnostics::network_report();
                println!("{}", text);
                if !ok {
                    exit(1);
                }
                return;
            }
            "--apply-cpu-settings" => {
                if let Err(e) = require_root() {
                    eprintln!("{}", e);
                    exit(1);
                }
                if let Err(e) = require_pve9() {
                    eprintln!("{}", e);
                    exit(1);
                }
                let dirs = cpu::cpu_policy_dirs();
                if let Err(e) =
                    cpu::apply_cpu_startup_settings_at("/var/lib/pvesail/cpu-settings.json", &dirs)
                {
                    eprintln!("{}", e);
                    exit(1);
                }
                return;
            }
            "--cache-package-power" | "--watch-package-power" => {
                if let Err(e) = require_root() {
                    eprintln!("{}", e);
                    exit(1);
                }
                if let Err(e) = require_pve9() {
                    eprintln!("{}", e);
                    exit(1);
                }
                let watch = flag == "--watch-package-power";
                loop {
                    if watch {
                        std::thread::sleep(std::time::Duration::from_secs(5));
                    }
                    if let Err(e) =
                        power::write_package_power_cache_at("/run/pvesail-power/package-power-cache", " ")
                    {
                        eprintln!("{}", e);
                        exit(1);
                    }
                    if !watch {
                        return;
                    }
                }
            }
            "--sample-package-power" => {
                if let Err(e) = power::print_package_power_sample() {
                    eprintln!("pvesail: {}", e);
                    exit(3);
                }
                return;
            }
            "--it5571-read-only-fans" => {
                eprintln!("pvesail: legacy IT5571 raw-port probing is disabled for safety");
                exit(2);
            }
            "--overview-package-power" => {
                if let Err(e) = overview::print_overview_package_power() {
                    eprintln!("{}", e);
                    exit(3);
                }
                return;
            }
            "--repair-overview-if-stale" => {
                if let Err(e) = overview::repair_overview_if_stale() {
                    eprintln!("pvesail: {}", e);
                    exit(1);
                }
                return;
            }
            "--repair-subscription-if-stale" => {
                if let Err(e) = overview::repair_subscription_notice_if_stale() {
                    eprintln!("pvesail: {}", e);
                    exit(1);
                }
                return;
            }
            "-h" | "--help" => {
                println!("PVESail {} · 轻舟", VERSION);
                println!("用法：pvesail [选项]，无参数进入交互管理菜单");
                println!("  -v, --version       版本信息");
                println!("  --diagnose-cpu      查看 CPU 状态");
                println!("  --diagnose-overview 检查概要增强");
                println!("  --diagnose-network  检查软件源镜像");
                println!("  --diagnose-lxc [模板文件名] [存储 ID]");
                println!("  --uninstall-preview 查看卸载计划");
                println!("  --uninstall         确认后卸载");
                println!("{}  docs/wiki/CLI.md", env!("CARGO_PKG_REPOSITORY"));
                return;
            }
            _ => {
                eprintln!("未知参数 {}，请使用 pvesail --help", flag);
                exit(2);
            }
        }
    }

    // Normal interactive run. App construction mirrors the original:
    // plain = PVESAIL_PLAIN == "1"; no_color = NO_COLOR != "" || TERM == "dumb".
    let mut app = App::new();
    // Silence unused import warning for command_output/getenv when modules use them.
    let _ = (command_output, getenv);
    if let Err(e) = app.run() {
        eprintln!("pvesail: {}", e);
        exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_config_text_validates_layout_and_keys() {
        let sel = vec![
            ("show_realtime".to_string(), true),
            ("show_fan".to_string(), false),
        ];
        let text = overview::overview_config_text(&sel, "").unwrap();
        assert_eq!(text, "show_realtime=1\nshow_fan=0\nalign=right\n");
        assert!(overview::overview_config_text(&sel, "diagonal").is_err());
        assert!(overview::validate_overview_config(&text).is_ok());
        assert!(overview::validate_overview_config("unknown=1\n").is_err());
        assert!(overview::validate_overview_config("align=middle\n").is_err());
        assert!(overview::validate_overview_config("show_fan=yes\n").is_err());
    }

    #[test]
    fn ntp_server_validation_edges() {
        assert!(ntp::valid_ntp_servers("ntp.example.com 1.1.1.1"));
        assert!(!ntp::valid_ntp_servers(""));
        assert!(!ntp::valid_ntp_servers("host\nserver"));
        assert!(!ntp::valid_ntp_servers("bad;host"));
    }

    #[test]
    fn kernel_package_validation_edges() {
        assert!(kernel::valid_kernel_package_name("pve-kernel-6.8.12-4-pve"));
        assert!(kernel::valid_kernel_package_name("proxmox-headers-6.8.12-4-pve"));
        assert!(!kernel::valid_kernel_package_name("pve-kernel-6.8 evil"));
        assert!(!kernel::valid_kernel_package_name("linux-image-generic"));
        assert!(kernel::valid_iface_name("vmbr0"));
        assert!(kernel::valid_iface_name("enp1s0.100"));
        assert!(!kernel::valid_iface_name("all"));
        assert!(!kernel::valid_iface_name("default"));
        assert!(!kernel::valid_iface_name("../etc"));
        assert!(kernel::valid_kernel_pin_version("6.14.8-2-pve"));
        assert!(!kernel::valid_kernel_pin_version("--force"));
    }

    #[test]
    fn cpu_vendor_detects_arm_and_x86() {
        assert_eq!(
            cpu::detect_cpu_vendor_from_text("vendor_id : GenuineIntel"),
            "Intel"
        );
        assert_eq!(
            cpu::detect_cpu_vendor_from_text("vendor_id : AuthenticAMD"),
            "AMD"
        );
        assert_eq!(
            cpu::detect_cpu_vendor_from_text("CPU implementer : 0x41\nCPU architecture: 8"),
            "ARM"
        );
        assert_eq!(cpu::detect_cpu_vendor_from_text("unknown"), "unknown");
    }

    #[test]
    fn iommu_args_cover_arm_and_x86() {
        assert_eq!(
            passthrough::iommu_args_for("arm64", "GenuineIntel"),
            "iommu.passthrough=1"
        );
        assert_eq!(
            passthrough::iommu_args_for("amd64", "GenuineIntel"),
            "intel_iommu=on iommu=pt"
        );
        assert_eq!(
            passthrough::iommu_args_for("amd64", "AuthenticAMD"),
            "amd_iommu=on iommu=pt"
        );
        assert_eq!(passthrough::iommu_args_for("amd64", ""), "iommu=pt");
    }

    #[test]
    fn lxc_template_selection_matches_arch() {
        assert!(lxc::template_matches_arch(
            "debian-13-standard_13.6-1_arm64.tar.zst",
            "arm64"
        ));
        assert!(!lxc::template_matches_arch(
            "debian-13-standard_13.6-1_amd64.tar.zst",
            "arm64"
        ));
        assert!(lxc::template_matches_arch(
            "debian-13-standard_13.6-1_amd64.tar.zst",
            "amd64"
        ));
    }

    #[test]
    fn lxc_http_error_maps_categories() {
        assert!(lxc::lxc_http_error("dial tcp: no such host").contains("DNS"));
        assert!(lxc::lxc_http_error("context deadline exceeded").contains("超时"));
        assert!(lxc::lxc_http_error("tls: handshake failure").contains("TLS"));
        assert!(lxc::lxc_http_error("connection refused").contains("连接失败"));
    }

    #[test]
    fn turbostat_parse_handles_header_and_row() {
        let out = "Package\tPkgWatt\n---------  ------\nPackage0\t12.34\n";
        assert!((power::parse_turbostat_pkg_watt(out).unwrap() - 12.34).abs() < 1e-6);
        assert!(power::parse_turbostat_pkg_watt("no header").is_err());
        assert!(power::parse_turbostat_pkg_watt("PkgWatt\n------\n").is_err());
    }

    #[test]
    fn patch_nodes_inserts_once_and_is_detectable() {
        let src = "before\n$res->{pveversion} = PVE::pvecfg::package() . \"/\" . PVE::pvecfg::version_text();\nafter\n";
        let out = overview::patch_nodes_text(src).unwrap();
        assert!(out.contains("PVESAIL_BEGIN_OVERVIEW"));
        assert!(out.contains("PVESAIL_END_OVERVIEW"));
        assert_eq!(out.matches("PVESAIL_BEGIN_OVERVIEW").count(), 1);
        let patched_again = overview::patch_nodes_text(&out).unwrap();
        assert_eq!(patched_again.matches("PVESAIL_BEGIN_OVERVIEW").count(), 1);
        assert!(overview::patch_nodes_text("no anchor").is_err());
    }

    #[test]
    fn marker_block_removal_and_bdf_normalization() {
        let text = "a\n# PVESAIL_BEGIN_X\nline\n# PVESAIL_END_X\nb\n";
        let out = overview::remove_marker_block(text, "PVESAIL_BEGIN_X", "PVESAIL_END_X");
        assert!(!out.contains("PVESAIL_BEGIN_X"));
        assert!(out.contains("a") && out.contains("b"));
        assert_eq!(passthrough::normalize_bdf("00:02.1").unwrap(), "0000:00:02.1");
        assert!(passthrough::normalize_bdf("zz:00.0").is_err());
    }

    #[test]
    fn synology_boot_index_and_template_names() {
        assert_eq!(passthrough::next_free_boot_index(""), 1);
        assert_eq!(passthrough::next_free_boot_index("bootindex=0 bootindex=2"), 3);
        assert!(lxc::valid_template_name("debian-13-standard_13.1-1_amd64.tar.zst"));
        assert!(!lxc::valid_template_name("../evil.tar.zst"));
        assert!(!lxc::valid_template_name("evil.sh"));
    }

    #[test]
    fn amd_gpu_reset_hook_script_has_valid_printf_and_dry_run() {
        let script = passthrough::amd_gpu_reset_hook_script(
            "105",
            "0000:03:00.0",
            "0000:03:00.1",
            true,
        );
        assert!(!script.contains("%%"));
        assert!(script.contains("printf '/sys/bus/pci/devices/%s'"));
        assert!(script.contains("VMID='105'"));
        assert!(script.contains("GPU_BDF='0000:03:00.0'"));
    }

    #[test]
    fn storage_parsers_handle_real_pve_outputs() {
        let storage_cfg = "dir: local\n\tpath /var/lib/vz\n\tcontent iso,vztmpl,backup\n\nlvmthin: local-lvm\n\tthinpool data\n\tvgname pve\n\tcontent rootdir,images\n";
        assert_eq!(
            storage::parse_local_lvm_info(storage_cfg),
            ("pve".to_string(), "data".to_string())
        );

        let lvs_out = "  root,\n  swap,\n  data,\n  vm-100-disk-0,data\n  vm-101-disk-0,pve/data\n";
        assert_eq!(
            storage::parse_thin_pool_children(lvs_out, "pve", "data"),
            vec!["vm-100-disk-0".to_string(), "vm-101-disk-0".to_string()]
        );

        let standalone = r#"[{"id":"node/pve","name":"pve","type":"node","local":1}]"#;
        assert!(storage::parse_standalone_cluster_status(standalone).is_ok());

        let clustered = r#"[{"type":"cluster","name":"homelab"},{"type":"node","name":"pve1"},{"type":"node","name":"pve2"}]"#;
        assert!(storage::parse_standalone_cluster_status(clustered).is_err());
    }

    #[test]
    fn run_with_timeout_handles_large_output_without_deadlock() {
        // Generate > 128 KiB of stdout to exceed typical 64 KiB OS pipe buffers.
        let (ok, out) = util::run_with_timeout(
            "sh",
            &["-c", "dd if=/dev/zero bs=1024 count=160 2>/dev/null | tr '\\0' 'A'"],
            5000,
        )
        .unwrap();
        assert!(ok);
        assert_eq!(out.len(), 160 * 1024);
    }

    #[test]
    fn nut_target_accepts_fqdn_and_ipv6() {
        assert_eq!(
            nut::nut_target("ups@nas.local:3493").unwrap(),
            "ups@nas.local:3493"
        );
        assert_eq!(
            nut::nut_target("apc@nut.example.com").unwrap(),
            "apc@nut.example.com:3493"
        );
        assert_eq!(
            nut::nut_target("ups@[::1]:3493").unwrap(),
            "ups@[::1]:3493"
        );
        assert!(nut::nut_target("ups@bad..host").is_err());
    }

    #[test]
    fn hostpci_bdf_matching_handles_short_and_full_forms() {
        assert!(passthrough::hostpci_line_references_bdf(
            "hostpci0: 00:02.0,pcie=1",
            "0000:00:02.0"
        ));
        assert!(passthrough::hostpci_line_references_bdf(
            "hostpci0: 0000:00:02.0,pcie=1",
            "00:02.0"
        ));
        assert!(!passthrough::hostpci_line_references_bdf(
            "hostpci0: 00:02.1,pcie=1",
            "0000:00:02.0"
        ));
    }

    #[test]
    fn apt_problem_check_preserves_valid_third_party_repos() {
        let docker = apt::AptSourceEntry {
            path: "/etc/apt/sources.list.d/docker.sources".to_string(),
            line: 1,
            uri: "https://download.docker.com/linux/debian".to_string(),
            suite: "bookworm".to_string(),
        };
        assert!(apt::apt_source_problem_reason(&docker, "trixie").is_empty());

        let old_debian = apt::AptSourceEntry {
            path: "/etc/apt/sources.list".to_string(),
            line: 1,
            uri: "https://deb.debian.org/debian".to_string(),
            suite: "bookworm".to_string(),
        };
        assert!(!apt::apt_source_problem_reason(&old_debian, "trixie").is_empty());

        let bad_uri = apt::AptSourceEntry {
            path: "/etc/apt/sources.list".to_string(),
            line: 1,
            uri: "ftp://example.com/debian".to_string(),
            suite: "trixie".to_string(),
        };
        assert!(!apt::apt_source_problem_reason(&bad_uri, "trixie").is_empty());
    }

    #[test]
    fn debian_ustc_sources_list_is_valid_and_keeps_gpg() {
        let text = apt::debian_ustc_sources_list("trixie").unwrap();
        assert!(!text.contains("[trusted=yes]"));
        assert!(text.contains("non-free-firmware"));
        for line in text.lines() {
            assert!(line.starts_with("deb ") || line.starts_with("deb-src "));
            assert!(!line.ends_with(']'));
        }
        assert!(apt::debian_ustc_sources_list("bookworm").is_err());
    }

    #[test]
    fn apply_cpu_settings_prechecks_and_writes() {
        let base = std::env::temp_dir().join(format!("pvesail-cpu-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let dir = base.to_string_lossy().into_owned();
        std::fs::write(base.join("scaling_governor"), "powersave\n").unwrap();
        std::fs::write(base.join("scaling_available_governors"), "powersave performance\n").unwrap();
        std::fs::write(base.join("energy_performance_preference"), "balance_power\n").unwrap();
        std::fs::write(
            base.join("energy_performance_available_preferences"),
            "balance_power performance\n",
        )
        .unwrap();
        let settings = state::CpuStartupSettings {
            version: 1,
            governor: "performance".to_string(),
            epp: "performance".to_string(),
        };
        cpu::apply_cpusettings_at(&[dir.clone()], &settings).unwrap();
        assert_eq!(std::fs::read_to_string(base.join("scaling_governor")).unwrap().trim(), "performance");
        assert_eq!(std::fs::read_to_string(base.join("energy_performance_preference")).unwrap().trim(), "performance");
        let bad = state::CpuStartupSettings {
            version: 1,
            governor: "unsupported".to_string(),
            epp: String::new(),
        };
        assert!(cpu::apply_cpusettings_at(&[dir], &bad).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn powercap_wraparound_handles_normal_and_rejects_underflow() {
        let before = vec![power::PowercapReading {
            id: "intel-rapl:0".to_string(),
            energy_uj: 900,
            max_uj: 1000,
        }];
        let after = vec![power::PowercapReading {
            id: "intel-rapl:0".to_string(),
            energy_uj: 200,
            max_uj: 1000,
        }];
        let watts = power::calculate_powercap_watts(&before, &after, 1.0).unwrap();
        assert!((watts - 0.0003).abs() < 1e-9);

        let bad_before = vec![power::PowercapReading {
            id: "intel-rapl:0".to_string(),
            energy_uj: 2000,
            max_uj: 1000,
        }];
        assert!(power::calculate_powercap_watts(&bad_before, &after, 1.0).is_err());
    }

    #[test]
    fn restore_file_snapshots_restores_symlink_replaced_by_regular_file() {
        let base = std::env::temp_dir().join(format!("pvesail-symlink-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let target = base.join("real.conf");
        let link = base.join("resolv.conf");
        std::fs::write(&target, "nameserver 10.0.0.1\n").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let link_str = link.to_string_lossy().into_owned();
        let snaps = util::capture_file_snapshots(&[link_str.clone()]).unwrap();
        util::write_file_atomic(&link_str, b"nameserver 1.1.1.1\n", 0o644).unwrap();
        assert!(!std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());

        util::restore_file_snapshots(&snaps).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_link(&link).unwrap(), target);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn gunzip_handles_large_payload_without_deadlock() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let payload = vec![b'A'; 200 * 1024];
        let mut child = Command::new("gzip")
            .arg("-c")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let p_clone = payload.clone();
        let t = std::thread::spawn(move || stdin.write_all(&p_clone).unwrap());
        let output = child.wait_with_output().unwrap();
        t.join().unwrap();
        assert!(output.status.success());

        let inflated = util::gunzip(&output.stdout, 512 * 1024).unwrap();
        assert_eq!(inflated.len(), payload.len());
    }

    #[test]
    fn storage_apt_kernel_and_hook_safety_guards() {
        assert!(storage::supported_online_extend_fstype("ext4"));
        assert!(storage::supported_online_extend_fstype("xfs"));
        assert!(!storage::supported_online_extend_fstype("zfs"));
        assert!(!storage::supported_online_extend_fstype(""));

        assert_eq!(
            apt::dist_upgrade_removes_core_pve("Inst foo\nRemv pve-manager [9.0]\n"),
            Some("pve-manager".to_string())
        );
        assert_eq!(
            apt::dist_upgrade_removes_core_pve("Inst foo\nRemv libfoo [1.0]\n"),
            None
        );

        let hits = kernel::predictable_iface_references_in_interfaces(
            "# comment enp1s0\nauto vmbr0\n\tbridge-ports enp3s0\n",
        );
        assert_eq!(hits, vec!["bridge-ports enp3s0".to_string()]);
        assert!(kernel::predictable_iface_references_in_interfaces("bridge-ports eth0\n").is_empty());

        let hook = passthrough::amd_gpu_reset_hook_script("105", "0000:03:00.0", "", false);
        assert!(hook.contains("LOCK_KEY="));
        assert!(hook.contains("exit 1"));
    }
}
