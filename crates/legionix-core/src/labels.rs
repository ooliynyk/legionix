//! Human-readable titles, descriptions and units for firmware tunables, in the
//! languages legionix ships. The kernel exposes terse names (`ppt_pl1_spl`);
//! these give the UI meaningful labels.

use crate::i18n::Lang;

pub struct Label {
    pub title_en: &'static str,
    pub title_uk: &'static str,
    pub desc_en: &'static str,
    pub desc_uk: &'static str,
    pub unit: &'static str,
}

impl Label {
    pub fn title(&self, lang: Lang) -> &'static str {
        match lang {
            Lang::Uk => self.title_uk,
            Lang::En => self.title_en,
        }
    }
    pub fn desc(&self, lang: Lang) -> &'static str {
        match lang {
            Lang::Uk => self.desc_uk,
            Lang::En => self.desc_en,
        }
    }
}

/// Look up presentation metadata for a firmware attribute name.
pub fn label(attr: &str) -> Option<&'static Label> {
    LABELS.iter().find(|(k, _)| *k == attr).map(|(_, l)| l)
}

#[rustfmt::skip]
const LABELS: &[(&str, Label)] = &[
    ("cpu_temp", Label {
        title_en: "CPU temperature limit",
        title_uk: "Обмеження температури ЦП",
        desc_en: "The maximum temperature the CPU may reach before frequency and power are reduced.",
        desc_uk: "Максимальна температура, до якої може нагрітись ЦП, перш ніж знизяться частота й потужність.",
        unit: "°C",
    }),
    ("gpu_temp", Label {
        title_en: "GPU temperature limit",
        title_uk: "Обмеження температури ГП",
        desc_en: "The maximum temperature the GPU may reach before frequency and power are reduced.",
        desc_uk: "Максимальна температура, до якої може нагрітись ГП, перш ніж знизяться частота й потужність.",
        unit: "°C",
    }),
    ("ppt_pl1_spl", Label {
        title_en: "CPU sustained power limit (PL1)",
        title_uk: "Тривале обмеження потужності ЦП (PL1)",
        desc_en: "The long-term power the CPU may sustain continuously.",
        desc_uk: "Довгострокова потужність, яку ЦП може підтримувати постійно.",
        unit: "W",
    }),
    ("ppt_pl2_sppt", Label {
        title_en: "CPU short-term power limit (PL2)",
        title_uk: "Короткочасне обмеження потужності ЦП (PL2)",
        desc_en: "The power the CPU may draw during shorter bursts of load.",
        desc_uk: "Потужність, яку ЦП може споживати під час коротких сплесків навантаження.",
        unit: "W",
    }),
    ("ppt_pl3_fppt", Label {
        title_en: "CPU peak power limit (PL3)",
        title_uk: "Пікове обмеження потужності ЦП (PL3)",
        desc_en: "The maximum power the CPU may draw in brief peaks.",
        desc_uk: "Максимальна потужність, яку ЦП може споживати в короткі піки.",
        unit: "W",
    }),
    ("ppt_cpu_cl", Label {
        title_en: "CPU cross-loading power limit",
        title_uk: "Обмеження потужності ЦП при перехресному навантаженні",
        desc_en: "The maximum power the CPU may reach when both CPU and GPU are fully loaded.",
        desc_uk: "Максимальна потужність ЦП, коли ЦП і ГП навантажені одночасно.",
        unit: "W",
    }),
    ("gpu_nv_ctgp", Label {
        title_en: "GPU configurable TGP (cTGP)",
        title_uk: "TGP, що налаштовується (ГП)",
        desc_en: "Extra power the GPU may use on top of its base power budget.",
        desc_uk: "Додаткова потужність, яку ГП може використати понад базовий бюджет.",
        unit: "W",
    }),
    ("gpu_nv_ppab", Label {
        title_en: "GPU dynamic boost",
        title_uk: "Динамічне прискорення ГП",
        desc_en: "Extra power dynamically allocated to the GPU depending on CPU usage.",
        desc_uk: "Додаткова потужність, що динамічно виділяється ГП залежно від навантаження ЦП.",
        unit: "W",
    }),
    ("gpu_nv_ac_offset", Label {
        title_en: "GPU total power target on AC",
        title_uk: "Цільова сумарна потужність ГП від мережі",
        desc_en: "The point at which the CPU triggers dynamic power adjustment for the GPU.",
        desc_uk: "Точка, з якої ЦП запускає динамічне регулювання потужності ГП.",
        unit: "W",
    }),
];
