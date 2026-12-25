//! PVE overview page enhancement, subscription/repo notice patch, config,
//! fan safety, caches and restore helpers.

use std::fs;
use std::path::Path;

use regex::Regex;

use crate::app::{App, ERR_CANCELLED};
use crate::util::{
    backup_files, capture_file_snapshots, command_output, look_path, now_stamp_with_nanos,
    read_trim, restore_file_snapshots, run_live, run_quiet, write_file_atomic, write_state_event,
    VERSION,
};

const NODES_PM: &str = "/usr/share/perl5/PVE/API2/Nodes.pm";
const PVEMANAGER_JS: &str = "/usr/share/pve-manager/js/pvemanagerlib.js";
const INDEX_TPL: &str = "/usr/share/pve-manager/index.html.tpl";
const PROXMOXLIB_JS: &str = "/usr/share/javascript/proxmox-widget-toolkit/proxmoxlib.js";
const OVERVIEW_CONF: &str = "/var/lib/pvesail/overview.conf";

const NODES_PATCH: &str = include_str!("templates/nodes_overview_patch.txt");
const PVEMANAGER_PATCH: &str = include_str!("templates/pvemanager_overview_patch.txt");

pub const OVERVIEW_FIELDS: &[(&str, &str)] = &[
    ("show_realtime", "实时主频"),
    ("show_minmax", "最小/最大主频"),
    ("show_threads", "线程频率"),
    ("show_mode", "CPU 工作模式"),
    ("show_power", "CPU 功耗"),
    ("show_cpu_temp", "CPU 温度"),
    ("show_core_temp", "核心温度"),
    ("show_gpu_temp", "核显温度"),
    ("show_board_temp", "主板温度"),
    ("show_chassis_temp", "机箱/环境温度"),
    ("show_fan", "风扇转速"),
    ("show_ups", "UPS/内置电池"),
    ("show_nvme", "磁盘信息"),
];

pub fn overview_config_text(selected: &[(String, bool)], align: &str) -> Result<String, String> {
    let align = if align.trim().is_empty() { "right" } else { align.trim() };
    if !matches!(align, "left" | "right" | "center" | "tile") {
        return Err("布局必须是 left/right/center/tile".to_string());
    }
    let mut out = String::new();
    for (key, on) in selected {
        out.push_str(&format!("{}={}\n", key, if *on { "1" } else { "0" }));
    }
    out.push_str(&format!("align={}\n", align));
    Ok(out)
}

pub fn validate_overview_config(text: &str) -> Result<(), String> {
    if text.len() > 16 * 1024 {
        return Err("概要显示配置过大".to_string());
    }
    for line in text.split('\n') {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k == "align" {
                if !matches!(v, "left" | "right" | "center" | "tile") {
                    return Err("概要配置包含未知字段，拒绝公开文件读取权限".to_string());
                }
            } else if OVERVIEW_FIELDS.iter().any(|(f, _)| *f == k) {
                if v != "0" && v != "1" {
                    return Err("概要配置包含未知字段，拒绝公开文件读取权限".to_string());
                }
            } else {
                return Err("概要配置包含未知字段，拒绝公开文件读取权限".to_string());
            }
        } else {
            return Err("概要配置包含未知字段，拒绝公开文件读取权限".to_string());
        }
    }
    Ok(())
}

pub fn save_overview_config_at(path: &str, text: &str) -> Result<(), String> {
    if let Ok(md) = fs::symlink_metadata(path) {
        if md.file_type().is_symlink() || !md.is_file() {
            return Err("概要配置必须是普通文件，拒绝符号链接".to_string());
        }
    }
    validate_overview_config(text)?;
    write_file_atomic(path, text.as_bytes(), 0o644)
}

pub fn repair_overview_config_permissions() -> Result<(), String> {
    let path = OVERVIEW_CONF;
    if let Ok(md) = fs::symlink_metadata(path) {
        if md.file_type().is_symlink() || !md.is_file() {
            return Err("概要配置不是有效的普通显示配置".to_string());
        }
        let text = fs::read_to_string(path).unwrap_or_default();
        validate_overview_config(&text)?;
        let _ = backup_files("overview-config-permissions", &[path.to_string()]);
        fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o644))
            .map_err(|e| format!("备份旧概要配置：{}", e))?;
    }
    Ok(())
}

pub fn verify_overview_access(path: &str) -> Result<(), String> {
    let access = crate::diagnostics::web_access(path);
    if access == "可读" || access == "未生成" {
        Ok(())
    } else {
        Err(format!(
            "概要配置已保存，但网页读取未通过验证（{}）。请核对 www-data 对 {} 的遍历权限和 {} 的读取权限。未自动放宽目录权限",
            access,
            "/var/lib/pvesail",
            path
        ))
    }
}

pub fn report_overview_access() -> String {
    if !Path::new(OVERVIEW_CONF).exists() {
        return format!("显示配置 www-data 未生成（{}）", OVERVIEW_CONF);
    }
    match verify_overview_access(OVERVIEW_CONF) {
        Ok(()) => format!("显示配置 www-data 可读（{}）", OVERVIEW_CONF),
        Err(e) => e,
    }
}

// ---- Patch helpers ----

pub fn remove_marker_block(text: &str, begin: &str, end: &str) -> String {
    let pattern = format!(
        r"(?s)\n?[ \t]*(?://|#)?\s*{}\b.*?[ \t]*(?://|#)?\s*{}\b[^\n]*\n?",
        regex::escape(begin),
        regex::escape(end)
    );
    if let Ok(re) = Regex::new(&pattern) {
        re.replace_all(text, "\n").into_owned()
    } else {
        text.to_string()
    }
}

#[allow(dead_code)]
pub fn find_js_object_start(text: &str, pos: usize) -> Option<usize> {
    let re = Regex::new(r"(?m)^[ \t]*\{[ \t]*$").unwrap();
    for m in re.find_iter(&text[pos..]) {
        return Some(pos + m.start());
    }
    None
}

pub fn find_js_object_end(text: &str, start: usize) -> Option<usize> {
    // Naive brace matcher respecting strings/comments is complex; use depth counting.
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

pub fn is_pvesail_overview_widget_block(block: &str) -> bool {
    block.contains("pvesail-")
        || block.contains("PVESAIL_")
        || block.contains("pvesail_overview_options")
}

pub fn remove_legacy_overview_widgets(text: &str) -> String {
    let titles = [
        r#"title:\s*gettext\(["']CPU["']\)"#,
        r#"title:\s*gettext\(["']传感器["']\)"#,
        r#"title:\s*gettext\(["']UPS 信息["']\)"#,
        r#"title:\s*gettext\(["']NVME 1["']\)"#,
        r#"title:\s*gettext\(["']磁盘["']\)"#,
    ];
    let mut out = text.to_string();
    for t in titles {
        if let Ok(re) = Regex::new(t) {
            for m in re.find_iter(&out.clone()) {
                // Find enclosing JS object boundaries and remove if legacy PVESail block.
                let start = out[..m.start()].rfind('{').unwrap_or(0);
                if let Some(end) = find_js_object_end(&out, start) {
                    let block = &out[start..end];
                    if block.contains("data.cpu_info")
                        || block.contains("data.sensors_info")
                        || block.contains("data.ups_info")
                        || block.contains("data.nvme_info")
                        || block.contains("data.disk_info")
                        || block.contains("nvme0_status")
                    {
                        if is_pvesail_overview_widget_block(block) || !block.contains("pvesail-v") {
                            let mut new_out = String::new();
                            new_out.push_str(&out[..start]);
                            new_out.push('\n');
                            new_out.push_str(&out[end..]);
                            out = new_out;
                            break;
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn patch_cpu_model_renderer(text: &str) -> Result<String, String> {
    let block = "            // PVESAIL_BEGIN_CPU_MODEL_RENDERER\n            renderer: function(value) {\n                let text = Proxmox.Utils.render_cpu_model(value);\n                return String(text || \"\")\n                    .replace(/\\((\\d+)\\s+套接字\\)/g, \"($1 个物理 CPU)\")\n                    .replace(/\\((\\d+)\\s+sockets?\\)/gi, \"($1 个物理 CPU)\");\n            },\n            // PVESAIL_END_CPU_MODEL_RENDERER\n";
    let strip_re = Regex::new(r"(?s)[ \t]*//\s*PVESAIL_BEGIN_CPU_MODEL_RENDERER.*?[ \t]*//\s*PVESAIL_END_CPU_MODEL_RENDERER[^\n]*\n?").unwrap();
    let mut out = strip_re.replace_all(text, "").into_owned();
    let anchor = Regex::new(r#"(?s)([ \t]*itemId:\s*['\"]cpus['\"][\s\S]*?textField:\s*['\"]cpuinfo['\"],\n)[ \t]*renderer:\s*Proxmox\.Utils\.render_cpu_model,\n"#).unwrap();
    if let Some(m) = anchor.captures(&out) {
        let full = m.get(0).unwrap();
        let prefix = m.get(1).unwrap();
        out = format!(
            "{}{}{}{}",
            &out[..full.start()],
            prefix.as_str(),
            block,
            &out[full.end()..]
        );
    }
    Ok(out)
}

pub fn set_status_view_height(text: &str) -> Result<String, String> {
    let re = Regex::new(r#"(?s)(Ext\.define\(['\"]PVE\.node\.StatusView['\"],\s*\{[\s\S]*?\n)([ \t]*)(?:height|minHeight):\s*[0-9]+,([\s\S]*?\n[ \t]*bodyPadding:)"#).unwrap();
    if !re.is_match(text) {
        return Err("pvemanagerlib.js StatusView height anchor not found".to_string());
    }
    Ok(re
        .replace_all(text, "${1}${2}minHeight: 430,${3}")
        .into_owned())
}

pub fn patch_nodes_text(text: &str) -> Result<String, String> {
    let mut out = remove_marker_block(text, "PVESAIL_BEGIN_NODES_STATUS", "PVESAIL_END_NODES_STATUS");
    out = remove_marker_block(&out, "PVESAIL_BEGIN_OVERVIEW", "PVESAIL_END_OVERVIEW");
    let anchor = Regex::new(r#"\n[ \t]*\$res->\{pveversion\} = PVE::pvecfg::package\(\) \. "/" \. PVE::pvecfg::version_text\(\);\n"#).unwrap();
    let matches: Vec<_> = anchor.find_iter(&out).collect();
    if matches.len() != 1 {
        return Err("Nodes.pm status pveversion anchor not found".to_string());
    }
    let m = &matches[0];
    Ok(format!(
        "{}{}{}",
        &out[..m.end()],
        NODES_PATCH,
        &out[m.end()..]
    ))
}

pub fn patch_pve_manager_js_text(text: &str) -> Result<String, String> {
    let mut out = patch_cpu_model_renderer(text)?;
    out = remove_marker_block(&out, "PVESAIL_BEGIN_JS_STATUS", "PVESAIL_END_JS_STATUS");
    out = remove_marker_block(&out, "PVESAIL_BEGIN_OVERVIEW", "PVESAIL_END_OVERVIEW");
    out = remove_legacy_overview_widgets(&out);
    out = set_status_view_height(&out)?;
    let anchor = Regex::new(r#"(?s)\n[ \t]*\{[ \t]*\n[ \t]*itemId:\s*['"]version['"][\s\S]*?textField:\s*['"]pveversion['"][\s\S]*?value:\s*['"]['"][,\s\n\t]*\},"#).unwrap();
    let matches: Vec<_> = anchor.find_iter(&out).collect();
    if matches.len() != 1 {
        return Err("pvemanagerlib.js pveversion widget anchor not found".to_string());
    }
    let m = &matches[0];
    Ok(format!(
        "{}{}{}",
        &out[..m.end()],
        PVEMANAGER_PATCH,
        &out[m.end()..]
    ))
}

pub fn patch_index_text(text: &str) -> Result<String, String> {
    let re = Regex::new(r"pvemanagerlib\.js\?ver=\[% version %\](?:-pvesail-v[0-9]+)*").unwrap();
    if re.find_iter(text).count() != 1 {
        return Err("index.html.tpl 缺少唯一的 pvemanagerlib 版本锚点".to_string());
    }
    Ok(re
        .replace_all(text, "pvemanagerlib.js?ver=[% version %]-pvesail-v51")
        .into_owned())
}

pub fn manager_has_native_qemu_cpu_wizard(text: &str) -> bool {
    let re = Regex::new(r#"(?s)xtype:\s*['"]pveQemuProcessorPanel['"][\s\S]{0,500}?title:\s*gettext\(["']CPU["']\)"#).unwrap();
    re.is_match(text)
}

pub fn pve_manager_has_broad_height_patch(text: &str) -> bool {
    let re = Regex::new(r"(?m)^[ \t]*height:\s*560").unwrap();
    re.is_match(text) && !text.contains("PVESAIL_BEGIN_OVERVIEW")
}

const LEGACY_OVERVIEW_BLOCKS: &[(&str, &str)] = &[
    ("5bc302e026da113295caa81d87c9c2d741cf44f7af3e866e17120a1b36ae8538", "v1.2.57–59"),
    ("4d11a8ca1ebb902180388fdf430df997e5ffe0c1bf7e85dfb6c6b6527713455c", "v1.2.60–61"),
    ("82e783ab0e43440abfc250e6f61a2cd2b54c250868362cdd6f1c9d0f5fa4505c", "v1.2.65"),
    ("f0f003fe814c25d9ec608a681863d1bc81869f6e08b09beb31d82a4412eac205", "v1.2.57–61"),
    ("c89074ec6ddf055f7bab9cc9c6fe12cd2276530595fac5a44ace70fa517b1c45", "v1.2.65"),
    ("510bef57cbc882f19eb90f748800ed460e92a663acb96a8bc43f08828f6aa278", "v1.2.62"),
    ("664ebad7e55ee966ae45fc4ba8c29b2030b9c0e9bb4c6bb61065468baab4f7c6", "v1.2.62"),
    ("4d5ef8be9a864809302c2fc131d064c6029f3f50860a9b1241487883a0462a45", "v1.2.63"),
    ("49f05faba4d20255b81ae6276f7028a229ac48a8769c0efdb4e6cc0dd96b5a3f", "v1.2.63"),
    ("cde64bb5c152f575852350107f93d9f920ecf5e1cdec4f9fd0f99a0680e5f6e2", "v1.2.64"),
    ("8f4d4b6b7046adb228ab90e78746237cd6d12e8584904758b1bfde8873ecf8b1", "v1.2.64"),
];

fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0)
}

fn line_end(text: &str, pos: usize) -> usize {
    text[pos..].find('\n').map(|i| pos + i).unwrap_or(text.len())
}

pub fn inspect_overview_block(name: &str, expected: &str, prefix: &str, text: &str) -> String {
    let begin_marker = format!("{} PVESAIL_BEGIN_OVERVIEW", prefix);
    let end_marker = format!("{} PVESAIL_END_OVERVIEW", prefix);
    let bcount = text.matches("PVESAIL_BEGIN_OVERVIEW").count();
    let ecount = text.matches("PVESAIL_END_OVERVIEW").count();
    if bcount == 0 && ecount == 0 {
        return "未安装或已被系统更新替换".to_string();
    }
    if bcount != 1 || ecount != 1 {
        return "补丁标记不完整或重复".to_string();
    }
    let bi = text.find("PVESAIL_BEGIN_OVERVIEW").unwrap();
    let ei = text.find("PVESAIL_END_OVERVIEW").unwrap();
    if ei < bi {
        return "补丁标记不完整或重复".to_string();
    }
    let bs = line_start(text, bi);
    let be = line_end(text, bi);
    let es = line_start(text, ei);
    let ee = line_end(text, ei);
    if text[bs..be].trim() != begin_marker || text[es..ee].trim() != end_marker {
        return "标记所在行含未知内容".to_string();
    }
    let block = &text[bs..ee];
    if block.trim() == expected.trim() {
        return "当前版本".to_string();
    }
    let hash = crate::util::sha256_hex(block.trim().as_bytes());
    if let Some((_, ver)) = LEGACY_OVERVIEW_BLOCKS.iter().find(|(h, _)| *h == hash) {
        return format!("旧版 {}", ver);
    }
    let mut status = "内容被修改或版本未知".to_string();
    if name == "Nodes.pm" {
        if !block.contains("--read-remote-nut") {
            status.push_str("，缺少远程 NUT 入口");
        }
        let ups_ok = if let Some((_, after)) = block.split_once("$res->{ups_info} = $pvesail_run_shell->(2, q@") {
            after.contains("@);")
        } else {
            false
        };
        if !ups_ok {
            status.push_str("，UPS 命令模板异常");
        }
    }
    status
}

#[allow(dead_code)]
pub fn overview_parts(nodes: &str, js: &str, index: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Nodes.pm", inspect_overview_block("Nodes.pm", NODES_PATCH, "#", nodes)),
        ("pvemanagerlib.js", inspect_overview_block("pvemanagerlib.js", PVEMANAGER_PATCH, "//", js)),
        (
            "index.html.tpl",
            if index.contains("-pvesail-v51") {
                "当前版本".to_string()
            } else {
                "未安装或已被系统更新替换".to_string()
            },
        ),
    ]
}

pub fn known_overview_index() -> &'static str {
    "51"
}

pub fn current_overview_index(index_text: &str) -> Option<String> {
    let re = Regex::new(r#"pvemanagerlib\.js\?ver=\[% version %\]-pvesail-v([0-9]+)(?:["'\s]|-|$)"#).unwrap();
    let matches: Vec<_> = re.find_iter(index_text).collect();
    if matches.len() != 1 {
        return None;
    }
    re.captures(index_text).map(|m| m[1].to_string())
}

#[derive(Default, Clone, Debug)]
pub struct OverviewPatchState {
    pub installed: bool,
    pub unknown: bool,
    pub reasons: Vec<String>,
    pub current: bool,
}

pub fn overview_patch_state_from_texts(nodes: &str, js: &str, index: &str) -> OverviewPatchState {
    let mut st = OverviewPatchState::default();
    let nodes_status = inspect_overview_block("Nodes.pm", NODES_PATCH, "#", nodes);
    let js_status = inspect_overview_block("pvemanagerlib.js", PVEMANAGER_PATCH, "//", js);
    let any_marker = nodes.contains("PVESAIL_BEGIN_OVERVIEW")
        || js.contains("PVESAIL_BEGIN_OVERVIEW")
        || index.contains("pvesail-v")
        || index.contains("pvesail-ui-v");
    st.installed = any_marker || overview_installed_in_events();
    for (name, status) in [("Nodes.pm", nodes_status), ("pvemanagerlib.js", js_status)] {
        if status == "当前版本" {
            continue;
        }
        if status == "未安装或已被系统更新替换" {
            if st.installed {
                st.reasons.push(format!("{} 未安装或已被系统更新替换", name));
            }
            continue;
        }
        if status.starts_with("旧版 ") {
            st.reasons.push(format!("{} {}", name, status));
        } else if status == "补丁标记不完整或重复" || status == "标记所在行含未知内容" || status == "内容被修改或版本未知" || status.contains("缺少远程 NUT 入口") || status.contains("UPS 命令模板异常") {
            st.unknown = true;
            st.reasons.push(format!("{} {}", name, status));
        }
    }
    // Index version marker
    let idx_count = index.matches("pvesail-v").count();
    if idx_count > 1 || (idx_count == 1 && current_overview_index(index).is_none()) {
        st.unknown = true;
        st.reasons.push("index.html.tpl 存在未知或重复版本标记".to_string());
    } else if current_overview_index(index).as_deref() != Some(known_overview_index()) {
        if st.installed {
            st.reasons.push("index.html.tpl 页面 JS 缓存后缀不是 pvesail-v51".to_string());
        }
    }
    // Legacy / missing feature checks
    if js.contains("title: gettext(\"NVME 1\")") || js.contains("title: gettext('NVME 1')") {
        st.reasons.push("仍包含旧版 NVME 1 单盘标题".to_string());
    }
    if !js.contains("title: gettext(\"磁盘\")") && !js.contains("title: gettext('磁盘')") {
        st.reasons.push("未检测到新版磁盘聚合标题".to_string());
    }
    if !js.contains("grid-template-columns:minmax(56px,auto) minmax(0,1fr)") {
        st.reasons.push("未检测到新版多行磁盘布局".to_string());
    }
    if !(js.contains("Data Units Read") && js.contains("Data Units Written")) {
        st.reasons.push("未检测到读写量字段解析".to_string());
    }
    if !(nodes.contains("PVESAIL_DISK_BEGIN") && nodes.contains("Namespace 1 Size/Capacity")) {
        st.reasons.push("后端磁盘分段或容量字段缺失".to_string());
    }
    if !nodes.contains("PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin") {
        st.reasons.push("后端采集未设置完整 PATH".to_string());
    }
    if !nodes.contains("/var/lib/pvesail/disk-smart-cache") {
        st.reasons.push("后端未读取 root 磁盘 SMART 缓存".to_string());
    }
    if !nodes.contains("PVESAIL_POWER_V2") {
        st.reasons.push("后端 CPU 功耗采集器不是统一原生版本".to_string());
    }
    if !nodes.contains("PVESAIL_UPS_BATTERY_V1") {
        st.reasons.push("后端 UPS 未支持标准主机电池回退".to_string());
    }
    if !nodes.contains("v ~ /F/") {
        st.reasons.push("后端 NVMe 温度未兼容华氏输出".to_string());
    }
    if nodes.contains("--it5571-read-only-fans") || nodes.contains("/run/pvesail-fans") {
        st.reasons.push("后端仍包含已停用的原始 EC 风扇探测".to_string());
    }
    if !manager_has_native_qemu_cpu_wizard(js) {
        st.reasons.push("QEMU 创建向导 CPU 页面缺失".to_string());
    }
    st.current = st.installed && !st.unknown && st.reasons.is_empty();
    st
}

pub fn read_overview_patch_state_full() -> OverviewPatchState {
    let nodes = fs::read_to_string(NODES_PM).unwrap_or_default();
    let js = fs::read_to_string(PVEMANAGER_JS).unwrap_or_default();
    let index = fs::read_to_string(INDEX_TPL).unwrap_or_default();
    overview_patch_state_from_texts(&nodes, &js, &index)
}

pub fn read_overview_patch_state() -> Vec<(String, String, bool)> {
    let nodes = fs::read_to_string(NODES_PM).unwrap_or_default();
    let js = fs::read_to_string(PVEMANAGER_JS).unwrap_or_default();
    let index = fs::read_to_string(INDEX_TPL).unwrap_or_default();
    let mut out = Vec::new();
    for (name, status) in [
        ("Nodes.pm", inspect_overview_block("Nodes.pm", NODES_PATCH, "#", &nodes)),
        ("pvemanagerlib.js", inspect_overview_block("pvemanagerlib.js", PVEMANAGER_PATCH, "//", &js)),
    ] {
        let ok = status == "当前版本";
        out.push((name.to_string(), status, ok));
    }
    let idx_ok = current_overview_index(&index).as_deref() == Some(known_overview_index());
    out.push((
        "index.html.tpl".to_string(),
        if idx_ok { "当前版本".to_string() } else { "未安装或已被系统更新替换".to_string() },
        idx_ok,
    ));
    out
}

pub fn overview_status() -> String {
    let mut out = String::new();
    out.push_str("PVE 概要增强状态\n");
    for (name, status, ok) in read_overview_patch_state() {
        out.push_str(&format!("  {}: {} ({})\n", name, status, if ok { "ok" } else { "stale" }));
    }
    out.push_str(&format!("  工具版本: {}\n", VERSION));
    let full_state = read_overview_patch_state_full();
    if !full_state.current && !full_state.reasons.is_empty() {
        out.push_str(&format!("  stale: {}\n", full_state.reasons.join("; ")));
    }
    out.push_str("\nOverview patch state:\n");
    for (name, status, ok) in read_overview_patch_state() {
        out.push_str(&format!("  {}: {} {}\n", name, status, if ok { "ok" } else { "stale" }));
    }
    let conf = read_trim(OVERVIEW_CONF);
    out.push_str(&format!("  概要配置: {}\n", if conf.is_empty() { "<默认>" } else { &conf }));
    out.push_str(&crate::diagnostics::overview_readout());
    out.push('\n');
    out.push_str("Dependency check:\n");
    for (cmd, label) in [
        ("timeout", "timeout"),
        ("sensors", "sensors"),
        ("smartctl", "smartctl"),
        ("iostat", "iostat"),
        ("turbostat", "turbostat"),
        ("nvme", "nvme"),
        ("apcaccess", "apcaccess"),
        ("upsc", "upsc"),
        ("lsusb", "lsusb"),
    ] {
        if look_path(cmd).is_some() {
            out.push_str(&format!("  {:<10} ok\n", label));
        } else {
            out.push_str(&format!("  {:<10} missing\n", label));
        }
    }
    out.push_str("\nSensor policy: standard hwmon/IPMI read-only; raw EC probing and automatic driver loading disabled\n");
    out.push_str(&overview_fan_safety_status());
    out.push_str(&format!(
        "Overview baseline cache timer: {}\n",
        command_output("systemctl", &["is-active", "pvesail-overview-baseline-cache.timer"]).trim()
    ));
    out.push_str(&format!(
        "Disk SMART cache timer: {}\n",
        command_output("systemctl", &["is-active", "pvesail-disk-smart-cache.timer"]).trim()
    ));
    out.push_str(&format!(
        "CPU power cache timer: {}\n",
        command_output("systemctl", &["is-active", "pvesail-package-power.timer"]).trim()
    ));
    out.push_str(&format!(
        "Fan cache timer: {}\n",
        command_output("systemctl", &["is-active", "pvesail-fan-cache.timer"]).trim()
    ));
    out.push_str(&format!(
        "apcupsd service: {}\n",
        command_output("systemctl", &["is-active", "apcupsd"]).trim()
    ));
    if !detect_usb_ups_model().is_empty() {
        out.push_str("检测到 USB UPS 设备\n");
    }
    out
}

pub fn fan_input_count() -> usize {
    let mut count = 0usize;
    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for h in entries.flatten() {
            if let Ok(fans) = fs::read_dir(h.path()) {
                for f in fans.flatten() {
                    let name = f.file_name().to_string_lossy().into_owned();
                    if name.starts_with("fan") && name.ends_with("_input") {
                        if let Ok(v) = fs::read_to_string(f.path()) {
                            if v.trim().parse::<u64>().unwrap_or(0) > 0 {
                                count += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    count
}

pub fn module_loaded(name: &str) -> bool {
    Path::new(&format!("/sys/module/{}", name)).exists()
}

pub fn overview_fan_safety_status() -> String {
    let mut out = String::new();
    out.push_str(&format!("标准 hwmon 有效风扇输入：{}\n", fan_input_count()));
    out.push_str("原始 IT5571 /dev/port 探测：已停用\n");
    out.push_str("自动 sensors-detect / DKMS / modprobe：已停用\n");
    let candidates = [
        "it87",
        "nct6683",
        "nct6687",
        "nct6775",
        "nct6694",
        "dell_smm",
        "gigabyte_wmi",
        "it5571_ec_hwmon",
        "asus_ec_sensors",
    ];
    let loaded: Vec<&str> = candidates.iter().copied().filter(|m| module_loaded(m)).collect();
    if loaded.is_empty() {
        out.push_str("已加载的旧版候选模块：无\n");
    } else {
        out.push_str(&format!("已加载的旧版候选模块：{}\n", loaded.join(", ")));
        out.push_str("提示：不会在线卸载这些模块；请安排受控重启后复核。\n");
    }
    let legacy_files = [
        "/etc/modules-load.d/pvesail-fan-sensors.conf",
        "/etc/modules-load.d/pvesail-it5571-ec-hwmon.conf",
    ];
    let existing: Vec<&str> = legacy_files.iter().copied().filter(|f| Path::new(f).exists()).collect();
    if !existing.is_empty() {
        out.push_str(&format!("仍存在工具自启配置：{}\n", existing.join(", ")));
    }
    out
}

pub fn detect_usb_ups_model() -> String {
    if look_path("lsusb").is_none() {
        return String::new();
    }
    let out = command_output("lsusb", &[]);
    let re_ups = Regex::new(r"(?i)(Uninterruptible Power Supply|American Power Conversion|APC|Eaton|CyberPower|UPS)").unwrap();
    let re_line = Regex::new(r"^Bus [0-9]+ Device [0-9]+: ID [^ ]+ ").unwrap();
    let mut found = Vec::new();
    for line in out.split('\n') {
        let line = line.trim();
        if line.is_empty() || !re_ups.is_match(line) {
            continue;
        }
        found.push(re_line.replace(line, "").to_string());
    }
    found.join("\n")
}

pub fn apcupsd_status() -> String {
    if look_path("apcaccess").is_none() {
        return String::new();
    }
    command_output("apcaccess", &["status"])
}

pub fn apcupsd_usable_status(status: &str) -> bool {
    let upper = status.to_uppercase();
    upper.contains("STATUS") && !upper.contains("COMMLOST")
}

pub fn nut_ups_status() -> String {
    if look_path("upsc").is_none() {
        return String::new();
    }
    let out = command_output("upsc", &["-l"]);
    let fields: Vec<&str> = out.split_whitespace().collect();
    if fields.is_empty() {
        return String::new();
    }
    let out2 = command_output("upsc", &[fields[0]]);
    if out2.to_lowercase().contains("ups.status") {
        out2
    } else {
        String::new()
    }
}

pub fn summarize_ups_status(status: &str) -> String {
    let mut lines_out: Vec<String> = Vec::new();
    for line in status.split('\n') {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let upper = line.to_uppercase();
        let lower = line.to_lowercase();
        let apc_match = upper.starts_with("MODEL")
            || upper.starts_with("STATUS")
            || upper.starts_with("LOAD")
            || upper.starts_with("BCHARGE")
            || upper.starts_with("TIMELEFT")
            || upper.starts_with("LINEV")
            || upper.starts_with("BATTV");
        let nut_match = lower.starts_with("device.model:")
            || lower.starts_with("ups.model:")
            || lower.starts_with("ups.status:")
            || lower.starts_with("ups.load:")
            || lower.starts_with("battery.charge:")
            || lower.starts_with("battery.runtime:")
            || lower.starts_with("input.voltage:");
        if apc_match || nut_match {
            lines_out.push(line.to_string());
        }
    }
    lines_out.join("\n")
}

pub fn set_apcupsd_directive(text: &str, key: &str, value: &str) -> String {
    let line = if value.is_empty() {
        key.to_string()
    } else {
        format!("{} {}", key, value)
    };
    let pattern = format!(r"(?m)^[ \t]*{}\b.*$", regex::escape(key));
    let re = Regex::new(&pattern).unwrap();
    if re.is_match(text) {
        return re.replace_all(text, line.as_str()).into_owned();
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return format!("{}\n", line);
    }
    format!("{}\n{}\n", text.trim_end_matches('\n'), line)
}

pub fn set_shell_var(text: &str, name: &str, value: &str) -> String {
    let line = format!("{}={}", name, value);
    let pattern = format!(r"(?m)^[ \t]*{}=.*$", regex::escape(name));
    let re = Regex::new(&pattern).unwrap();
    if re.is_match(text) {
        return re.replace_all(text, line.as_str()).into_owned();
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return format!("{}\n", line);
    }
    format!("{}\n{}\n", text.trim_end_matches('\n'), line)
}

pub fn apcupsd_usb_config_text(existing: &str) -> String {
    let mut text = if existing.trim().is_empty() {
        "# Managed by PVESail for APC USB UPS monitoring.\n".to_string()
    } else {
        existing.to_string()
    };
    let directives = [
        ("UPSCABLE", "usb"),
        ("UPSTYPE", "usb"),
        ("DEVICE", ""),
        ("BATTERYLEVEL", "5"),
        ("MINUTES", "3"),
        ("TIMEOUT", "0"),
        ("NETSERVER", "on"),
        ("NISIP", "127.0.0.1"),
        ("NISPORT", "3551"),
    ];
    for (k, v) in directives {
        text = set_apcupsd_directive(&text, k, v);
    }
    format!("{}\n", text.trim_end_matches('\n'))
}

pub fn existing_files(paths: &[&str]) -> Vec<String> {
    paths.iter().filter(|p| Path::new(p).exists()).map(|p| (*p).to_string()).collect()
}

pub fn overview_baseline_script_is_unsafe(script: &str) -> bool {
    script.contains("--it5571-read-only-fans") || script.contains("/run/pvesail-fans")
}

const OVERVIEW_DEP_TABLE: &[(&str, &str)] = &[
    ("cpupower", "linux-cpupower"),
    ("turbostat", "linux-cpupower"),
    ("sensors", "lm-sensors"),
    ("smartctl", "smartmontools"),
    ("iostat", "sysstat"),
    ("lsblk", "util-linux"),
    ("ipmitool", "ipmitool"),
    ("nvme", "nvme-cli"),
    ("lsusb", "usbutils"),
];

pub fn missing_overview_dependency_packages() -> Vec<String> {
    let arch = crate::util::host_arch();
    let mut missing = Vec::new();
    for (cmd, pkg) in OVERVIEW_DEP_TABLE {
        if *cmd == "turbostat" && arch != "amd64" {
            continue;
        }
        if look_path(cmd).is_none() && !missing.iter().any(|p| p == pkg) {
            missing.push((*pkg).to_string());
        }
    }
    missing
}

pub fn install_overview_deps() -> Result<(), String> {
    disable_legacy_overview_hardware_automation()?;
    let missing = missing_overview_dependency_packages();
    if missing.is_empty() {
        return Ok(());
    }
    run_live("apt-get", &["update"], &[])?;
    let mut args: Vec<&str> = vec!["install", "-y", "--reinstall"];
    for m in &missing {
        args.push(m.as_str());
    }
    run_live("apt-get", &args, &[("DEBIAN_FRONTEND", "noninteractive")])
}

pub fn install_overview_caches() -> Result<(), String> {
    install_overview_baseline_cache_timer()?;
    install_disk_smart_cache_timer()?;
    if Path::new("/usr/local/bin/pvesail").is_file() {
        if let Err(e) = crate::power::install_package_power_cache_at(crate::util::BACKUP_DIR) {
            eprintln!("提示：封装功耗缓存服务安装未完成（{}）", e);
        }
    }
    Ok(())
}

pub const BASELINE_SERVICE: &str = "# Managed by PVESail: overview baseline max cache\n[Unit]\nDescription=PVESail overview baseline max cache\n\n[Service]\nType=oneshot\nExecStart=/usr/local/lib/pvesail/overview-baseline-cache.sh\n";
pub const BASELINE_TIMER: &str = "# Managed by PVESail: overview baseline max cache\n[Unit]\nDescription=Refresh PVESail overview baseline max cache\n\n[Timer]\nOnBootSec=20s\nOnUnitActiveSec=10min\nAccuracySec=30s\nUnit=pvesail-overview-baseline-cache.service\n\n[Install]\nWantedBy=timers.target\n";
pub const DISK_SERVICE: &str = "# Managed by PVESail: disk SMART cache\n[Unit]\nDescription=PVESail disk SMART cache\n\n[Service]\nType=oneshot\nExecStart=/usr/local/lib/pvesail/disk-smart-cache.sh\n";
pub const DISK_TIMER: &str = "# Managed by PVESail: disk SMART cache\n[Unit]\nDescription=Refresh PVESail disk SMART cache\n\n[Timer]\nOnBootSec=30s\nOnUnitActiveSec=5min\nAccuracySec=30s\nUnit=pvesail-disk-smart-cache.service\n\n[Install]\nWantedBy=timers.target\n";

pub fn install_overview_baseline_cache_timer() -> Result<(), String> {
    let script = "/usr/local/lib/pvesail/overview-baseline-cache.sh";
    let svc = "/etc/systemd/system/pvesail-overview-baseline-cache.service";
    let timer = "/etc/systemd/system/pvesail-overview-baseline-cache.timer";
    fs::create_dir_all("/usr/local/lib/pvesail").map_err(|e| e.to_string())?;
    write_file_atomic(script, crate::assets::OVERVIEW_BASELINE_SCRIPT.as_bytes(), 0o755)?;
    write_file_atomic(svc, BASELINE_SERVICE.as_bytes(), 0o644)?;
    write_file_atomic(timer, BASELINE_TIMER.as_bytes(), 0o644)?;
    run_live("systemctl", &["daemon-reload"], &[])?;
    run_live("systemctl", &["enable", "--now", "pvesail-overview-baseline-cache.timer"], &[])?;
    let _ = run_live("systemctl", &["start", "--no-block", "pvesail-overview-baseline-cache.service"], &[]);
    Ok(())
}

pub fn install_disk_smart_cache_timer() -> Result<(), String> {
    let script = "/usr/local/lib/pvesail/disk-smart-cache.sh";
    let svc = "/etc/systemd/system/pvesail-disk-smart-cache.service";
    let timer = "/etc/systemd/system/pvesail-disk-smart-cache.timer";
    fs::create_dir_all("/usr/local/lib/pvesail").map_err(|e| e.to_string())?;
    write_file_atomic(script, crate::assets::DISK_SMART_CACHE_SCRIPT.as_bytes(), 0o755)?;
    write_file_atomic(svc, DISK_SERVICE.as_bytes(), 0o644)?;
    write_file_atomic(timer, DISK_TIMER.as_bytes(), 0o644)?;
    run_live("systemctl", &["daemon-reload"], &[])?;
    run_live("systemctl", &["enable", "--now", "pvesail-disk-smart-cache.timer"], &[])?;
    let _ = run_live("systemctl", &["start", "--no-block", "pvesail-disk-smart-cache.service"], &[]);
    Ok(())
}

pub fn disable_legacy_overview_hardware_automation() -> Result<String, String> {
    let baseline_script = "/usr/local/lib/pvesail/overview-baseline-cache.sh";
    let baseline_text = fs::read_to_string(baseline_script).unwrap_or_default();
    let unsafe_baseline = overview_baseline_script_is_unsafe(&baseline_text);
    let mut files: Vec<String> = existing_files(&[
        "/usr/local/lib/pvesail/fan-cache.sh",
        "/etc/systemd/system/pvesail-fan-cache.service",
        "/etc/systemd/system/pvesail-fan-cache.timer",
    ]);
    files.extend(existing_files(&[
        "/etc/modules-load.d/pvesail-it5571-ec-hwmon.conf",
        "/etc/modules-load.d/pvesail-fan-sensors.conf",
    ]));
    if unsafe_baseline {
        files.extend(existing_files(&[
            baseline_script,
            "/etc/systemd/system/pvesail-overview-baseline-cache.service",
            "/etc/systemd/system/pvesail-overview-baseline-cache.timer",
        ]));
    }
    let backup = if files.is_empty() {
        String::new()
    } else {
        backup_files("overview-unsafe-hardware-automation", &files)?
    };
    if unsafe_baseline {
        if Path::new("/etc/systemd/system/pvesail-overview-baseline-cache.timer").exists() {
            let _ = run_quiet("systemctl", &["disable", "--now", "pvesail-overview-baseline-cache.timer"]);
        }
        if Path::new("/etc/systemd/system/pvesail-overview-baseline-cache.service").exists() {
            let _ = run_quiet("systemctl", &["stop", "pvesail-overview-baseline-cache.service"]);
        }
    }
    if Path::new("/etc/systemd/system/pvesail-fan-cache.timer").exists() {
        let _ = run_quiet("systemctl", &["disable", "--now", "pvesail-fan-cache.timer"]);
    }
    if Path::new("/etc/systemd/system/pvesail-fan-cache.service").exists() {
        let _ = run_quiet("systemctl", &["stop", "pvesail-fan-cache.service"]);
    }
    for f in &files {
        if let Err(e) = fs::remove_file(f) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(e.to_string());
            }
        }
    }
    let _ = fs::remove_file("/run/pvesail-fans");
    let _ = fs::remove_file("/run/pvesail-fans.tmp");
    let _ = run_quiet("systemctl", &["daemon-reload"]);
    write_state_event("overview-unsafe-hardware-automation-disabled", &backup);
    Ok(backup)
}

pub fn repair_overview_if_stale() -> Result<(), String> {
    crate::util::require_root()?;
    crate::util::require_pve9()?;
    let files = crate::apt::repo_files();
    crate::apt::repair_malformed_deb822_sources(&files)
        .map_err(|e| format!("修复 Deb822 软件源失败：{}", e))?;
    crate::util::init_state()?;
    disable_legacy_overview_hardware_automation()
        .map_err(|e| format!("停用旧版概要硬件探测失败：{}", e))?;
    let st = read_overview_patch_state_full();
    let _ = repair_overview_config_permissions();
    if !st.installed {
        println!("概要增强未安装，跳过自动修复。");
        return Ok(());
    }
    if st.unknown {
        println!(
            "已保留未知定制或不完整的概要补丁，未迁移页面。请在 3 → 2 核对。"
        );
        if !st.reasons.is_empty() {
            println!("{}", st.reasons.join("；"));
        }
        return Ok(());
    }
    if st.current {
        println!("概要增强已是当前版本。");
        return Ok(());
    }
    println!("检测到旧版概要增强补丁：{}", st.reasons.join("；"));
    let backup = apply_overview_patch()?;
    let _ = repair_overview_config_permissions();
    let access = report_overview_access();
    write_state_event("overview-auto-repaired-stale", &format!("backup={}", backup));
    println!("旧版概要增强补丁已自动修复。备份：{}\n{}", backup, access);
    Ok(())
}

pub fn subscription_notice_state_from_texts(js: &str, index: &str, events: &str) -> Vec<String> {
    let mut issues: Vec<String> = Vec::new();
    let has_sub = js.contains("PVESAIL_BEGIN_SUBSCRIPTION_NOTICE");
    let has_repo = js.contains("PVESAIL_BEGIN_REPO_STATUS_NOTICE");
    let has_ui = index.contains("pvesail-ui-");
    let event_seen = events.contains("subscription-and-repo-notice-disabled");
    let has_prompt = js.contains("No valid subscription");
    if !has_sub && !has_repo && !has_ui && !event_seen && !has_prompt {
        return issues;
    }
    if has_sub && !subscription_notice_patch_has_return(js) {
        issues.push("登录订阅弹窗补丁缺失".to_string());
    } else if !has_sub && (event_seen || has_prompt) {
        issues.push("登录订阅弹窗补丁缺失".to_string());
    }
    if has_repo {
        // present
    } else if js.contains("Non production-ready repository enabled")
        || js.contains("enterprise repository is enabled, but there is no active subscription")
        || event_seen
    {
        issues.push("仓库黄色提示补丁缺失".to_string());
    }
    if !index.contains("pvesail-ui-v39") && (event_seen || has_sub || has_repo || has_ui) {
        issues.push("proxmoxlib.js 缓存后缀不是 pvesail-ui-v39".to_string());
    }
    issues
}

pub fn read_subscription_notice_state() -> Vec<String> {
    let js = fs::read_to_string(PROXMOXLIB_JS).unwrap_or_default();
    let index = fs::read_to_string(INDEX_TPL).unwrap_or_default();
    let events = fs::read_to_string("/var/lib/pvesail/events.log").unwrap_or_default();
    subscription_notice_state_from_texts(&js, &index, &events)
}

pub fn repair_subscription_notice_if_stale() -> Result<(), String> {
    crate::util::require_root()?;
    crate::util::require_pve9()?;
    let files = crate::apt::repo_files();
    crate::apt::repair_malformed_deb822_sources(&files)
        .map_err(|e| format!("修复 Deb822 软件源失败：{}", e))?;
    crate::util::init_state()?;
    let issues = read_subscription_notice_state();
    if issues.is_empty() {
        let js = fs::read_to_string(PROXMOXLIB_JS).unwrap_or_default();
        let index = fs::read_to_string(INDEX_TPL).unwrap_or_default();
        let events = fs::read_to_string("/var/lib/pvesail/events.log").unwrap_or_default();
        let has_any = js.contains("PVESAIL_BEGIN_SUBSCRIPTION_NOTICE")
            || js.contains("PVESAIL_BEGIN_REPO_STATUS_NOTICE")
            || index.contains("pvesail-ui-")
            || events.contains("subscription-and-repo-notice-disabled");
        if has_any {
            println!("去订阅补丁已是当前版本。");
        } else {
            println!("去订阅补丁未安装，跳过自动修复。");
        }
        return Ok(());
    }
    println!("检测到去订阅补丁失效：{}", issues.join("；"));
    let mut app = App::new();
    let backup = apply_subscription_notice_patch(&mut app)?.unwrap_or_default();
    write_state_event("subscription-notice-auto-repaired-stale", &format!("backup={}", backup));
    println!("去订阅补丁已自动修复。备份：{}\n", backup);
    Ok(())
}

pub fn subscription_notice_patch_has_return(text: &str) -> bool {
    let re = Regex::new(r"(?s)PVESAIL_BEGIN_SUBSCRIPTION_NOTICE.*?\breturn\s*;.*?PVESAIL_END_SUBSCRIPTION_NOTICE").unwrap();
    re.is_match(text)
}

pub fn ensure_proxmox_lib_cache_buster() -> Result<Option<String>, String> {
    let text = fs::read_to_string(INDEX_TPL).map_err(|e| e.to_string())?;
    let re = Regex::new(r#"/proxmoxlib\.js\?ver=\[% wtversion %\][^"']*"#).unwrap();
    let new_text = re
        .replace_all(&text, "/proxmoxlib.js?ver=[% wtversion %]-pvesail-ui-v39")
        .into_owned();
    let mut final_text = new_text;
    if !final_text.contains("/proxmoxlib.js?ver=[% wtversion %]-pvesail-ui-v39") {
        if final_text.contains("/proxmoxlib.js?ver=[% wtversion %]") {
            final_text = final_text.replace(
                "/proxmoxlib.js?ver=[% wtversion %]",
                "/proxmoxlib.js?ver=[% wtversion %]-pvesail-ui-v39",
            );
        } else {
            return Err("index.html.tpl 缺少 proxmoxlib.js 版本锚点".to_string());
        }
    }
    if final_text != text {
        let backup = backup_files("subscription-notice", &[INDEX_TPL.to_string()])?;
        fs::write(INDEX_TPL, final_text.as_bytes()).map_err(|e| e.to_string())?;
        return Ok(Some(backup));
    }
    Ok(None)
}

pub fn apply_subscription_notice_patch(_a: &mut App) -> Result<Option<String>, String> {
    check_ui_ownership()?;
    let files = vec![PROXMOXLIB_JS.to_string(), INDEX_TPL.to_string()];
    let snapshots = capture_file_snapshots(&files)?;
    let mut js = fs::read_to_string(PROXMOXLIB_JS).map_err(|e| e.to_string())?;
    let mut backup: Option<String> = None;
    let ensure_backup = |backup: &mut Option<String>| -> Result<(), String> {
        if backup.is_none() {
            *backup = Some(backup_files("subscription-notice", &[PROXMOXLIB_JS.to_string(), INDEX_TPL.to_string()])?);
        }
        Ok(())
    };

    let sub_begin = "PVESAIL_BEGIN_SUBSCRIPTION_NOTICE";
    if !js.contains(sub_begin) {
        if !js.contains("No valid subscription") {
            return Err("登录订阅弹窗补丁缺失".to_string());
        }
        ensure_backup(&mut backup)?;
        let re = Regex::new(r#"(?s)(\n[ \t]*)(Ext\.Msg\.show\(\{\s*title:\s*gettext\(['"]No valid subscription['"]\),)"#).unwrap();
        let new_js = re
            .replace_all(&js, "${1}// PVESAIL_BEGIN_SUBSCRIPTION_NOTICE${1}return;${1}// PVESAIL_END_SUBSCRIPTION_NOTICE${1}${2}")
            .into_owned();
        if new_js == js {
            return Err("登录订阅弹窗补丁缺失".to_string());
        }
        js = new_js;
    } else {
        let re = Regex::new(r"(?s)// PVESAIL_BEGIN_SUBSCRIPTION_NOTICE.*?// PVESAIL_END_SUBSCRIPTION_NOTICE").unwrap();
        let canon = "// PVESAIL_BEGIN_SUBSCRIPTION_NOTICE\n                        return;\n                        // PVESAIL_END_SUBSCRIPTION_NOTICE";
        let new_js = re.replace_all(&js, canon).into_owned();
        if new_js != js {
            ensure_backup(&mut backup)?;
            js = new_js;
        }
    }

    let repo_begin = "PVESAIL_BEGIN_REPO_STATUS_NOTICE";
    if !js.contains(repo_begin) {
        if !js.contains("Non production-ready repository enabled") {
            return Err("仓库黄色提示补丁缺失".to_string());
        }
        ensure_backup(&mut backup)?;
        let re = Regex::new(r#"(?s)(\} else if \(status === 'non-production'\) \{\s*)return \(\s*fmt\(getUpdates, 'check-circle good'\)\s*\+\s*' '\s*\+\s*fmt\(\s*gettext\('Non production-ready repository enabled!'\),\s*'exclamation-circle warning',\s*\)\s*\);"#).unwrap();
        let canon = "${1}// PVESAIL_BEGIN_REPO_STATUS_NOTICE\n                return fmt(`$${product} 更新`, 'check-circle good');\n                // PVESAIL_END_REPO_STATUS_NOTICE";
        let new_js = re.replace_all(&js, canon).into_owned();
        if new_js == js {
            return Err("仓库黄色提示补丁缺失".to_string());
        }
        js = new_js;
    } else {
        let re = Regex::new(r"(?s)// PVESAIL_BEGIN_REPO_STATUS_NOTICE.*?// PVESAIL_END_REPO_STATUS_NOTICE").unwrap();
        let canon = "// PVESAIL_BEGIN_REPO_STATUS_NOTICE\n                return fmt(`$${product} 更新`, 'check-circle good');\n                // PVESAIL_END_REPO_STATUS_NOTICE";
        let new_js = re.replace_all(&js, canon).into_owned();
        if new_js != js {
            ensure_backup(&mut backup)?;
            js = new_js;
        }
    }

    if let Some(index_backup) = ensure_proxmox_lib_cache_buster()? {
        if backup.is_none() {
            backup = Some(index_backup);
        }
    }
    if let Err(e) = write_file_atomic(PROXMOXLIB_JS, js.as_bytes(), 0o644) {
        let _ = restore_file_snapshots(&snapshots);
        return Err(e);
    }
    if let Err(e) = restart_pve_web_services(&["pveproxy"]) {
        let _ = restore_file_snapshots(&snapshots);
        return Err(e);
    }
    write_state_event(
        "subscription-and-repo-notice-disabled",
        backup.as_deref().unwrap_or("no-backup"),
    );
    Ok(backup)
}

pub fn restart_pve_web_services(services: &[&str]) -> Result<(), String> {
    if services.is_empty() {
        return Err("未指定需要重启的服务。".to_string());
    }
    if running_under_pve_web_shell() {
        let ts = now_stamp_with_nanos();
        let unit = format!("pvesail-restart-web-{}", ts);
        let mut args: Vec<String> = vec![
            "--unit".to_string(),
            unit.clone(),
            "--collect".to_string(),
            "--on-active=3s".to_string(),
            "/bin/systemctl".to_string(),
            "restart".to_string(),
        ];
        args.extend(services.iter().map(|s| s.to_string()));
        let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        if run_live("systemd-run", &arg_refs, &[]).is_ok() {
            println!(
                "检测到当前运行在 PVE Web Shell 中；已安排 3 秒后由 systemd 后台重启 {}。Web 页面可能会短暂断开，刷新或重新登录即可。",
                services.join(" ")
            );
            return Ok(());
        }
        let mut nohup_args: Vec<&str> = vec![
            "sh",
            "-c",
            "sleep 3; systemctl restart \"$@\" >/dev/null 2>&1 &",
            "_",
        ];
        nohup_args.extend(services.iter().copied());
        if run_live("nohup", &nohup_args, &[]).is_ok() {
            println!(
                "检测到当前运行在 PVE Web Shell 中；已安排 3 秒后后台重启 {}。Web 页面可能会短暂断开，刷新或重新登录即可。",
                services.join(" ")
            );
            return Ok(());
        }
        return Err(
            "检测到当前运行在 PVE Web Shell 中，但安排后台重启失败；建议改用 SSH 执行。"
                .to_string(),
        );
    }
    let mut args: Vec<&str> = vec!["restart"];
    args.extend(services.iter());
    run_live("systemctl", &args, &[]).map_err(|e| format!("重启 {} 失败，请用 systemctl status 查看原因。{}", services.join(" "), e))?;
    for svc in services {
        let st = command_output("systemctl", &["is-active", svc]);
        if st.trim() != "active" {
            return Err(format!("{} 重启后未确认运行，请核对服务状态", svc));
        }
    }
    println!(
        "已重启并验证 {}。Web 页面可能会短暂断开，刷新或重新登录即可。",
        services.join(" ")
    );
    Ok(())
}

fn overview_installed_in_events() -> bool {
    let text = fs::read_to_string("/var/lib/pvesail/events.log").unwrap_or_default();
    let mut installed = false;
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 2 {
            match parts[1] {
                "overview-installed" => installed = true,
                "overview-restored" => installed = false,
                _ => {}
            }
        }
    }
    installed
}

fn current_pve_manager_version() -> String {
    command_output("dpkg-query", &["-W", "-f=${Version}", "pve-manager"])
        .trim()
        .to_string()
}

pub fn running_under_pve_web_shell() -> bool {
    let mut cur_pid: u32 = std::process::id();
    for _ in 0..64 {
        if cur_pid <= 1 {
            break;
        }
        let cmdline = fs::read_to_string(format!("/proc/{}/cmdline", cur_pid)).unwrap_or_default();
        let replaced = cmdline.replace('\0', " ");
        if replaced.contains("termproxy") || replaced.contains("pvedaemon") {
            return true;
        }
        let stat = match fs::read_to_string(format!("/proc/{}/stat", cur_pid)) {
            Ok(s) => s,
            Err(_) => break,
        };
        let next_pid = stat
            .rfind(')')
            .and_then(|rp| stat[rp + 1..].split_whitespace().nth(1))
            .and_then(|ppid| ppid.parse::<u32>().ok())
            .unwrap_or(0);
        if next_pid == 0 || next_pid == cur_pid {
            break;
        }
        cur_pid = next_pid;
    }
    false
}

struct OverviewServices {
    snapshots: Vec<crate::state::FileSnapshot>,
    states: Vec<(String, bool, bool)>,
}

fn unit_state(unit: &str) -> Result<(bool, bool), String> {
    let enabled_raw = command_output("systemctl", &["is-enabled", unit]);
    let enabled = match enabled_raw.trim() {
        "enabled" | "enabled-runtime" => true,
        "disabled" | "static" | "masked" | "alias" | "indirect" | "generated" | "transient" | "not-found" => false,
        other => return Err(format!("无法安全判断 {} 启用状态：{}", unit, other)),
    };
    let active_raw = command_output("systemctl", &["is-active", unit]);
    let active = match active_raw.trim() {
        "active" | "activating" | "reloading" => true,
        "inactive" | "failed" | "deactivating" | "unknown" | "not-found" => false,
        other => return Err(format!("无法判断 {} 运行状态：{}", unit, other)),
    };
    Ok((enabled, active))
}

fn snapshot_overview_services() -> Result<OverviewServices, String> {
    let unit_files = [
        "/etc/systemd/system/pvesail-package-power.service",
        "/etc/systemd/system/pvesail-package-power.timer",
        "/etc/systemd/system/pvesail-overview-baseline-cache.service",
        "/etc/systemd/system/pvesail-overview-baseline-cache.timer",
        "/etc/systemd/system/pvesail-disk-smart-cache.service",
        "/etc/systemd/system/pvesail-disk-smart-cache.timer",
    ];
    let files: Vec<String> = unit_files.iter().map(|p| (*p).to_string()).collect();
    let snapshots = capture_file_snapshots(&files)?;
    let mut states = Vec::new();
    for f in unit_files {
        let base = Path::new(f).file_name().unwrap().to_string_lossy().into_owned();
        let (enabled, active) = unit_state(&base)?;
        states.push((base, enabled, active));
    }
    Ok(OverviewServices { snapshots, states })
}

impl OverviewServices {
    fn restore(&self) -> Result<(), String> {
        restore_file_snapshots(&self.snapshots)?;
        let _ = run_quiet("systemctl", &["daemon-reload"]);
        let mut errors = Vec::new();
        for (unit, enabled, active) in &self.states {
            if *enabled {
                if !run_quiet("systemctl", &["enable", "--now", unit]) {
                    errors.push(format!("enable {} failed", unit));
                }
            } else if !run_quiet("systemctl", &["disable", unit]) {
                errors.push(format!("disable {} failed", unit));
            }
            if *active {
                if !run_quiet("systemctl", &["start", unit]) {
                    errors.push(format!("start {} failed", unit));
                }
            } else {
                let _ = run_quiet("systemctl", &["stop", unit]);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }
}

fn check_ui_ownership() -> Result<(), String> {
    for path in [NODES_PM, PVEMANAGER_JS, INDEX_TPL, PROXMOXLIB_JS] {
        let text = fs::read_to_string(path).map_err(|e| format!("读取 {} 失败：{}", path, e))?;
        if text.contains("PVE_ASSIST_BEGIN_") || text.contains("-pveassist-") {
            return Err(format!("{} 仍有 PVE Assist 补丁，请先用原工具恢复界面后再使用 PVESail", path));
        }
    }
    Ok(())
}

pub fn apply_overview_patch() -> Result<String, String> {
    check_ui_ownership()?;
    let original_nodes = fs::read_to_string(NODES_PM).map_err(|_| "概要页面文件不完整".to_string())?;
    let original_js = fs::read_to_string(PVEMANAGER_JS).map_err(|_| "概要页面文件不完整".to_string())?;
    let original_index = fs::read_to_string(INDEX_TPL).map_err(|_| "概要页面文件不完整".to_string())?;
    let pre_state = overview_patch_state_from_texts(&original_nodes, &original_js, &original_index);
    if pre_state.unknown {
        return Err(format!(
            "保留未知定制或不完整的概要补丁，请在 3 → 2 核对：{}",
            pre_state.reasons.join("，")
        ));
    }
    if !manager_has_native_qemu_cpu_wizard(&original_js) {
        return Err("未找到原生 QEMU CPU 向导，已停止，请先核对原版 pve-manager 文件".to_string());
    }
    if pve_manager_has_broad_height_patch(&original_js) {
        return Err("检测到旧版全局高度修改，已停止，请先恢复同版本的原版前端文件".to_string());
    }
    let new_nodes = patch_nodes_text(&original_nodes).map_err(|e| format!("概要预检失败：{}", e))?;
    let new_js = patch_pve_manager_js_text(&original_js).map_err(|e| format!("概要预检失败：{}", e))?;
    let new_index = patch_index_text(&original_index).map_err(|e| format!("概要预检失败：{}", e))?;
    let post_state = overview_patch_state_from_texts(&new_nodes, &new_js, &new_index);
    if !post_state.current {
        return Err(format!("概要预检失败：{}", post_state.reasons.join("，")));
    }

    let files = vec![
        NODES_PM.to_string(),
        PVEMANAGER_JS.to_string(),
        INDEX_TPL.to_string(),
        OVERVIEW_CONF.to_string(),
    ];
    let snapshots = capture_file_snapshots(&files)?;
    let services = snapshot_overview_services()?;

    let backup_dir = Path::new("/var/lib/pvesail/backups")
        .join(format!("{}-overview-{}", now_stamp_with_nanos(), std::process::id()));
    fs::create_dir_all(&backup_dir).map_err(|e| e.to_string())?;
    for (path, data) in [
        (NODES_PM, &original_nodes),
        (PVEMANAGER_JS, &original_js),
        (INDEX_TPL, &original_index),
    ] {
        let base = Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
        let dest = backup_dir.join(&base);
        write_file_atomic(&dest.to_string_lossy(), data.as_bytes(), 0o644)?;
        let readback = fs::read(&dest).map_err(|e| e.to_string())?;
        if readback != data.as_bytes() {
            return Err(format!("概要备份校验失败 {}", dest.to_string_lossy()));
        }
    }
    let manifest = serde_json::json!({
        "Version": 1,
        "Reason": "units-and-config",
        "Snapshots": snapshots,
    });
    let mut mdata = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    mdata.push(b'\n');
    write_file_atomic(&backup_dir.join("snapshot.json").to_string_lossy(), &mdata, 0o644)?;
    let pve_ver = current_pve_manager_version();
    if !pve_ver.is_empty() && !pve_ver.contains("no packages found") {
        let _ = write_file_atomic(
            &backup_dir.join("pve-manager.version").to_string_lossy(),
            format!("{}\n", pve_ver).as_bytes(),
            0o644,
        );
    }

    let mut unit_state_text = String::new();
    for (unit, enabled, active) in &services.states {
        unit_state_text.push_str(&format!("{} enabled={} active={}\n", unit, enabled, active));
    }
    write_file_atomic(&backup_dir.join("unit-state.txt").to_string_lossy(), unit_state_text.as_bytes(), 0o644)?;
    let _ = repair_overview_config_permissions();
    let res = (|| -> Result<(), String> {
        install_overview_deps()?;
        install_overview_caches()?;
        let cur_nodes = fs::read_to_string(NODES_PM).map_err(|e| e.to_string())?;
        if cur_nodes != original_nodes {
            return Err("预检后文件已变化，停止替换 Nodes.pm".to_string());
        }
        let cur_js = fs::read_to_string(PVEMANAGER_JS).map_err(|e| e.to_string())?;
        if cur_js != original_js {
            return Err("预检后文件已变化，停止替换 pvemanagerlib.js".to_string());
        }
        let cur_index = fs::read_to_string(INDEX_TPL).map_err(|e| e.to_string())?;
        if cur_index != original_index {
            return Err("预检后文件已变化，停止替换 index.html.tpl".to_string());
        }
        write_file_atomic(NODES_PM, new_nodes.as_bytes(), 0o644)?;
        write_file_atomic(PVEMANAGER_JS, new_js.as_bytes(), 0o644)?;
        write_file_atomic(INDEX_TPL, new_index.as_bytes(), 0o644)?;
        let out = crate::util::run_with_timeout("perl", &["-c", NODES_PM], 5000);
        match out {
            Ok((true, _)) => {}
            Ok((false, text)) => return Err(format!("概要预检失败：{}", text)),
            Err(e) => return Err(format!("概要预检失败：{}", e)),
        }
        let state = read_overview_patch_state_full();
        if !state.current {
            return Err(format!("写入后概要校验失败：{}", state.reasons.join("，")));
        }
        restart_pve_web_services(&["pveproxy", "pvedaemon"])?;
        Ok(())
    })();
    if let Err(e) = res {
        let rollback_files = restore_file_snapshots(&snapshots);
        let rollback_services = services.restore();
        if rollback_files.is_err() || rollback_services.is_err() {
            let detail = rollback_files.err().or_else(|| rollback_services.err()).unwrap_or_default();
            return Err(format!(
                "{}，概要回滚未完成：{}，备份 {}",
                e,
                detail,
                backup_dir.to_string_lossy()
            ));
        }
        let _ = restart_pve_web_services(&["pveproxy", "pvedaemon"]);
        return Err(format!(
            "{}，已回滚概要更改及缓存服务，备份 {}",
            e,
            backup_dir.to_string_lossy()
        ));
    }
    write_state_event("overview-installed", &format!("backup={}", backup_dir.to_string_lossy()));
    Ok(backup_dir.to_string_lossy().into_owned())
}

fn stock_backup_dirs(required: &[&str], marker_words: &[&str]) -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    if let Ok(rd) = fs::read_dir("/var/lib/pvesail/backups") {
        for e in rd.flatten() {
            if !e.path().is_dir() {
                continue;
            }
            let mut ok = true;
            for f in required {
                let data = match fs::read_to_string(e.path().join(f)) {
                    Ok(d) => d,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                };
                if marker_words.iter().any(|w| data.contains(w)) {
                    ok = false;
                    break;
                }
            }
            if ok {
                dirs.push(e.path().to_string_lossy().into_owned());
            }
        }
    }
    dirs.sort();
    dirs
}

pub fn restore_latest_overview(a: &mut App) -> Result<(), String> {
    let mut dirs = stock_backup_dirs(
        &["Nodes.pm", "pvemanagerlib.js", "index.html.tpl"],
        &["PVESAIL_BEGIN_OVERVIEW", "PVESAIL_BEGIN_JS_STATUS", "-pvesail-v"],
    );
    let dir = dirs.pop().ok_or_else(|| {
        "没有找到不含 PVESail marker 的原版 overview 备份；可通过重新安装 pve-manager 恢复原版页面".to_string()
    })?;
    let cur_ver = current_pve_manager_version();
    if let Ok(saved_ver) = fs::read_to_string(Path::new(&dir).join("pve-manager.version")) {
        let saved_ver = saved_ver.trim();
        if !saved_ver.is_empty() && !cur_ver.is_empty() && saved_ver != cur_ver {
            return Err(format!(
                "备份 {} 对应的 pve-manager 版本为 {}，与当前版本 {} 不一致，拒绝跨版本覆盖；请执行 apt install --reinstall pve-manager 恢复原版页面",
                dir, saved_ver, cur_ver
            ));
        }
    }
    if !a.confirm(&format!("将恢复原版概要信息备份：{}。继续？", dir)) {
        return Ok(());
    }
    let mut restored = 0;
    for (base, target) in [
        ("Nodes.pm", NODES_PM),
        ("pvemanagerlib.js", PVEMANAGER_JS),
        ("index.html.tpl", INDEX_TPL),
    ] {
        let src = Path::new(&dir).join(base);
        if let Ok(data) = fs::read(&src) {
            write_file_atomic(target, &data, 0o644)?;
            restored += 1;
        }
    }
    if restored == 0 {
        return Err("备份不含可恢复的概要文件".to_string());
    }
    // Disable and remove all PVESail overview cache units and helper scripts.
    for (unit, unit_file, header, legacy_marker) in [
        ("pvesail-package-power.timer", "/etc/systemd/system/pvesail-package-power.timer", "# Managed by PVESail: bounded package power cache\n", "Description=Refresh PVESail CPU power sample"),
        ("pvesail-package-power.service", "/etc/systemd/system/pvesail-package-power.service", "# Managed by PVESail: bounded package power cache\n", "Description=PVESail CPU package power sample"),
        ("pvesail-overview-baseline-cache.timer", "/etc/systemd/system/pvesail-overview-baseline-cache.timer", "# Managed by PVESail:", "Description=Refresh PVESail overview baseline max cache"),
        ("pvesail-overview-baseline-cache.service", "/etc/systemd/system/pvesail-overview-baseline-cache.service", "# Managed by PVESail:", "Description=PVESail overview baseline max cache"),
        ("pvesail-disk-smart-cache.timer", "/etc/systemd/system/pvesail-disk-smart-cache.timer", "# Managed by PVESail:", "Description=Refresh PVESail disk SMART cache"),
        ("pvesail-disk-smart-cache.service", "/etc/systemd/system/pvesail-disk-smart-cache.service", "# Managed by PVESail:", "Description=PVESail disk SMART cache"),
    ] {
        let _ = run_quiet("systemctl", &["disable", "--now", unit]);
        let _ = run_quiet("systemctl", &["stop", unit]);
        if let Ok(text) = fs::read_to_string(unit_file) {
            if text.starts_with(header) || text.contains(legacy_marker) {
                let _ = fs::remove_file(unit_file);
            }
        }
    }
    for helper in [
        "/usr/local/lib/pvesail/overview-baseline-cache.sh",
        "/usr/local/lib/pvesail/disk-smart-cache.sh",
    ] {
        if Path::new(helper).is_file() {
            let _ = fs::remove_file(helper);
        }
    }
    let _ = run_quiet("systemctl", &["daemon-reload"]);
    restart_pve_web_services(&["pveproxy", "pvedaemon"])?;
    write_state_event("overview-restored", &format!("backup={}", dir));
    a.message(&format!("原版概要信息已恢复。备份：{}", dir));
    Ok(())
}

pub fn restore_latest_subscription(a: &mut App) -> Result<(), String> {
    let mut dirs: Vec<String> = Vec::new();
    if let Ok(rd) = fs::read_dir("/var/lib/pvesail/backups") {
        for e in rd.flatten() {
            if !e.path().is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.contains("subscription-notice") {
                continue;
            }
            let has_any = e.path().join("proxmoxlib.js").is_file()
                || e.path().join("index.html.tpl").is_file();
            if has_any {
                dirs.push(e.path().to_string_lossy().into_owned());
            }
        }
    }
    dirs.sort();
    let dir = dirs.pop().ok_or_else(|| "没有找到订阅提示备份".to_string())?;
    if !a.confirm(&format!("将恢复订阅提示备份：{}。继续？", dir)) {
        return Ok(());
    }
    let targets = [
        ("proxmoxlib.js", PROXMOXLIB_JS),
        ("index.html.tpl", INDEX_TPL),
    ];
    let snapshots = capture_file_snapshots(
        &targets.iter().map(|(_, p)| (*p).to_string()).collect::<Vec<_>>(),
    )?;
    let mut restored = 0;
    for (base, target) in targets {
        let src = Path::new(&dir).join(base);
        if let Ok(data) = fs::read(&src) {
            if let Err(e) = write_file_atomic(target, &data, 0o644) {
                let _ = restore_file_snapshots(&snapshots);
                return Err(e);
            }
            restored += 1;
        }
    }
    if restored == 0 {
        return Err("订阅提示备份中没有可恢复文件".to_string());
    }
    if let Err(e) = restart_pve_web_services(&["pveproxy"]) {
        let _ = restore_file_snapshots(&snapshots);
        return Err(e);
    }
    write_state_event("subscription-notice-restored", &format!("backup={}", dir));
    a.message(&format!("订阅提示备份已恢复。备份：{}", dir));
    Ok(())
}

impl App {
    pub fn theme_disable_notice(&mut self) -> Result<(), String> {
        if !self.confirm("将修改 Proxmox 前端 JS 以处理订阅弹窗和概要页仓库黄色提示，并刷新 proxmoxlib.js 缓存版本，然后重启 pveproxy。继续？") {
            return Err(ERR_CANCELLED.to_string());
        }
        match apply_subscription_notice_patch(self)? {
            Some(backup) => self.message(&format!("订阅及仓库黄色提示已处理。备份：{}", backup)),
            None => self.message("订阅及仓库提示补丁已经安装。若浏览器仍显示旧内容，请强制刷新页面或退出重新登录。"),
        }
        Ok(())
    }

    pub fn overview_menu(&mut self) -> Result<(), String> {
        loop {
            self.header("PVE 概要增强", "CPU、传感器、风扇、UPS、磁盘与布局");
            self.item("1", "安装/修复 PVE9 概要增强", "写入后端和前端补丁");
            self.item("2", "查看概要增强状态和依赖", "补丁、配置、依赖、备份状态");
            self.item("3", "查看风扇传感器安全状态", "只读取标准 hwmon/IPMI，不探测 EC 或加载驱动");
            self.item("4", "停用旧版自动传感器扩展", "停止旧 timer 并备份式移除工具拥有的模块自启配置");
            self.item("5", "配置 APC USB UPS 监控", "安装并配置 apcupsd，让概要页显示电量、负载和剩余时间");
            self.item("6", "从原版备份恢复概要信息", "恢复未带 PVESail marker 的原版文件");
            self.item("7", "配置概要显示字段和布局", "开关 CPU、温度、风扇、UPS、磁盘字段并设置对齐方式");
            self.item("8", "远程 NUT UPS", "选择设备、测试连接或恢复本地自动检测");
            self.item("0", "返回", "回到主菜单");
            let choice = self.prompt("请选择");
            match choice.trim() {
                "" | "0" => return Ok(()),
                "1" => {
                    if let Err(e) = self.overview_apply() {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "2" => {
                    let text = overview_status();
                    self.show_text("概要增强状态", &text);
                }
                "3" => {
                    let text = overview_fan_safety_status();
                    self.show_text("风扇传感器安全状态", &text);
                }
                "4" => {
                    if self.confirm("将停止旧版原始 EC/风扇缓存 timer，并备份式移除 PVESail 写入的传感器模块自启配置。\n\n不会在线卸载内核模块，也不会删除 DKMS。继续？") {
                        match disable_legacy_overview_hardware_automation() {
                            Ok(_) => self.message("旧版自动传感器扩展已安全停用。已加载模块不会在线卸载；如状态页仍显示旧模块，安排受控重启后再核对。"),
                            Err(e) => self.message(&format!("错误：{}", e)),
                        }
                    }
                }
                "5" => {
                    if let Err(e) = self.configure_apcupsd() {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "6" => {
                    if let Err(e) = restore_latest_overview(self) {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "7" => {
                    if let Err(e) = self.overview_config_menu() {
                        self.message(&format!("错误：{}", e));
                    }
                }
                "8" => {
                    if let Err(e) = self.remote_nut_menu() {
                        self.message(&format!("错误：{}", e));
                    }
                }
                other => self.message(&format!("未知选项：{}", other)),
            }
        }
    }

    pub fn overview_apply(&mut self) -> Result<(), String> {
        if !self.confirm("将修改 PVE9 概要页三个文件并重启 pveproxy/pvedaemon。\n\n如果你正在 PVE Web Shell 里运行，工具会延迟到后台重启 Web 服务，避免当前 Shell 任务被立即中断。继续？") {
            return Err(ERR_CANCELLED.to_string());
        }
        let backup = apply_overview_patch()?;
        let access = report_overview_access();
        self.message(&format!("概要增强已安装。备份：{}\n\n{}", backup, access));
        Ok(())
    }

    pub fn overview_config_menu(&mut self) -> Result<(), String> {
        let current = read_trim(OVERVIEW_CONF);
        let shown = if current.is_empty() {
            "<使用全部字段、右对齐默认值>".to_string()
        } else {
            current
        };
        self.show_text("当前概要显示配置", &shown);
        self.header("概要字段与布局", "配置写入 /var/lib/pvesail/overview.conf");
        for (i, (key, label)) in OVERVIEW_FIELDS.iter().enumerate() {
            self.item(&(i + 1).to_string(), label, "输入编号表示显示该字段");
            let _ = key;
        }
        self.item("0", "返回", "不修改");
        let input = self.prompt("输入要显示的字段编号，逗号或空格分隔；输入 all 显示全部");
        let input = input.trim();
        if input.is_empty() || input == "0" {
            return Ok(());
        }
        let selected_set: std::collections::HashSet<String> = if input.eq_ignore_ascii_case("all") {
            OVERVIEW_FIELDS.iter().map(|(k, _)| k.to_string()).collect()
        } else {
            let mut set = std::collections::HashSet::new();
            for tok in input.split(|c: char| c == ',' || c == ' ' || c == '\t' || c == '，') {
                let tok = tok.trim();
                if tok.is_empty() {
                    continue;
                }
                match tok.parse::<usize>() {
                    Ok(n) if n >= 1 && n <= OVERVIEW_FIELDS.len() => {
                        set.insert(OVERVIEW_FIELDS[n - 1].0.to_string());
                    }
                    _ => return Err(format!("无效字段编号：{}", tok)),
                }
            }
            set
        };
        let layout = self.prompt("布局：left/right/center/tile，直接回车使用 right");
        let layout = layout.trim().to_lowercase();
        let layout = if layout.is_empty() { "right".to_string() } else { layout };
        let selected: Vec<(String, bool)> = OVERVIEW_FIELDS
            .iter()
            .map(|(k, _)| (k.to_string(), selected_set.contains(*k)))
            .collect();
        let text = overview_config_text(&selected, &layout)?;
        if Path::new(OVERVIEW_CONF).exists() {
            backup_files("overview-config", &[OVERVIEW_CONF.to_string()])?;
        }
        save_overview_config_at(OVERVIEW_CONF, &text)?;
        write_state_event("overview-config-updated", &layout);
        let _ = verify_overview_access(OVERVIEW_CONF);
        self.message("概要字段与布局已更新；刷新概要页即可生效。");
        Ok(())
    }

    pub fn configure_apcupsd(&mut self) -> Result<(), String> {
        let nut_target = crate::nut::saved_nut("/var/lib/pvesail/nut-target").unwrap_or_default();
        if !nut_target.trim().is_empty() {
            return Err("当前已选择远程 UPS，请先在 3 → 8 恢复本地自动检测".to_string());
        }
        let status = apcupsd_status();
        if status.to_uppercase().contains("COMMLOST") {
            return Err("APC 通信中断，请核对连接和 apcupsd 服务。本次不切换 UPS 或改写配置".to_string());
        }
        if apcupsd_usable_status(&status) {
            self.message(&format!(
                "已读到 APC 状态。若概要仍为空，请使用 3 → 2 诊断。\n\n{}",
                summarize_ups_status(&status)
            ));
            return Ok(());
        }
        let nut_status = nut_ups_status();
        if !nut_status.trim().is_empty() {
            self.message(&format!(
                "检测到 NUT 已能读取 UPS，概要页会直接使用 NUT 数据；本次不覆盖现有 NUT 配置。\n\n{}",
                summarize_ups_status(&nut_status)
            ));
            return Ok(());
        }
        let model = detect_usb_ups_model();
        if model.is_empty() {
            return Err("未通过 lsusb 检测到 UPS USB 设备；请先确认 UPS 已用 USB 连接到 PVE 主机".to_string());
        }
        if !self.confirm(&format!(
            "检测到 UPS USB 设备：\n{}\n\n将安装 apcupsd，并写入 APC USB 默认配置：UPSCABLE usb、UPSTYPE usb、DEVICE 留空。\n现有 apcupsd 配置文件会先备份。继续？",
            model
        )) {
            return Err(ERR_CANCELLED.to_string());
        }
        let files = existing_files(&["/etc/apcupsd/apcupsd.conf", "/etc/default/apcupsd"]);
        let backup = if files.is_empty() {
            "no-existing-config".to_string()
        } else {
            backup_files("apcupsd", &files)?
        };
        run_live("apt-get", &["update"], &[])?;
        run_live(
            "apt-get",
            &["install", "-y", "apcupsd", "usbutils"],
            &[("DEBIAN_FRONTEND", "noninteractive")],
        )?;
        let existing_conf = fs::read_to_string("/etc/apcupsd/apcupsd.conf").unwrap_or_default();
        if let Some(parent) = Path::new("/etc/apcupsd/apcupsd.conf").parent() {
            let _ = fs::create_dir_all(parent);
        }
        write_file_atomic(
            "/etc/apcupsd/apcupsd.conf",
            apcupsd_usb_config_text(&existing_conf).as_bytes(),
            0o644,
        )?;
        let existing_default = fs::read_to_string("/etc/default/apcupsd").unwrap_or_default();
        write_file_atomic(
            "/etc/default/apcupsd",
            set_shell_var(&existing_default, "ISCONFIGURED", "yes").as_bytes(),
            0o644,
        )?;
        run_live("systemctl", &["enable", "--now", "apcupsd"], &[])?;
        run_live("systemctl", &["restart", "apcupsd"], &[])?;
        std::thread::sleep(std::time::Duration::from_secs(2));
        let status = apcupsd_status();
        if !apcupsd_usable_status(&status) {
            return Err(format!(
                "apcupsd 已安装并写入配置，但暂未读到有效 UPS 状态。备份：{}\n\n{}",
                backup,
                status.trim()
            ));
        }
        write_state_event("overview-apcupsd-configured", &backup);
        self.message(&format!(
            "APC USB UPS 监控已配置。\n备份：{}\n\n{}",
            backup,
            summarize_ups_status(&status)
        ));
        Ok(())
    }
}

pub fn print_overview_package_power() -> Result<(), String> {
    crate::power::print_overview_package_power()
}

pub fn theme_disable_notice(a: &mut App) -> Result<(), String> {
    a.theme_disable_notice()
}

pub fn overview_menu(a: &mut App) -> Result<(), String> {
    a.overview_menu()
}

pub fn overview_apply(a: &mut App) -> Result<(), String> {
    a.overview_apply()
}
