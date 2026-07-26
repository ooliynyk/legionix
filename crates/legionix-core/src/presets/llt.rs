//! Import of Lenovo Legion Toolkit (Windows) settings backups.
//!
//! Reads `godmode.json` — LLT's custom-mode presets — and converts each preset
//! into a legionix [`Preset`], mapping LLT slider names onto the firmware
//! attributes exposed by `lenovo-wmi-other`. Fields our WMI interface does not
//! expose (PBO, curve optimizer) are skipped; the fan table is kept for
//! reference but never applied.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::{Error, Result};
use crate::presets::preset::Preset;

/// LLT slider name -> lenovo-wmi-other firmware attribute.
const FIELD_MAP: &[(&str, &str)] = &[
    ("CPULongTermPowerLimit", "ppt_pl1_spl"),
    ("CPUShortTermPowerLimit", "ppt_pl2_sppt"),
    ("CPUPeakPowerLimit", "ppt_pl3_fppt"),
    ("CPUCrossLoadingPowerLimit", "ppt_cpu_cl"),
    ("CPUTemperatureLimit", "cpu_temp"),
    ("GPUTemperatureLimit", "gpu_temp"),
    ("GPUConfigurableTGP", "gpu_nv_ctgp"),
    ("GPUPowerBoost", "gpu_nv_ppab"),
    (
        "GPUTotalProcessingPowerTargetOnAcOffsetFromBaseline",
        "gpu_nv_ac_offset",
    ),
];

#[derive(Debug)]
pub struct LltImport {
    pub presets: Vec<Preset>,
    /// Name of the preset that was active in LLT, if resolvable.
    pub active: Option<String>,
}

/// Import presets from an LLT backup directory (expects `godmode.json` inside)
/// or from a direct path to `godmode.json`.
pub fn import(path: &Path) -> Result<LltImport> {
    let file = if path.is_dir() {
        path.join("godmode.json")
    } else {
        path.to_path_buf()
    };
    let raw = std::fs::read_to_string(&file).map_err(|source| Error::Read {
        path: file.clone(),
        source,
    })?;
    let root: serde_json::Value = serde_json::from_str(&raw).map_err(|e| Error::Parse {
        path: file.clone(),
        value: e.to_string(),
    })?;

    let active_id = root.get("ActivePresetId").and_then(|v| v.as_str());
    let presets_obj = root
        .get("Presets")
        .and_then(|v| v.as_object())
        .ok_or_else(|| Error::Parse {
            path: file.clone(),
            value: "missing Presets object".into(),
        })?;

    let mut presets = Vec::new();
    let mut active = None;
    for (id, body) in presets_obj {
        let name = body
            .get("Name")
            .and_then(|v| v.as_str())
            .unwrap_or(id)
            .to_string();
        if active_id == Some(id.as_str()) {
            active = Some(name.clone());
        }

        let mut attrs = BTreeMap::new();
        for (llt_field, attr) in FIELD_MAP {
            if let Some(value) = body
                .get(*llt_field)
                .and_then(|v| v.get("Value"))
                .and_then(|v| v.as_i64())
            {
                attrs.insert(attr.to_string(), value);
            }
        }

        let fan_table = body.get("FanTable").and_then(|t| {
            (0..10)
                .map(|i| {
                    t.get(format!("FSS{i}"))
                        .and_then(|v| v.as_u64())
                        .map(|v| v as u8)
                })
                .collect::<Option<Vec<u8>>>()
        });
        let fan_full_speed = body.get("FanFullSpeed").and_then(|v| v.as_bool());

        presets.push(Preset {
            name,
            attrs,
            fan_table,
            fan_full_speed,
            tray_color: None,
        });
    }

    presets.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(LltImport { presets, active })
}
