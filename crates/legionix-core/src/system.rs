//! Detailed system information for the About/System page.

use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct InfoItem {
    pub key_en: String,
    pub key_uk: String,
    pub value: String,
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn dmi(field: &str) -> Option<String> {
    read(&format!("/sys/class/dmi/id/{field}"))
}

fn cpu_model() -> Option<String> {
    let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    info.lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_string())
}

fn cpu_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0)
}

fn mem_total_gib() -> Option<String> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: f64 = info
        .lines()
        .find(|l| l.starts_with("MemTotal:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    Some(format!("{:.1} GiB", kb / 1024.0 / 1024.0))
}

fn gpus() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !(name.starts_with("card") && !name.contains('-')) {
                continue;
            }
            let dev = entry.path().join("device");
            let driver = std::fs::read_link(dev.join("driver"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()));
            if let Some(driver) = driver {
                out.push(driver);
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn storage() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/block") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !(name.starts_with("nvme") || name.starts_with("sd")) {
                continue;
            }
            let base = entry.path();
            let model =
                read(&base.join("device/model").to_string_lossy()).unwrap_or_else(|| name.clone());
            let size = read(&base.join("size").to_string_lossy())
                .and_then(|s| s.parse::<u64>().ok())
                .map(|sectors| format!("{:.0} GB", sectors as f64 * 512.0 / 1e9))
                .unwrap_or_default();
            out.push(
                format!("{model} — {size}")
                    .trim_end_matches(" — ")
                    .to_string(),
            );
        }
    }
    out
}

fn distro() -> Option<String> {
    let os = std::fs::read_to_string("/etc/os-release").ok()?;
    os.lines().find(|l| l.starts_with("PRETTY_NAME=")).map(|l| {
        l.trim_start_matches("PRETTY_NAME=")
            .trim_matches('"')
            .to_string()
    })
}

fn driver_status() -> String {
    let gz = Path::new("/sys/class/platform-profile").exists();
    let attrs = Path::new("/sys/class/firmware-attributes/lenovo-wmi-other-0").exists();
    match (gz, attrs) {
        (true, true) => "lenovo-wmi-gamezone + lenovo-wmi-other".into(),
        (true, false) => "lenovo-wmi-gamezone (no tunables)".into(),
        (false, true) => "lenovo-wmi-other only".into(),
        (false, false) => "not detected".into(),
    }
}

fn item(key_en: &str, key_uk: &str, value: Option<String>) -> Option<InfoItem> {
    value.map(|value| InfoItem {
        key_en: key_en.into(),
        key_uk: key_uk.into(),
        value,
    })
}

pub fn collect() -> Vec<InfoItem> {
    let mut items = Vec::new();
    let vendor = dmi("sys_vendor");
    let product = dmi("product_name");
    let family = dmi("product_family");
    let model = match (vendor.as_deref(), family.as_deref(), product.as_deref()) {
        (Some(v), Some(f), Some(p)) => Some(format!("{v} {f} ({p})")),
        (Some(v), None, Some(p)) => Some(format!("{v} {p}")),
        _ => product.clone(),
    };

    items.extend(item("Model", "Модель", model));
    items.extend(item(
        "CPU",
        "Процесор",
        cpu_model().map(|m| format!("{m} · {} threads", cpu_threads())),
    ));
    let gpus = gpus();
    if !gpus.is_empty() {
        items.extend(item("GPU driver", "Драйвер ГП", Some(gpus.join(", "))));
    }
    items.extend(item("Memory", "Пам'ять", mem_total_gib()));
    for disk in storage() {
        items.extend(item("Storage", "Накопичувач", Some(disk)));
    }
    items.extend(item("BIOS", "BIOS", dmi("bios_version")));
    items.extend(item(
        "EC firmware",
        "Прошивка EC",
        dmi("ec_firmware_release"),
    ));
    items.extend(item("OS", "ОС", distro()));
    items.extend(item("Kernel", "Ядро", read("/proc/sys/kernel/osrelease")));
    items.extend(item(
        "Legion driver",
        "Драйвер Legion",
        Some(driver_status()),
    ));
    items
}
