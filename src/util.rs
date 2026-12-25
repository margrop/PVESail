//! Core utilities shared across the PVESail implementation.
//!
//! Mirrors the helper functions from the original Go program: command execution,
//! root/PVE checks, file backups, atomic writes, state logging, hashing and
//! small formatting helpers.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;
use regex::Regex;
use sha2::{Digest, Sha256};

pub const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
pub const STATE_DIR: &str = "/var/lib/pvesail";

/// Host Debian architecture, matching `dpkg --print-architecture`.
pub fn host_arch() -> String {
    static CACHED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| {
            let out = command_output("dpkg", &["--print-architecture"]);
            let arch = out.trim();
            if arch == "amd64" || arch == "arm64" {
                return arch.to_string();
            }
            match std::env::consts::ARCH {
                "x86_64" => "amd64",
                "aarch64" => "arm64",
                other => other,
            }
            .to_string()
        })
        .clone()
}

/// Reject features that only have an x86_64 implementation.
pub fn require_amd64(feature: &str) -> Result<(), String> {
    if host_arch() == "amd64" {
        Ok(())
    } else {
        Err(format!(
            "{} 仅支持 amd64（x86_64）宿主机，当前架构为 {}；ARM 平台请使用通用入口或手动配置",
            feature,
            host_arch()
        ))
    }
}
pub const BACKUP_DIR: &str = "/var/lib/pvesail/backups";
pub const STATE_FILE: &str = "/var/lib/pvesail/state.json";

extern "C" {
    fn geteuid() -> u32;
}

/// `os.Getenv` equivalent.
pub fn getenv(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}

/// Look up an executable in PATH (`exec.LookPath`).
pub fn look_path(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        if is_executable(&p) {
            return Some(p);
        }
        return None;
    }
    let path = std::env::var("PATH").unwrap_or_default();
    for dir in path.split(':') {
        if dir.is_empty() {
            continue;
        }
        let p = Path::new(dir).join(name);
        if is_executable(&p) {
            return Some(p);
        }
    }
    None
}

fn is_executable(p: &Path) -> bool {
    match fs::metadata(p) {
        Ok(m) => m.is_file() && (m.permissions().mode() & 0o111) != 0,
        Err(_) => false,
    }
}

/// Go's `exec.Command(...).CombinedOutput()` returning stdout+stderr as a string.
/// Spawn errors yield an empty string, matching the original `commandOutput`
/// helper which discards the error.
pub fn command_output(name: &str, args: &[&str]) -> String {
    match Command::new(name)
        .args(args)
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => {
            let mut data = out.stdout;
            data.extend_from_slice(&out.stderr);
            String::from_utf8_lossy(&data).into_owned()
        }
        Err(_) => String::new(),
    }
}

/// Run a command capturing combined output. On non-zero exit returns the output
/// (or a short status message) as an error string.
pub fn run_combined(name: &str, args: &[&str]) -> Result<String, String> {
    run_combined_env(name, args, &[])
}

pub fn run_combined_env(name: &str, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let mut cmd = Command::new(name);
    cmd.args(args).stdin(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    match cmd.output() {
        Ok(out) => {
            let mut data = out.stdout;
            data.extend_from_slice(&out.stderr);
            let text = String::from_utf8_lossy(&data).into_owned();
            if out.status.success() {
                Ok(text)
            } else {
                Err(if text.trim().is_empty() {
                    format!("exit status {}", out.status.code().unwrap_or(-1))
                } else {
                    text
                })
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Run a command with live (inherited) stdio, setting extra environment
/// variables. Mirrors `runEnvLive`.
pub fn run_live(name: &str, args: &[&str], env: &[(&str, &str)]) -> Result<(), String> {
    let mut cmd = Command::new(name);
    cmd.args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    match cmd.status() {
        Ok(st) if st.success() => Ok(()),
        Ok(st) => Err(format!("exit status {}", st.code().unwrap_or(-1))),
        Err(e) => Err(e.to_string()),
    }
}

/// Run a command silently (stdout/stderr discarded) and return whether it
/// succeeded.
pub fn run_quiet(name: &str, args: &[&str]) -> bool {
    Command::new(name)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn require_root() -> Result<(), String> {
    if unsafe { geteuid() } != 0 {
        Err("please run as root".to_string())
    } else {
        Ok(())
    }
}

pub fn pve_manager_major_from_dpkg() -> Option<String> {
    let out = command_output("dpkg-query", &["-W", "-f=${Version}", "pve-manager"]);
    let trimmed = out.trim().to_string();
    if trimmed.contains("no packages found") {
        return None;
    }
    if trimmed.is_empty() {
        return Some(String::new());
    }
    Some(trimmed.split('.').next().unwrap_or("").to_string())
}

pub fn require_pve9() -> Result<(), String> {
    if let Some(major) = pve_manager_major_from_dpkg() {
        if !major.is_empty() {
            if major != "9" {
                return Err("PVESail only supports PVE 9.x".to_string());
            }
            return Ok(());
        }
    }
    if look_path("pveversion").is_none() {
        return Err("pveversion not found".to_string());
    }
    let out = command_output("pveversion", &[]);
    let re = Regex::new(r"pve-manager/([0-9]+)\.").unwrap();
    match re.captures(&out) {
        Some(m) if &m[1] == "9" => Ok(()),
        _ => Err("PVESail only supports PVE 9.x".to_string()),
    }
}

/// Create `/var/lib/pvesail/backups` and the initial state file.
pub fn init_state() -> Result<(), String> {
    fs::create_dir_all(BACKUP_DIR).map_err(|e| e.to_string())?;
    let state_path = Path::new(STATE_FILE);
    if !state_path.exists() {
        let content = "{\n  \"version\": 1,\n  \"events\": [\n  ]\n}\n";
        fs::write(state_path, content).map_err(|e| e.to_string())?;
        let _ = fs::set_permissions(state_path, fs::Permissions::from_mode(0o644));
    }
    Ok(())
}

/// Append an event line to `/var/lib/pvesail/events.log`:
/// `<timestamp>\t<event>\t<detail>\n`.
pub fn write_state_event(event: &str, detail: &str) {
    let _ = fs::create_dir_all(STATE_DIR);
    let path = Path::new(STATE_DIR).join("events.log");
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let ts = Local::now().format("%Y-%m-%dT%H:%M:%S%:z");
        let _ = writeln!(f, "{}\t{}\t{}", ts, event, detail);
    }
}

pub fn now_stamp() -> String {
    Local::now().format("%Y%m%d-%H%M%S").to_string()
}

pub fn now_rfc3339() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Create a backup directory `/var/lib/pvesail/backups/<stamp>-<reason>`
/// and copy each existing file into it (preserving contents).
pub fn backup_files(reason: &str, files: &[String]) -> Result<String, String> {
    if files.is_empty() {
        return Err("no files to backup".to_string());
    }
    let dir = Path::new(BACKUP_DIR).join(format!("{}-{}", now_stamp(), reason));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for path in files {
        let src = Path::new(path);
        if !src.exists() {
            continue;
        }
        let data = fs::read(src).map_err(|e| e.to_string())?;
        let name = src.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let dst = dir.join(name);
        fs::write(&dst, data).map_err(|e| e.to_string())?;
    }
    Ok(dir.to_string_lossy().into_owned())
}

/// Atomically write a file: write to a temp file in the same directory, fsync,
/// chmod and rename over the destination.
pub fn write_file_atomic(path: &str, data: &[u8], mode: u32) -> Result<(), String> {
    let p = Path::new(path);
    let dir = p.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(".pvesail-{}.tmp", nonce));
    let res = (|| -> Result<(), String> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        f.set_permissions(fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
        f.write_all(data).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        drop(f);
        fs::rename(&tmp, p).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Replace every occurrence of `old` with `new` in `path`, creating a backup of
/// the file first when the replacement changes it.
pub fn patch_file_replace(path: &str, old: &str, new: &str) -> Result<bool, String> {
    let data = match fs::read(path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    let text = String::from_utf8_lossy(&data).into_owned();
    let replaced = text.replace(old, new);
    if replaced == text {
        return Ok(false);
    }
    let base = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let _ = backup_files(&base, &[path.to_string()]);
    let mode = fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(0o644);
    write_file_atomic(path, replaced.as_bytes(), mode)?;
    Ok(true)
}

pub fn read_trim(path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(s) => s.trim().to_string(),
        Err(_) => String::new(),
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    format!("{:x}", h.finalize())
}

pub fn file_sha256(path: &str) -> Result<String, String> {
    let data = fs::read(path).map_err(|e| e.to_string())?;
    Ok(sha256_hex(&data))
}

pub fn format_bytes(n: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    const KIB: u64 = 1024;
    if n >= MIB {
        format!("{:.1} MiB", n as f64 / MIB as f64)
    } else if n >= KIB {
        format!("{:.1} KiB", n as f64 / KIB as f64)
    } else {
        format!("{} B", n)
    }
}

pub fn os_codename() -> String {
    let text = match fs::read_to_string("/etc/os-release") {
        Ok(t) => t,
        Err(_) => return "trixie".to_string(),
    };
    for line in text.split('\n') {
        if let Some(v) = line.strip_prefix("VERSION_CODENAME=") {
            let v = v.trim().trim_matches('"');
            if !v.is_empty() {
                return v.to_string();
            }
        }
    }
    "trixie".to_string()
}

#[allow(dead_code)]
pub fn read_file_lossy(path: &str) -> Result<String, String> {
    let data = fs::read(path).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}

pub fn file_exists(path: &str) -> bool {
    Path::new(path).exists()
}

#[allow(dead_code)]
pub fn require_files(paths: &[&str]) -> Result<(), String> {
    for p in paths {
        if !Path::new(p).exists() {
            return Err(format!("missing file: {}", p));
        }
    }
    Ok(())
}

// ---- Base64 helpers (Go encoding/json uses base64 for []byte) ----

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[((n >> 18) & 63) as usize] as char);
        out.push(B64[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4];
    let mut n = 0;
    for &c in s.as_bytes() {
        if c == b'=' || c == b'\n' || c == b'\r' {
            continue;
        }
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        buf[n] = v;
        n += 1;
        if n == 4 {
            let x = ((buf[0] as u32) << 18)
                | ((buf[1] as u32) << 12)
                | ((buf[2] as u32) << 6)
                | (buf[3] as u32);
            out.push((x >> 16) as u8);
            out.push((x >> 8) as u8);
            out.push(x as u8);
            n = 0;
        }
    }
    if n == 2 {
        out.push((((buf[0] as u32) << 2) | ((buf[1] as u32) >> 4)) as u8);
    } else if n == 3 {
        let x = ((buf[0] as u32) << 10) | ((buf[1] as u32) << 4) | ((buf[2] as u32) >> 2);
        out.push((x >> 8) as u8);
        out.push(x as u8);
    }
    out
}

use crate::state::FileSnapshot;
use std::os::unix::fs::MetadataExt;

/// Capture snapshots of the given files (regular files only; symlinks are rejected).
pub fn capture_file_snapshots(files: &[String]) -> Result<Vec<FileSnapshot>, String> {
    let mut out = Vec::new();
    for path in files {
        let p = Path::new(path);
        let md = match fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                out.push(FileSnapshot {
                    path: path.clone(),
                    exists: false,
                    ..Default::default()
                });
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        if md.file_type().is_symlink() {
            let target = fs::read_link(p)
                .map(|t| t.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push(FileSnapshot {
                path: path.clone(),
                link_target: target,
                resolved_path: path.clone(),
                exists: true,
                mode: md.mode(),
                data: String::new(),
            });
            continue;
        }
        if !md.is_file() {
            return Err(format!("拒绝备份非普通文件：{}", path));
        }
        let data = fs::read(p).map_err(|e| e.to_string())?;
        out.push(FileSnapshot {
            path: path.clone(),
            link_target: String::new(),
            resolved_path: path.clone(),
            exists: true,
            mode: md.mode(),
            data: base64_encode(&data),
        });
    }
    Ok(out)
}

/// Restore file snapshots captured by `capture_file_snapshots`.
pub fn restore_file_snapshots(snapshots: &[FileSnapshot]) -> Result<(), String> {
    for snap in snapshots {
        let p = Path::new(&snap.path);
        if !snap.link_target.is_empty() {
            // Symlink snapshot: restore original symlink if currently missing, matching,
            // or replaced by a regular file (e.g. write_file_atomic over /etc/resolv.conf).
            match fs::symlink_metadata(p) {
                Ok(md) if md.file_type().is_symlink() => {
                    let cur = fs::read_link(p)
                        .map(|t| t.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if cur != snap.link_target {
                        return Err(format!("符号链接已改变，拒绝恢复到未知目标：{}", snap.path));
                    }
                    fs::remove_file(p).map_err(|e| e.to_string())?;
                }
                Ok(md) if md.is_file() => {
                    fs::remove_file(p).map_err(|e| e.to_string())?;
                }
                Ok(_) => {
                    return Err(format!("目标路径类型异常，拒绝恢复符号链接：{}", snap.path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
            std::os::unix::fs::symlink(&snap.link_target, p).map_err(|e| e.to_string())?;
            continue;
        }
        if !snap.exists {
            let _ = fs::remove_file(p);
            continue;
        }
        let data = base64_decode(&snap.data);
        let mode = if snap.mode == 0 { 0o644 } else { snap.mode };
        write_file_atomic(&snap.path, &data, mode)?;
    }
    Ok(())
}

pub fn now_stamp_with_nanos() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let _secs = now.as_secs();
    let nanos = now.subsec_nanos();
    // Local time with nanosecond suffix, approximating Go layout 20060102-150405.000000000
    let dt = Local::now();
    format!("{}.{:09}", dt.format("%Y%m%d-%H%M%S"), nanos.min(999_999_999))
}

/// Run a command with a timeout (milliseconds), capturing combined output.
/// Drains stdout/stderr concurrently on background threads so large outputs (>64 KiB)
/// cannot deadlock the child process on a full OS pipe buffer.
/// Returns Err("timeout") on timeout.
pub fn run_with_timeout(
    name: &str,
    args: &[&str],
    timeout_ms: u64,
) -> Result<(bool, String), String> {
    use std::io::Read;
    let mut child = Command::new(name)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let start = std::time::Instant::now();
    let mut timed_out = false;
    let mut exit_status = None;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                exit_status = Some(st);
                break;
            }
            Ok(None) => {
                if start.elapsed().as_millis() as u64 >= timeout_ms {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(e.to_string());
            }
        }
    }
    let mut out = stdout_handle.join().unwrap_or_default();
    let err_out = stderr_handle.join().unwrap_or_default();
    out.extend_from_slice(&err_out);
    if timed_out {
        return Err("timeout".to_string());
    }
    let status = match exit_status {
        Some(st) => st,
        None => child.wait().map_err(|e| e.to_string())?,
    };
    Ok((status.success(), String::from_utf8_lossy(&out).into_owned()))
}

pub struct HttpResponse {
    pub status: u32,
    #[allow(dead_code)]
    pub headers: String,
    pub body: Vec<u8>,
}

/// Minimal HTTP GET via curl (mirrors Go net/http behavior closely enough for
/// installer diagnostics, LXC probing and downloads). Error strings are mapped
/// to the same Chinese diagnostics used by the original program.
pub fn http_fetch(
    url: &str,
    timeout_s: u64,
    max_bytes: Option<u64>,
    range: Option<&str>,
) -> Result<HttpResponse, String> {
    let tmpdir = std::env::temp_dir().join(format!(
        "pvesail-http-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    ));
    fs::create_dir_all(&tmpdir).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(&tmpdir, fs::Permissions::from_mode(0o700));
    let hdr_path = tmpdir.join("headers");
    let body_path = tmpdir.join("body");
    let effective_timeout = if timeout_s == 0 { 120 } else { timeout_s };
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "-L",
        "--proto",
        "=http,https",
        "--proto-redir",
        "=http,https",
        "--connect-timeout",
        "8",
        "--max-time",
        &effective_timeout.to_string(),
    ]);
    if let Some(m) = max_bytes {
        cmd.args(["--max-filesize", &m.to_string()]);
    }
    if let Some(r) = range {
        cmd.args(["--range", r]);
    }
    cmd.args(["-D", &hdr_path.to_string_lossy(), "-o", &body_path.to_string_lossy()]);
    cmd.arg("-w").arg("%{http_code}");
    cmd.arg("--").arg(url);
    cmd.stdin(Stdio::null());
    let out = cmd.output().map_err(|e| e.to_string())?;
    let status_text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let code = out.status.code().unwrap_or(-1);
    if code != 0 {
        let _ = fs::remove_dir_all(&tmpdir);
        return Err(match code {
            6 => "DNS 解析失败，请检查节点 DNS".to_string(),
            7 | 28 => "连接或读取超时，请检查出口".to_string(),
            35 | 60 => "TLS 校验失败，请检查时间及证书".to_string(),
            22 => "HTTP 错误".to_string(),
            _ => "连接失败，请检查路由、代理或防火墙".to_string(),
        });
    }
    let headers = fs::read_to_string(&hdr_path).unwrap_or_default();
    let body = fs::read(&body_path).unwrap_or_default();
    let _ = fs::remove_dir_all(&tmpdir);
    let status = status_text.parse::<u32>().unwrap_or(0);
    Ok(HttpResponse { status, headers, body })
}

#[allow(dead_code)]
pub fn run_capture_stdout(name: &str, args: &[&str], timeout_ms: u64) -> Result<String, String> {
    match run_with_timeout(name, args, timeout_ms) {
        Ok((true, out)) => Ok(out),
        Ok((false, out)) => Err(if out.trim().is_empty() {
            "exit status 1".to_string()
        } else {
            out
        }),
        Err(e) => Err(e),
    }
}

/// Decompress gzip data via the system `gzip` utility (avoids extra crates).
/// Writes compressed input on a background thread while draining stdout to prevent pipe deadlock.
pub fn gunzip(data: &[u8], max_size: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = Command::new("gzip")
        .args(["-dc"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let input = data.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let mut too_large = false;
    loop {
        let n = stdout.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > max_size {
            let _ = child.kill();
            too_large = true;
            break;
        }
    }
    drop(stdout);
    let _ = writer.join();
    let status = child.wait().map_err(|e| e.to_string())?;
    if too_large {
        return Err("too large".to_string());
    }
    if !status.success() {
        return Err("gzip failed".to_string());
    }
    Ok(out)
}
