//! Persistent state structures shared across modules.

use std::collections::HashMap;
use std::fs;

use serde::{Deserialize, Serialize};

use crate::util::{now_rfc3339, write_file_atomic};

pub const PASSTHROUGH_STATE_PATH: &str = "/var/lib/pvesail/passthrough-state.json";
pub const CPU_SETTINGS_PATH: &str = "/var/lib/pvesail/cpu-settings.json";

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct ManagedVmArgs {
    #[serde(default)]
    pub segment: String,
    #[serde(default)]
    pub image_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub previous_segment: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub previous_image_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pending_action: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct PassthroughVmChange {
    #[serde(default)]
    pub vmid: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub before: HashMap<String, String>,
    #[serde(default)]
    pub after: HashMap<String, String>,
    #[serde(default)]
    pub backup: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct WholeGpuConfig {
    #[serde(default)]
    pub bdf: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub boot_id: String,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct PassthroughState {
    #[serde(default)]
    pub version: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stage: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pf: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub platform: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub vf_count: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_kernel: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dkms_version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owned_files: Vec<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub synology: HashMap<String, ManagedVmArgs>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vm_changes: Vec<PassthroughVmChange>,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole_gpu: Option<WholeGpuConfig>,
}

fn is_zero(v: &i32) -> bool {
    *v == 0
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct CpuStartupSettings {
    #[serde(default)]
    pub version: i32,
    #[serde(default)]
    pub governor: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub epp: String,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct FileSnapshot {
    #[serde(rename = "Path", default)]
    pub path: String,
    #[serde(rename = "LinkTarget", default, skip_serializing_if = "String::is_empty")]
    pub link_target: String,
    #[serde(rename = "ResolvedPath", default, skip_serializing_if = "String::is_empty")]
    pub resolved_path: String,
    #[serde(rename = "Exists", default)]
    pub exists: bool,
    #[serde(rename = "Mode", default)]
    pub mode: u32,
    /// Go marshals []byte as a base64 string; store as base64 text.
    #[serde(rename = "Data", default, skip_serializing_if = "String::is_empty")]
    pub data: String,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct BootSnapshotManifest {
    #[serde(rename = "Version", default)]
    pub version: i32,
    #[serde(rename = "Reason", default)]
    pub reason: String,
    #[serde(rename = "Snapshots", default)]
    pub snapshots: Vec<FileSnapshot>,
}

pub fn load_passthrough_state(path: &str) -> Result<PassthroughState, String> {
    let data = match fs::read(path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut st = PassthroughState::default();
            st.version = 1;
            st.synology = HashMap::new();
            return Ok(st);
        }
        Err(e) => return Err(e.to_string()),
    };
    let mut st: PassthroughState =
        serde_json::from_slice(&data).map_err(|e| format!("解析直通状态失败：{}", e))?;
    if st.version != 1 {
        return Err(format!("不支持的直通状态版本：{}", st.version));
    }
    if st.synology.is_empty() {
        st.synology = HashMap::new();
    }
    Ok(st)
}

pub fn save_passthrough_state(path: &str, st: &mut PassthroughState) -> Result<(), String> {
    st.updated_at = now_rfc3339();
    let mut data = serde_json::to_vec_pretty(st).map_err(|e| e.to_string())?;
    data.push(b'\n');
    write_file_atomic(path, &data, 0o644)
}

pub fn load_cpu_startup_settings(path: &str) -> Result<Option<CpuStartupSettings>, String> {
    let data = match fs::read(path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let s: CpuStartupSettings = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    Ok(Some(s))
}

#[allow(dead_code)]
pub fn save_cpu_startup_settings(path: &str, s: &CpuStartupSettings) -> Result<(), String> {
    let mut data = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    data.push(b'\n');
    write_file_atomic(path, &data, 0o644)
}
