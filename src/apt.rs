//! APT source inspection, repair, quarantine and one-key source switching.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use regex::Regex;

use crate::app::{App, ERR_CANCELLED};
use crate::util::{
    backup_files, capture_file_snapshots, command_output, os_codename, patch_file_replace,
    restore_file_snapshots, run_live, sha256_hex, write_file_atomic, write_state_event,
};

#[derive(Clone, Debug)]
pub struct AptSourceEntry {
    pub path: String,
    pub line: i32,
    pub uri: String,
    pub suite: String,
}

#[derive(Clone, Debug)]
pub struct AptSourceProblem {
    pub entry: AptSourceEntry,
    pub reason: String,
}

pub fn repo_files() -> Vec<String> {
    let mut out = Vec::new();
    if Path::new("/etc/apt/sources.list").exists() {
        out.push("/etc/apt/sources.list".to_string());
    }
    if let Ok(entries) = fs::read_dir("/etc/apt/sources.list.d") {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with(".list") || name.ends_with(".sources") {
                out.push(format!("/etc/apt/sources.list.d/{}", name));
            }
        }
    }
    out.sort();
    out
}

pub fn repair_malformed_deb822_source_text(text: &str) -> String {
    let re = Regex::new(r"(?m)^\x{FEFF}?[ \t]*Component(?:[ \t]*:[ \t]*|[ \t]+)").unwrap();
    re.replace_all(text, "Components: ").into_owned()
}

pub fn repair_malformed_deb822_sources(files: &[String]) -> Result<(), String> {
    for f in files {
        if !f.ends_with(".sources") {
            continue;
        }
        let data = match fs::read(f) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        let text = String::from_utf8_lossy(&data).into_owned();
        let fixed = repair_malformed_deb822_source_text(&text);
        if fixed != text {
            fs::write(f, fixed.as_bytes()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn should_quarantine_deb822_repo_source(path: &str) -> bool {
    let base = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !(base.contains("debian") || base.contains("proxmox") || base.contains("pve") || base.contains("ceph")) {
        return false;
    }
    let text = match fs::read_to_string(path) {
        Ok(t) => t.to_lowercase(),
        Err(_) => return false,
    };
    let known = [
        "deb.debian.org",
        "security.debian.org",
        "mirrors.ustc.edu.cn/debian",
        "mirrors.tuna.tsinghua.edu.cn/debian",
        "mirrors.nju.edu.cn/debian",
        "mirrors.aliyun.com/debian",
        "mirrors.cloud.tencent.com/debian",
        "repo.huaweicloud.com/debian",
        "mirrors.163.com/debian",
        "enterprise.proxmox.com/debian/pve",
        "download.proxmox.com/debian/pve",
        "proxmox/debian/pve",
        "download.proxmox.com/debian/ceph-",
        "enterprise.proxmox.com/debian/ceph-",
        "proxmox/debian/ceph-",
    ];
    known.iter().any(|k| text.contains(k))
}

pub fn quarantine_repo_file(path: &str) -> Result<String, String> {
    let md = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if md.file_type().is_symlink() || !md.is_file() {
        return Err(format!("拒绝隔离非普通文件：{}", path));
    }
    let data = fs::read(path).map_err(|e| e.to_string())?;
    let hash = sha256_hex(&data);
    let dir = "/var/lib/pvesail/quarantined-sources";
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let base = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stamp = crate::util::now_stamp();
    let mut dest = format!("{}/{}.{}", dir, base, stamp);
    let mut n = 1;
    while Path::new(&dest).exists() {
        dest = format!("{}/{}.{}.{}", dir, base, stamp, n);
        n += 1;
    }
    if let Err(rename_err) = fs::rename(path, &dest) {
        // Handle cross-filesystem move (EXDEV) when /var is a separate mount.
        write_file_atomic(&dest, &data, 0o644)
            .map_err(|e| format!("移动隔离文件失败（rename: {}；copy: {}）", rename_err, e))?;
        fs::remove_file(path).map_err(|e| format!("移除原隔离源 {} 失败：{}", path, e))?;
    }
    let manifest = Path::new(dir).join("manifest.tsv");
    let line = format!("{}\t{}\t{}\n", path, hash, dest);
    let mut content = fs::read_to_string(&manifest).unwrap_or_default();
    content.push_str(&line);
    let _ = fs::write(&manifest, content);
    Ok(dest)
}

pub fn quarantine_known_deb822_repo_sources() -> Result<(), String> {
    if let Ok(entries) = fs::read_dir("/etc/apt/sources.list.d") {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".sources") {
                continue;
            }
            let path = e.path().to_string_lossy().into_owned();
            if should_quarantine_deb822_repo_source(&path) {
                quarantine_repo_file(&path)?;
            }
        }
    }
    Ok(())
}

pub fn parse_list_apt_source(path: &str, text: &str) -> Vec<AptSourceEntry> {
    let mut out = Vec::new();
    for (i, raw) in text.split('\n').enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.is_empty() || (fields[0] != "deb" && fields[0] != "deb-src") {
            continue;
        }
        let mut idx = 1;
        if idx < fields.len() && fields[idx].starts_with('[') {
            while idx < fields.len() && !fields[idx].ends_with(']') {
                idx += 1;
            }
            idx += 1;
        }
        if idx + 1 >= fields.len() {
            continue;
        }
        let uri = fields[idx].to_string();
        let suite = fields[idx + 1].to_string();
        out.push(AptSourceEntry {
            path: path.to_string(),
            line: (i + 1) as i32,
            uri,
            suite,
        });
    }
    out
}

pub fn parse_deb822_apt_source(path: &str, text: &str) -> Vec<AptSourceEntry> {
    let mut out = Vec::new();
    let mut block: Vec<(usize, String)> = Vec::new();
    let mut blocks: Vec<Vec<(usize, String)>> = Vec::new();
    for (i, raw) in text.split('\n').enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            if !block.is_empty() {
                blocks.push(std::mem::take(&mut block));
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        block.push((i + 1, line.to_string()));
    }
    if !block.is_empty() {
        blocks.push(block);
    }
    for blk in blocks {
        let mut types = String::new();
        let mut uris: Vec<String> = Vec::new();
        let mut suites: Vec<String> = Vec::new();
        let mut enabled = true;
        let mut start_line = blk.first().map(|(l, _)| *l).unwrap_or(1);
        for (ln, line) in &blk {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_lowercase();
                let val = v.trim();
                match key.as_str() {
                    "types" => {
                        types = val.to_lowercase();
                        start_line = *ln;
                    }
                    "uris" => uris = val.split_whitespace().map(|s| s.to_string()).collect(),
                    "suites" => suites = val.split_whitespace().map(|s| s.to_string()).collect(),
                    "enabled" => enabled = !val.eq_ignore_ascii_case("no"),
                    _ => {}
                }
            }
        }
        if !enabled || types.is_empty() || uris.is_empty() || suites.is_empty() {
            continue;
        }
        if !types.contains("deb") || types.contains("deb-src") && !types.contains("deb ") && types != "deb" && !types.contains("deb,") {
            // only consider binary deb entries; continue anyway if it contains deb
        }
        for uri in &uris {
            for suite in &suites {
                out.push(AptSourceEntry {
                    path: path.to_string(),
                    line: start_line as i32,
                    uri: uri.clone(),
                    suite: suite.clone(),
                });
            }
        }
    }
    out
}

pub fn apt_source_problem_reason(e: &AptSourceEntry, codename: &str) -> String {
    if e.uri.is_empty() || e.suite.is_empty() {
        return "缺少 URIs 或 Suites/发行代号".to_string();
    }
    if !(e.uri.starts_with("http://") || e.uri.starts_with("https://")) {
        return "URI 无效或不是 HTTP(S) 仓库".to_string();
    }
    if managed_apt_source_uri(&e.uri) {
        let base = e
            .suite
            .trim_end_matches("-updates")
            .trim_end_matches("-security")
            .trim_end_matches("-backports");
        if base != codename {
            return format!("PVE 9 管理源使用了不兼容的发行代号 {:?}", e.suite);
        }
    }
    String::new()
}

pub fn inspect_apt_source_files(
    files: &[String],
    codename: &str,
) -> Result<Vec<AptSourceProblem>, String> {
    let mut problems = Vec::new();
    for f in files {
        let data = match fs::read(f) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        let text = String::from_utf8_lossy(&data).into_owned();
        let entries = if f.ends_with(".sources") {
            parse_deb822_apt_source(f, &text)
        } else {
            parse_list_apt_source(f, &text)
        };
        for e in entries {
            let reason = apt_source_problem_reason(&e, codename);
            if !reason.is_empty() {
                problems.push(AptSourceProblem { entry: e, reason });
            }
        }
    }
    problems.sort_by(|a, b| {
        a.entry
            .path
            .cmp(&b.entry.path)
            .then(a.entry.line.cmp(&b.entry.line))
    });
    Ok(problems)
}

pub fn managed_apt_source_uri(uri: &str) -> bool {
    let lower = uri.to_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or("");
    let (host_port, path) = match rest.split_once('/') {
        Some((h, p)) => (h, p),
        None => (rest, ""),
    };
    let host = host_port.split(':').next().unwrap_or("");
    if matches!(
        host,
        "deb.debian.org"
            | "ftp.debian.org"
            | "security.debian.org"
            | "download.proxmox.com"
            | "enterprise.proxmox.com"
    ) || host.ends_with(".debian.org")
        || host.ends_with(".proxmox.com")
    {
        return true;
    }
    let mirror_hosts = [
        "mirrors.ustc.edu.cn",
        "mirrors.tuna.tsinghua.edu.cn",
        "mirrors.aliyun.com",
        "mirrors.nju.edu.cn",
        "mirrors.cloud.tencent.com",
        "repo.huaweicloud.com",
        "mirrors.163.com",
    ];
    if mirror_hosts.contains(&host) {
        return path.starts_with("debian")
            || path.starts_with("proxmox")
            || path.starts_with("ceph");
    }
    false
}

pub fn apt_source_problem_files(problems: &[AptSourceProblem]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for p in problems {
        set.insert(p.entry.path.clone());
    }
    set.into_iter().collect()
}

pub fn format_apt_source_entries(entries: &[AptSourceEntry]) -> String {
    if entries.is_empty() {
        return "（无启用源）".to_string();
    }
    entries
        .iter()
        .map(|e| format!("{}:{}  {}  {}", e.path, e.line, e.uri, e.suite))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn format_apt_source_problems(problems: &[AptSourceProblem]) -> String {
    problems
        .iter()
        .map(|p| {
            format!(
                "{}:{}  {}  {}\n  原因：{}",
                p.entry.path, p.entry.line, p.entry.uri, p.entry.suite, p.reason
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn migrate_legacy_quarantined_repo_copies() -> Result<(), String> {
    let dir = Path::new("/etc/apt/sources.list.d");
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Ok(()),
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.contains(".disabled-by-pvesail") {
            let path = e.path().to_string_lossy().into_owned();
            let _ = quarantine_repo_file(&path);
        }
    }
    Ok(())
}

pub fn disable_matching_repos(pattern: &str, skip: &[String]) -> Result<(), String> {
    let re = Regex::new(pattern).map_err(|e| e.to_string())?;
    let files = repo_files();
    let enabled_re = Regex::new(r"(?m)^Enabled:\s*\S+\s*$").unwrap();
    let has_enabled_re = Regex::new(r"(?m)^Enabled:").unwrap();
    let comp_re = Regex::new(r"(?m)^(Components:[^\n]*\n?)").unwrap();
    let deb_re = Regex::new(r"^\s*deb(?:-src)?\s+").unwrap();
    for f in files {
        if skip.iter().any(|s| s == &f) {
            continue;
        }
        let text = match fs::read_to_string(&f) {
            Ok(t) => t,
            Err(_) => continue,
        };
        if !re.is_match(&text) {
            continue;
        }
        let new_text = if f.ends_with(".sources") {
            // Process per deb822 stanza so unrelated stanzas in the same file stay intact.
            let stanzas: Vec<String> = text
                .split("\n\n")
                .map(|stanza| {
                    if !re.is_match(stanza) {
                        return stanza.to_string();
                    }
                    if has_enabled_re.is_match(stanza) {
                        enabled_re.replace_all(stanza, "Enabled: no").into_owned()
                    } else if comp_re.is_match(stanza) {
                        comp_re.replace_all(stanza, "$1\nEnabled: no").into_owned()
                    } else {
                        format!("{}\nEnabled: no", stanza.trim_end_matches('\n'))
                    }
                })
                .collect();
            stanzas.join("\n\n")
        } else {
            let lines: Vec<String> = text
                .split('\n')
                .map(|line| {
                    if deb_re.is_match(line) && re.is_match(line) {
                        format!("# {}", line)
                    } else {
                        line.to_string()
                    }
                })
                .collect();
            lines.join("\n")
        };
        if new_text != text {
            write_file_atomic(&f, new_text.as_bytes(), 0o644)?;
        }
    }
    Ok(())
}

pub fn write_no_sub_repo() -> Result<(), String> {
    let codename = os_codename();
    let content = format!(
        "Types: deb\nURIs: https://mirrors.ustc.edu.cn/proxmox/debian/pve\nSuites: {}\nComponents: pve-no-subscription\nSigned-By: /usr/share/keyrings/proxmox-archive-keyring.gpg\n",
        codename
    );
    write_file_atomic(
        "/etc/apt/sources.list.d/proxmox.sources",
        content.as_bytes(),
        0o644,
    )
}

pub fn debian_ustc_sources_list(codename: &str) -> Result<String, String> {
    if codename != "trixie" {
        return Err(format!(
            "PVE9/Debian trixie required, current codename: {}",
            codename
        ));
    }
    Ok(concat!(
        "deb https://mirrors.ustc.edu.cn/debian/ trixie main contrib non-free-firmware\n",
        "deb https://mirrors.ustc.edu.cn/debian/ trixie-updates main contrib non-free-firmware\n",
        "deb https://mirrors.ustc.edu.cn/debian/ trixie-backports main contrib non-free-firmware\n",
        "deb https://mirrors.ustc.edu.cn/debian-security trixie-security main contrib non-free-firmware\n",
        "deb-src https://mirrors.ustc.edu.cn/debian/ trixie main contrib non-free-firmware\n",
        "deb-src https://mirrors.ustc.edu.cn/debian/ trixie-updates main contrib non-free-firmware\n",
        "deb-src https://mirrors.ustc.edu.cn/debian/ trixie-backports main contrib non-free-firmware\n",
        "deb-src https://mirrors.ustc.edu.cn/debian-security trixie-security main contrib non-free-firmware\n",
    )
    .to_string())
}

pub fn write_debian_ustc_repo() -> Result<(), String> {
    let codename = os_codename();
    let content = debian_ustc_sources_list(&codename)?;
    write_file_atomic("/etc/apt/sources.list", content.as_bytes(), 0o644)
}

pub fn write_ceph_ustc_repo() -> Result<(), String> {
    let ver = command_output("pveversion", &["-v"]);
    let ceph_release = if ver.contains("ceph 18.") { "reef" } else { "squid" };
    let codename = os_codename();
    let content = format!(
        "Types: deb\nURIs: https://mirrors.ustc.edu.cn/proxmox/debian/ceph-{}\nSuites: {}\nComponents: no-subscription\nSigned-By: /usr/share/keyrings/proxmox-archive-keyring.gpg\n",
        ceph_release, codename
    );
    write_file_atomic(
        "/etc/apt/sources.list.d/ceph.sources",
        content.as_bytes(),
        0o644,
    )?;
    disable_matching_repos(
        r"(download\.proxmox\.com/debian/ceph-|enterprise\.proxmox\.com/debian/ceph-|proxmox/debian/ceph-)",
        &["/etc/apt/sources.list.d/ceph.sources".to_string()],
    )
}

pub fn write_dns(servers: &[String]) -> Result<(), String> {
    let mut content = String::from("# Generated by PVESail\n");
    for s in servers {
        content.push_str(&format!("nameserver {}\n", s));
    }
    write_file_atomic("/etc/resolv.conf", content.as_bytes(), 0o644)
}

pub fn dist_upgrade_removes_core_pve(sim_output: &str) -> Option<String> {
    for line in sim_output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Remv ") {
            let pkg = rest.split_whitespace().next().unwrap_or("");
            if matches!(pkg, "proxmox-ve" | "pve-manager" | "pve-cluster" | "qemu-server") {
                return Some(pkg.to_string());
            }
        }
    }
    None
}

pub fn sources_status() -> String {
    let mut out = format!("DNS:\n{}\n", fs::read_to_string("/etc/resolv.conf").unwrap_or_default());
    for f in repo_files() {
        let text = fs::read_to_string(&f).unwrap_or_default();
        out.push_str(&format!("\n===== {} =====\n{}", f, text));
    }
    let patch = command_output(
        "grep",
        &[
            "-n",
            "download.proxmox.com\\|mirrors.ustc.edu.cn",
            "/usr/share/perl5/PVE/APLInfo.pm",
        ],
    );
    out.push_str(&format!("\nPVE container template URL patch:\n{}\n", patch));
    out
}

impl App {
    pub fn sources_one_key(&mut self) -> Result<(), String> {
        if !self.confirm("将执行：DNS、中科大 PVE/Debian/Ceph 源、dpkg --configure -a、apt update、apt dist-upgrade -y。该操作可能升级内核和 PVE 组件。完成后可单独选择 LXC 模板换源。继续？") {
            return Err(ERR_CANCELLED.to_string());
        }
        let mut files = repo_files();
        files.push("/etc/resolv.conf".to_string());
        files.push("/usr/share/perl5/PVE/CLI/pveceph.pm".to_string());
        let backup_dir = match backup_files("sources", &files) {
            Ok(b) => b,
            Err(e) => return Err(format!("备份软件源失败：{}", e)),
        };
        let mut rollback_targets = files.clone();
        for extra in [
            "/etc/apt/sources.list",
            "/etc/apt/sources.list.d/proxmox.sources",
            "/etc/apt/sources.list.d/ceph.sources",
        ] {
            if !rollback_targets.iter().any(|p| p == extra) {
                rollback_targets.push(extra.to_string());
            }
        }
        let managed_snaps = capture_file_snapshots(&rollback_targets)?;
        let res = (|| -> Result<(), String> {
            if let Err(e) = migrate_legacy_quarantined_repo_copies() {
                return Err(format!("迁移旧软件源隔离副本失败：{}", e));
            }
            if let Err(e) = write_dns(&[
                "223.5.5.5".to_string(),
                "8.8.8.8".to_string(),
                "1.1.1.1".to_string(),
            ]) {
                return Err(format!("写入 DNS 失败：{}", e));
            }
            let _ = repair_malformed_deb822_sources(&repo_files());
            let codename = os_codename();
            let problems = inspect_apt_source_files(&repo_files(), &codename)
                .map_err(|e| format!("检查启用的软件源失败：{}", e))?;
            if !problems.is_empty() {
                self.show_text("发现明显错误的软件源", &format_apt_source_problems(&problems));
                if !self.confirm("以上软件源会阻止 apt update。将完整文件隔离到 PVESail 备份目录并继续？") {
                    return Err("已取消：必须先处理明显错误的软件源".to_string());
                }
                for f in apt_source_problem_files(&problems) {
                    quarantine_repo_file(&f).map_err(|e| format!("隔离错误软件源 {} 失败：{}", f, e))?;
                }
            }
            quarantine_known_deb822_repo_sources()?;
            disable_matching_repos(
                r"enterprise\.proxmox\.com/debian/pve",
                &[],
            )?;
            write_no_sub_repo()?;
            disable_matching_repos(
                r"(download\.proxmox\.com/debian/pve|proxmox/debian/pve)",
                &["/etc/apt/sources.list.d/proxmox.sources".to_string()],
            )?;
            write_debian_ustc_repo()?;
            disable_matching_repos(
                r"(deb\.debian\.org|security\.debian\.org|mirrors\.ustc\.edu\.cn/debian|mirrors\.tuna\.tsinghua\.edu\.cn/debian|mirrors\.nju\.edu\.cn/debian|mirrors\.aliyun\.com/debian|mirrors\.cloud\.tencent\.com/debian|repo\.huaweicloud\.com/debian|mirrors\.163\.com/debian)",
                &["/etc/apt/sources.list".to_string()],
            )?;
            if crate::util::host_arch() == "amd64" {
                write_ceph_ustc_repo()?;
            } else {
                println!("当前为 arm64 平台，Proxmox Ceph 仓库未提供 arm64 包，已跳过 Ceph 软件源。");
            }
            let _ = patch_file_replace(
                "/usr/share/perl5/PVE/CLI/pveceph.pm",
                "http://download.proxmox.com",
                "https://mirrors.ustc.edu.cn/proxmox",
            );
            // Final re-check
            let codename = os_codename();
            let problems = inspect_apt_source_files(&repo_files(), &codename)
                .map_err(|e| format!("复核最终软件源失败：{}", e))?;
            if !problems.is_empty() {
                return Err(format!(
                    "最终软件源仍有错误，拒绝运行 apt：\n{}",
                    format_apt_source_problems(&problems)
                ));
            }
            // Third-party sources warning
            let mut third_party: Vec<AptSourceEntry> = Vec::new();
            let mut enabled_all: Vec<AptSourceEntry> = Vec::new();
            for f in repo_files() {
                let text = fs::read_to_string(&f).unwrap_or_default();
                let entries = if f.ends_with(".sources") {
                    parse_deb822_apt_source(&f, &text)
                } else {
                    parse_list_apt_source(&f, &text)
                };
                for e in entries {
                    if !managed_apt_source_uri(&e.uri) {
                        third_party.push(e.clone());
                    }
                    enabled_all.push(e);
                }
            }
            if !third_party.is_empty() {
                self.show_text("将保留的第三方软件源", &format_apt_source_entries(&third_party));
                if !self.confirm("这些第三方源不由 PVESail 修改或担保。确认保留并继续 apt update？") {
                    return Err("已取消：未确认保留第三方软件源".to_string());
                }
            }
            self.show_text("APT 最终启用源", &format_apt_source_entries(&enabled_all));
            run_live("dpkg", &["--configure", "-a"], &[])?;
            run_live("apt-get", &["update"], &[])?;
            // Pre-check dist-upgrade simulation so broken repos cannot silently remove core PVE packages.
            let sim = crate::util::run_combined(
                "apt-get",
                &["--simulate", "dist-upgrade"],
            )
            .map_err(|e| format!("apt-get dist-upgrade 预检失败：{}", e.trim()))?;
            if let Some(pkg) = dist_upgrade_removes_core_pve(&sim) {
                return Err(format!(
                    "预检发现 dist-upgrade 将卸载核心包 {}，已中止升级并回滚软件源",
                    pkg
                ));
            }
            run_live(
                "apt-get",
                &[
                    "-o",
                    "Dpkg::Options::=--force-confold",
                    "dist-upgrade",
                    "-y",
                ],
                &[("DEBIAN_FRONTEND", "noninteractive")],
            )?;
            write_state_event("sources-one-key-ustc-pve9", &backup_dir);
            println!("系统换源和升级已完成。");
            if !self.auto_confirm {
                let _ = self.offer_lxc_after_upgrade();
            }
            Ok(())
        })();
        if let Err(err) = res {
            if let Err(rb_err) = restore_file_snapshots(&managed_snaps) {
                return Err(format!(
                    "{}\n警告：自动回滚软件源/DNS 快照失败（{}），请检查备份目录 {}",
                    err, rb_err, backup_dir
                ));
            }
            return Err(err);
        }
        Ok(())
    }
}

pub fn sources_one_key(a: &mut App) -> Result<(), String> {
    a.sources_one_key()
}
