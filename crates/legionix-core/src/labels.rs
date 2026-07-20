//! Human-readable titles, descriptions and units for firmware tunables.
//! Titles and descriptions come from the YAML locale bundles; units are ASCII
//! and shared across languages.

use crate::i18n::Lang;
use crate::t;

pub struct Label {
    pub title: String,
    pub desc: String,
    pub unit: &'static str,
}

pub fn label(attr: &str, lang: Lang) -> Option<Label> {
    let unit = unit_for(attr)?;
    let locale = lang.code();
    Some(Label {
        title: t!(format!("attr.{attr}.title"), locale = locale).into_owned(),
        desc: t!(format!("attr.{attr}.desc"), locale = locale).into_owned(),
        unit,
    })
}

fn unit_for(attr: &str) -> Option<&'static str> {
    match attr {
        "cpu_temp" | "gpu_temp" => Some("°C"),
        "ppt_pl1_spl" | "ppt_pl2_sppt" | "ppt_pl3_fppt" | "ppt_cpu_cl" | "gpu_nv_ctgp"
        | "gpu_nv_ppab" | "gpu_nv_ac_offset" => Some("W"),
        _ => None,
    }
}
