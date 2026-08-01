//! Browser-only visual laboratory for the production Legionix Slint tree.
//!
//! This crate deliberately has no dependency on the daemon, HAL or Linux
//! session APIs. It renders the exact production `app.slint` with deterministic
//! mock data so browser automation can inspect every page and text scale
//! without touching hardware.

#[cfg(target_arch = "wasm32")]
use slint::Model;
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};

slint::include_modules!();
rust_i18n::i18n!("../legionix-core/locales");
extern crate self as legionix_core;

pub use rust_i18n::t;

pub mod i18n {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Lang {
        En,
        Uk,
    }

    impl Lang {
        pub fn code(self) -> &'static str {
            match self {
                Self::En => "en",
                Self::Uk => "uk",
            }
        }
    }
}

#[path = "../../legionix-gui/src/strings.rs"]
#[allow(dead_code)]
mod strings;

use i18n::Lang;

// `page` is an input on the production component rather than an enum. Keep a
// small forward-compatible ceiling for browser probes so newly-added pages can
// be exercised without silently falling back to Graphics, while rejecting
// obviously accidental values.
#[cfg(target_arch = "wasm32")]
const MAX_AUDIT_PAGE_INDEX: i32 = 31;

#[cfg(target_arch = "wasm32")]
fn audit_page_index(page: i32) -> i32 {
    page.clamp(0, MAX_AUDIT_PAGE_INDEX)
}

fn font_scale(index: i32) -> f32 {
    match index {
        0 => 0.7,
        1 => 0.85,
        3 => 1.2,
        4 => 1.4,
        _ => 1.0,
    }
}

fn strings(values: impl IntoIterator<Item = &'static str>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        values
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    ))
}

fn gpu_mode_icons(modes: impl IntoIterator<Item = u32>) -> ModelRc<Image> {
    ModelRc::new(VecModel::from(
        modes
            .into_iter()
            .map(|mode| {
                let svg: &[u8] = match mode {
                    0 => include_bytes!("../../legionix-gui/assets/icons/refresh-cw.svg"),
                    1 => include_bytes!("../../legionix-gui/assets/icons/cpu.svg"),
                    2 => include_bytes!("../../legionix-gui/assets/icons/activity.svg"),
                    3 => include_bytes!("../../legionix-gui/assets/icons/gpu.svg"),
                    _ => include_bytes!("../../legionix-gui/assets/icons/info-circle.svg"),
                };
                Image::load_from_svg_data(svg).unwrap_or_default()
            })
            .collect::<Vec<_>>(),
    ))
}

fn attrs(
    description: &'static str,
    values: impl IntoIterator<Item = (&'static str, &'static str, i32, i32, i32)>,
) -> ModelRc<AttrRow> {
    ModelRc::new(VecModel::from(
        values
            .into_iter()
            .map(|(name, title, value, min, max)| AttrRow {
                name: name.into(),
                title: title.into(),
                desc: description.into(),
                unit: "W".into(),
                value,
                min,
                max,
                fw_min: min,
                fw_max: max,
                step: 1,
                live: value,
                reference: value,
                out_of_range: false,
                dirty: false,
                warning: "".into(),
            })
            .collect::<Vec<_>>(),
    ))
}

fn set_mock_language(app: &AppWindow, lang: Lang, index: i32) {
    rust_i18n::set_locale(lang.code());
    app.set_language_index(index);
    app.set_t(strings::ui_text(lang));
    match lang {
        Lang::En => {
            app.set_choices_display(strings([
                "Battery Saver",
                "Balanced",
                "Performance",
                "Custom",
            ]));
            app.set_auto_profile_options(strings([
                "Do not switch",
                "Battery Saver",
                "Balanced",
                "Performance",
                "Custom",
            ]));
            app.set_gpu_mode_option_labels(strings([
                "Hybrid",
                "iGPU only",
                "Automatic",
                "Discrete GPU only",
            ]));
            app.set_app_rules(ModelRc::new(VecModel::from(vec![
                AppRuleRow {
                    pattern: "steam".into(),
                    profile: "Performance".into(),
                    preset: "".into(),
                },
                AppRuleRow {
                    pattern: "blender".into(),
                    profile: "Custom".into(),
                    preset: "perf opt".into(),
                },
            ])));
        }
        Lang::Uk => {
            app.set_choices_display(strings([
                "Економія батареї",
                "Збалансований",
                "Продуктивність",
                "Користувацький",
            ]));
            app.set_auto_profile_options(strings([
                "Не перемикати",
                "Економія батареї",
                "Збалансований",
                "Продуктивність",
                "Користувацький",
            ]));
            app.set_gpu_mode_option_labels(strings([
                "Гібридний",
                "Тільки iGPU",
                "Автоматичний",
                "Лише дискретна відеокарта",
            ]));
            app.set_app_rules(ModelRc::new(VecModel::from(vec![
                AppRuleRow {
                    pattern: "steam".into(),
                    profile: "Продуктивність".into(),
                    preset: "".into(),
                },
                AppRuleRow {
                    pattern: "blender".into(),
                    profile: "Користувацький".into(),
                    preset: "perf opt".into(),
                },
            ])));
        }
    }
    set_mock_localized_content(app, lang);
}

fn set_mock_localized_content(app: &AppWindow, lang: Lang) {
    let (preset_names, preset_sources, battery_status, gpu_statuses, sysinfo, description) =
        match lang {
            Lang::En => (
                ["perf opt", "Quiet Evening", "Gaming Maximum"],
                [
                    "Current values",
                    "Balanced · verified",
                    "Performance · partial snapshot",
                ],
                "Charging",
                ["Active · display owner", "Active (D0)"],
                [
                    ("Model", "Lenovo Legion Pro 7 16ARX8H"),
                    ("Processor", "AMD Ryzen 9 7945HX"),
                    ("GPU driver", "amdgpu · nvidia 590.48"),
                    ("Memory", "32 GiB DDR5"),
                    ("Storage", "2.0 TB NVMe"),
                    ("BIOS", "LPCN65WW"),
                    ("Linux kernel", "6.18.0-arch1-1"),
                    ("Graphics session", "Wayland · KDE Plasma"),
                ],
                "Firmware-validated parameter with exact read-back.",
            ),
            Lang::Uk => (
                ["perf opt", "Тихий вечір", "Ігровий максимум"],
                [
                    "Поточні значення",
                    "Збалансований · перевірено",
                    "Продуктивність · частковий знімок",
                ],
                "Заряджається",
                ["Активна · власник дисплея", "Активна (D0)"],
                [
                    ("Модель", "Lenovo Legion Pro 7 16ARX8H"),
                    ("Процесор", "AMD Ryzen 9 7945HX"),
                    ("Драйвер GPU", "amdgpu · nvidia 590.48"),
                    ("Пам'ять", "32 GiB DDR5"),
                    ("Накопичувач", "2.0 TB NVMe"),
                    ("BIOS", "LPCN65WW"),
                    ("Ядро Linux", "6.18.0-arch1-1"),
                    ("Графічний сеанс", "Wayland · KDE Plasma"),
                ],
                "Перевірений параметр прошивки з точним read-back.",
            ),
        };

    app.set_presets(strings(preset_names));
    app.set_automation_preset_options(strings([
        if lang == Lang::En {
            "Not selected"
        } else {
            "Не вибрано"
        },
        preset_names[0],
        preset_names[1],
        preset_names[2],
    ]));
    app.set_preset_source_labels(strings(preset_sources));
    app.set_bat_status(battery_status.into());
    app.set_extra_temps(ModelRc::new(VecModel::from(vec![
        TempEntry {
            label: "ACPI".into(),
            value: "42".into(),
            fraction: 0.42,
        },
        TempEntry {
            label: "Wi-Fi".into(),
            value: "55".into(),
            fraction: 0.55,
        },
    ])));
    app.set_storage(ModelRc::new(VecModel::from(vec![
        StorageEntry {
            title: "Samsung SSD 990 PRO 2TB".into(),
            temperature: "49".into(),
            capacity: "1.3 TiB / 1.8 TiB".into(),
            capacity_frac: 0.72,
            io: "312 MiB/s / 28 MiB/s".into(),
            utilization: "18".into(),
            utilization_frac: 0.18,
            temperature_frac: 0.49,
        },
        StorageEntry {
            title: "WD Black SN850X 1TB".into(),
            temperature: "46".into(),
            capacity: "391 GiB / 954 GiB".into(),
            capacity_frac: 0.41,
            io: "0 B/s / 0 B/s".into(),
            utilization: "0".into(),
            utilization_frac: 0.0,
            temperature_frac: 0.46,
        },
    ])));
    app.set_gpus(ModelRc::new(VecModel::from(vec![
        GpuEntry {
            subtitle: "AMD Radeon 610M".into(),
            status: gpu_statuses[0].into(),
            active: true,
            boot_vga: true,
            freq: "800".into(),
            util: "8".into(),
            power: "6.1".into(),
            temp: "51".into(),
            vram_used: "—".into(),
            vram_total: "—".into(),
            freq_frac: 0.32,
            util_frac: 0.08,
            temp_frac: 0.51,
            vram_frac: 0.0,
            power_frac: 0.08,
            has_vram: false,
        },
        GpuEntry {
            subtitle: "NVIDIA GeForce RTX 4090 Laptop".into(),
            status: gpu_statuses[1].into(),
            active: true,
            boot_vga: false,
            freq: "210".into(),
            util: "2".into(),
            power: "12.8".into(),
            temp: "53".into(),
            vram_used: "1430".into(),
            vram_total: "16384".into(),
            freq_frac: 0.08,
            util_frac: 0.02,
            temp_frac: 0.53,
            vram_frac: 0.09,
            power_frac: 0.09,
            has_vram: true,
        },
    ])));
    let cpu_titles = if lang == Lang::En {
        [
            "Sustained CPU power limit (PL1)",
            "Short CPU power limit (PL2)",
            "CPU temperature limit",
        ]
    } else {
        [
            "Тривале обмеження потужності CPU (PL1)",
            "Короткочасне обмеження потужності CPU (PL2)",
            "Обмеження температури CPU",
        ]
    };
    app.set_cpu_attrs(attrs(
        description,
        [
            ("ppt_pl1_spl", cpu_titles[0], 65, 35, 130),
            ("ppt_pl2_sppt", cpu_titles[1], 85, 45, 140),
            ("cpu_temp", cpu_titles[2], 95, 80, 100),
        ],
    ));
    let gpu_titles = if lang == Lang::En {
        ["Configurable TGP (GPU)", "Dynamic GPU boost"]
    } else {
        ["TGP, що налаштовується (GPU)", "Динамічне прискорення GPU"]
    };
    app.set_gpu_attrs(attrs(
        description,
        [
            ("gpu_nv_ctgp", gpu_titles[0], 55, 0, 80),
            ("gpu_nv_ppab", gpu_titles[1], 25, 0, 30),
        ],
    ));
    app.set_firmware_profile_attrs(attrs(
        description,
        [(
            "01010300",
            if lang == Lang::En {
                "Performance · Peak CPU power limit"
            } else {
                "Продуктивність · Пікове обмеження CPU"
            },
            80,
            35,
            130,
        )],
    ));
    app.set_sysinfo(ModelRc::new(VecModel::from(
        sysinfo
            .into_iter()
            .map(|(key, value)| InfoRow {
                key: key.into(),
                value: value.into(),
            })
            .collect::<Vec<_>>(),
    )));
}

fn seed_mock_state(app: &AppWindow) {
    app.set_app_version(format!("v{} · browser", env!("LEGIONIX_BUILD_VERSION")).into());
    app.set_device_model("Legion Pro 7 16ARX8H · visual lab".into());
    app.set_tray_available(true);

    app.set_profile("custom".into());
    app.set_profile_index(3);
    app.set_choices(strings(["low-power", "balanced", "performance", "custom"]));

    app.set_cpu_model("AMD Ryzen 9 7945HX".into());
    app.set_cpu_temp("62".into());
    app.set_cpu_freq("4.78".into());
    app.set_cpu_util("37".into());
    app.set_cpu_power("48.2".into());
    app.set_has_cpu_power(true);
    app.set_cpu_power_frac(0.66);
    app.set_cpu_util_frac(0.37);
    app.set_cpu_temp_frac(0.62);
    app.set_cpu_freq_frac(0.78);
    app.set_mem_used("18.6".into());
    app.set_mem_total("32.0".into());
    app.set_mem_temp("46".into());
    app.set_has_mem_temp(true);
    app.set_mem_frac(0.58);
    app.set_mem_temp_frac(0.46);
    app.set_nvme_temp("49".into());
    app.set_battery("78".into());
    app.set_battery_frac(0.78);
    app.set_ac_state("AC".into());
    app.set_system_power("92.4".into());
    app.set_has_system_power(true);

    app.set_fans(ModelRc::new(VecModel::from(vec![
        FanEntry {
            label: "CPU".into(),
            rpm: "2100".into(),
            fraction: 0.42,
        },
        FanEntry {
            label: "GPU".into(),
            rpm: "2200".into(),
            fraction: 0.45,
        },
    ])));
    app.set_active_preset_index(0);
    app.set_active_preset_name("perf opt".into());
    app.set_selected_preset_index(0);
    app.set_selected_preset_name("perf opt".into());
    app.set_editor_preset_name("perf opt".into());
    app.set_preset_source_keys(strings(["", "balanced", "performance"]));
    app.set_custom_profile_available(true);

    let cpu_temps = [40, 45, 50, 67, 72, 76, 80, 83, 88, 92];
    let gpu_temps = [53, 53, 53, 53, 56, 59, 63, 68, 74, 74];
    let cpu_rpm = [1600, 1900, 2100, 2400, 2700, 3100, 3500, 3900, 4300, 4700];
    let gpu_rpm = [1700, 2000, 2200, 2500, 2800, 3200, 3600, 4000, 4400, 4800];
    app.set_fan_curve_points(ModelRc::new(VecModel::from(
        (0..10)
            .map(|index| FanCurvePoint {
                index: index as i32 + 1,
                level: [1, 3, 4, 5, 6, 9, 10, 10, 10, 10][index],
                cpu_temperature: cpu_temps[index],
                gpu_temperature: gpu_temps[index],
                cpu_rpm: cpu_rpm[index],
                gpu_rpm: gpu_rpm[index],
            })
            .collect::<Vec<_>>(),
    )));
    app.set_fan_curve_supported(true);

    app.set_bat_power("41.6".into());
    app.set_has_bat_power(true);
    app.set_bat_voltage("16.8".into());
    app.set_bat_energy_now("62.4".into());
    app.set_bat_energy_full("80.0".into());
    app.set_bat_energy_design("99.9".into());
    app.set_bat_health_pct("80".into());
    app.set_bat_health_frac(0.80);
    app.set_bat_cycles("147".into());
    app.set_bat_temp("32".into());
    app.set_bat_model("L22M4PC2".into());
    app.set_bat_tech("Li-ion".into());
    app.set_conservation(true);
    app.set_has_rapid_charge(true);
    app.set_has_fn_lock(true);
    app.set_fn_lock(true);
    app.set_has_usb_charging(true);
    app.set_usb_charging(true);
    app.set_has_camera_privacy(true);

    app.set_custom_profile_option_index(4);
    app.set_profile_on_ac_index(4);
    app.set_preset_on_ac_index(1);
    app.set_profile_on_battery_index(1);
    app.set_autostart(true);
    app.set_bridge_available(true);
    // The preview fixture represents a successfully read GPU snapshot. Keep
    // the unavailable-state fallback reserved for an explicit transport
    // failure, rather than making the normal Graphics page appear empty.
    app.set_gpu_state_available(true);
    app.set_gpu_mode(0);
    app.set_gpu_mode_index(0);
    app.set_gpu_mode_options(ModelRc::new(VecModel::from(vec![0, 1, 2, 3])));
    app.set_gpu_mode_option_icons(gpu_mode_icons([0, 1, 2, 3]));
    app.set_can_enable_discrete_graphics(false);
    app.set_discrete_graphics_enabling(false);
    app.set_has_igpu(true);
    app.set_has_dgpu(true);
    app.set_has_nvidia_dgpu(true);
    app.set_dgpu_status_text("Active (D0)".into());
    // One advisory of each tone, so the browser lab shows how the domain's
    // statements render without inventing hardware facts.
    app.set_gpu_advisories(ModelRc::new(VecModel::from(vec![
        NoticeEntry {
            text: "HDMI is wired to the discrete GPU. In iGPU-only mode use USB-C for an external display.".into(),
            tone: 1,
        },
        NoticeEntry {
            text: "The discrete GPU has power but no driver, so its outputs stay dark. A restart restores it.".into(),
            tone: 2,
        },
    ])));
    app.set_nvidia_loaded(true);
    app.set_nvidia_unload_blocked(true);
    app.set_dgpu_consumers_text(
        concat!(
            "• Firefox Developer Edition — Web Content GPU Process\n",
            "• Steam Runtime (steamwebhelper)\n",
            "• gamescope-session-plus-with-an-intentionally-long-display-name\n",
            "• Blender 4.5 LTS — Cycles render worker\n",
            "• OBS Studio — PipeWire capture and NVENC output"
        )
        .into(),
    );
    app.set_has_dgpu_consumers(true);
    app.set_system_dgpu_consumers_text(
        concat!(
            "• kwin_wayland — KDE Plasma Wayland compositor\n",
            "• Xwayland — compatibility display server\n",
            "• nvidia-powerd — NVIDIA dynamic power management service"
        )
        .into(),
    );
    app.set_has_system_dgpu_consumers(true);
    app.set_dgpu_user_consumers(ModelRc::new(VecModel::from(vec![
        DgpuConsumerEntry {
            token: "preview-firefox-18421-933281".into(),
            name: "Firefox Developer Edition".into(),
            pid: 18_421,
            executable: "/usr/lib/firefox-developer-edition/firefox".into(),
            command: concat!(
                "/usr/lib/firefox-developer-edition/firefox --profile ",
                "/home/demo/.mozilla/firefox/visual-lab-profile --new-window ",
                "https://example.invalid/a/deterministic/very/long/path/for/overflow/testing"
            )
            .into(),
            has_command: true,
            cgroup: "/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.mozilla.firefox.scope".into(),
            holder_pids: "18421, 18503, 18519".into(),
            open_nodes: "/dev/nvidiactl ×2\n/dev/nvidia0 ×1\n/dev/nvidia-uvm ×1".into(),
            protection_reason: "".into(),
            can_close: true,
        },
        DgpuConsumerEntry {
            token: "preview-blender-20777-1049821".into(),
            name: "Blender 4.5 LTS — Cycles render worker with a long project title".into(),
            pid: 20_777,
            executable: "/usr/bin/blender".into(),
            command: "/usr/bin/blender /home/demo/Projects/Legionix/benchmark-scenes/classroom-production-final-v27.blend --cycles-device OPTIX".into(),
            has_command: true,
            cgroup: "/user.slice/user-1000.slice/user@1000.service/app.slice/app-blender.scope".into(),
            holder_pids: "20777, 20804".into(),
            open_nodes: "/dev/nvidiactl ×1\n/dev/nvidia0 ×3\n/dev/nvidia-uvm ×2".into(),
            protection_reason: "".into(),
            can_close: true,
        },
        DgpuConsumerEntry {
            token: "preview-ambiguous-24003-1182003".into(),
            name: "Containerized video transcoder".into(),
            pid: 24_003,
            executable: "/usr/bin/ffmpeg".into(),
            command: "/usr/bin/ffmpeg -hwaccel cuda -i deterministic-input.mkv -c:v h264_nvenc output.mkv".into(),
            has_command: true,
            cgroup: "/user.slice/user-1000.slice/user@1000.service/app.slice/transient.scope".into(),
            holder_pids: "24003".into(),
            open_nodes: "/dev/nvidiactl ×1\n/dev/nvidia0 ×1".into(),
            protection_reason: "Application root could not be verified safely.".into(),
            can_close: false,
        },
    ])));
    app.set_dgpu_system_consumers(ModelRc::new(VecModel::from(vec![
        DgpuConsumerEntry {
            token: "preview-kwin-1312-71801".into(),
            name: "kwin_wayland".into(),
            pid: 0,
            executable: "".into(),
            command: "".into(),
            has_command: false,
            cgroup: "".into(),
            holder_pids: "".into(),
            open_nodes: "".into(),
            protection_reason: "Protected graphical session component; process details are hidden."
                .into(),
            can_close: false,
        },
        DgpuConsumerEntry {
            token: "preview-powerd-881-44012".into(),
            name: "nvidia-powerd".into(),
            pid: 0,
            executable: "".into(),
            command: "".into(),
            has_command: false,
            cgroup: "".into(),
            holder_pids: "".into(),
            open_nodes: "".into(),
            protection_reason: "Protected system service; process details are hidden.".into(),
            can_close: false,
        },
    ])));

    set_mock_language(app, Lang::Uk, 2);
}

fn wire_preview_controls(app: &AppWindow) {
    let weak = app.as_weak();
    app.on_set_language(move |index| {
        if let Some(app) = weak.upgrade() {
            let lang = if index == 1 { Lang::En } else { Lang::Uk };
            set_mock_language(&app, lang, index);
        }
    });

    let weak = app.as_weak();
    app.on_set_font_scale(move |index| {
        if let Some(app) = weak.upgrade() {
            app.set_font_scale_index(index);
            app.set_text_scale(font_scale(index));
        }
    });

    let weak = app.as_weak();
    app.on_set_theme(move |index| {
        if let Some(app) = weak.upgrade() {
            app.set_theme_index(index);
            app.set_theme_scheme(if index == 2 { 1 } else { 0 });
        }
    });

    let weak = app.as_weak();
    app.on_set_tray_icon_style(move |index| {
        if let Some(app) = weak.upgrade() {
            app.set_tray_icon_style_index(index);
        }
    });

    let weak = app.as_weak();
    app.on_set_profile(move |profile| {
        if let Some(app) = weak.upgrade() {
            let profile = profile.to_string();
            let index = ["low-power", "balanced", "performance", "custom"]
                .iter()
                .position(|candidate| *candidate == profile)
                .unwrap_or(0) as i32;
            app.set_profile(profile.into());
            app.set_profile_index(index);
        }
    });

    let weak = app.as_weak();
    app.on_set_profile_on_ac(move |index| {
        if let Some(app) = weak.upgrade() {
            app.set_profile_on_ac_index(index);
        }
    });
    let weak = app.as_weak();
    app.on_set_preset_on_ac(move |index| {
        if let Some(app) = weak.upgrade() {
            app.set_preset_on_ac_index(index);
        }
    });
    let weak = app.as_weak();
    app.on_set_profile_on_battery(move |index| {
        if let Some(app) = weak.upgrade() {
            app.set_profile_on_battery_index(index);
        }
    });
    let weak = app.as_weak();
    app.on_set_preset_on_battery(move |index| {
        if let Some(app) = weak.upgrade() {
            app.set_preset_on_battery_index(index);
        }
    });

    let weak = app.as_weak();
    app.on_set_conservation(move |enabled| {
        if let Some(app) = weak.upgrade() {
            app.set_conservation(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_rapid_charge(move |enabled| {
        if let Some(app) = weak.upgrade() {
            app.set_rapid_charge(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_fn_lock(move |enabled| {
        if let Some(app) = weak.upgrade() {
            app.set_fn_lock(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_usb_charging(move |enabled| {
        if let Some(app) = weak.upgrade() {
            app.set_usb_charging(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_camera_privacy(move |enabled| {
        if let Some(app) = weak.upgrade() {
            app.set_camera_privacy(enabled);
        }
    });

    let weak = app.as_weak();
    app.on_set_gpu_mode(move |mode| {
        if let Some(app) = weak.upgrade() {
            app.set_gpu_mode(mode);
            app.set_gpu_mode_index(mode);
        }
    });

    let weak = app.as_weak();
    app.on_open_dgpu_consumers_dialog(move || {
        if let Some(app) = weak.upgrade() {
            // The deterministic models are already seeded; completing the
            // preview-only loading state merely reveals those fixtures.
            app.set_dgpu_consumers_dialog_loading(false);
        }
    });
    let weak = app.as_weak();
    app.on_refresh_dgpu_consumers_dialog(move || {
        if let Some(app) = weak.upgrade() {
            app.set_dgpu_consumers_dialog_loading(false);
        }
    });
}

#[cfg(target_arch = "wasm32")]
thread_local! {
    static PREVIEW_APP: std::cell::RefCell<Option<slint::Weak<AppWindow>>> =
        const { std::cell::RefCell::new(None) };
}

/// Browser automation hook for geometry/state inspection. It mutates only the
/// hardware-free preview component and deliberately bypasses product
/// callbacks.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_set_state(page: i32, language_index: i32, font_index: i32) {
    PREVIEW_APP.with(|slot| {
        let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) else {
            return;
        };
        let lang = if language_index == 1 {
            Lang::En
        } else {
            Lang::Uk
        };
        set_mock_language(&app, lang, language_index);
        app.set_font_scale_index(font_index);
        app.set_text_scale(font_scale(font_index));
        app.set_page(audit_page_index(page));
        slint::platform::update_timers_and_animations();
        app.window().request_redraw();
    });
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_set_settings_tab(tab: i32) {
    PREVIEW_APP.with(|slot| {
        if let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) {
            app.set_settings_active_tab(tab.clamp(0, 1));
            slint::platform::update_timers_and_animations();
            app.window().request_redraw();
        }
    });
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_set_dgpu_dialog(shown: bool, tab: i32) {
    PREVIEW_APP.with(|slot| {
        if let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) {
            app.set_dgpu_consumers_dialog_shown(shown);
            app.set_dgpu_consumers_dialog_tab(tab.clamp(0, 1));
            app.set_dgpu_pending_close_token("".into());
            app.set_dgpu_close_all_confirming(false);
            slint::platform::update_timers_and_animations();
            app.window().request_redraw();
        }
    });
}

/// Select a deterministic modal disclosure/confirmation state without
/// pretending that the hardware-free preview completed a process action.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_set_dgpu_dialog_mode(mode: i32) {
    PREVIEW_APP.with(|slot| {
        if let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) {
            app.set_dgpu_expanded_command_token(
                if mode == 1 {
                    "preview-firefox-18421-933281"
                } else {
                    ""
                }
                .into(),
            );
            app.set_dgpu_pending_close_token(
                if mode == 2 {
                    "preview-firefox-18421-933281"
                } else {
                    ""
                }
                .into(),
            );
            app.set_dgpu_close_all_confirming(mode == 3);
            slint::platform::update_timers_and_animations();
            app.window().request_redraw();
        }
    });
}

/// Toggle the production recovery selector inputs. The regular and recovery
/// fixtures differ only through AppWindow properties used by the native GUI.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_set_graphics_recovery(required: bool, enabling: bool) {
    PREVIEW_APP.with(|slot| {
        if let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) {
            app.set_can_enable_discrete_graphics(required);
            app.set_discrete_graphics_enabling(required && enabling);
            slint::platform::update_timers_and_animations();
            app.window().request_redraw();
        }
    });
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_state_json() -> String {
    PREVIEW_APP.with(|slot| {
        let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) else {
            return r#"{"ready":false}"#.into();
        };
        let page = app.get_page();
        let page_name = match page {
            0 => "dashboard",
            1 => "performance",
            2 => "battery",
            3 => "settings",
            4 => "system",
            5 => "graphics",
            _ => "unknown",
        };
        let storage = app.get_storage();
        let storage_capacity_frac_valid = (0..storage.row_count()).all(|row| {
            storage
                .row_data(row)
                .is_some_and(|entry| (0.0..=1.0).contains(&entry.capacity_frac))
        });
        format!(
            concat!(
                r#"{{"ready":true,"page":{},"page_name":"{}","language_index":{},"font_index":{},"text_scale":{},"viewport_width":{},"viewport_height":{},"dashboard_layout_ok":{},"dashboard_gpu_cards_stacked":{},"performance_layout_ok":{},"settings_layout_ok":{},"settings_general_label_fits":{},"settings_appearance_label_fits":{},"settings_icons_centered":{},"settings_tabs_width":{},"settings_general_right":{},"settings_appearance_x":{},"settings_appearance_right":{},"dialog_layout_ok":{},"viewport":{{"width":{},"height":{}}},"dashboard":{{"layout_ok":{},"gpu_cards_stacked":{},"gpu_count":{},"fan_count":{},"storage_count":{},"storage_capacity_frac_valid":{},"advisory_count":{}}},"performance":{{"layout_ok":{},"apply_enabled":{},"preset_count":{},"cpu_attr_count":{},"gpu_attr_count":{},"firmware_attr_count":{},"fan_curve_point_count":{},"fan_curve_readout_valid":{},"firmware_editor_visible":{}}},"battery":{{"has_battery_power":{},"has_system_power":{},"has_rapid_charge":{},"conservation":{}}},"settings":{{"active_tab":{},"layout_ok":{},"general_label_fits":{},"appearance_label_fits":{},"icons_centered":{},"tabs_width":{},"general_right":{},"appearance_x":{},"appearance_right":{},"scroll_viewport_y":{},"scroll_bottom_y":{},"app_rule_count":{}}},"system":{{"info_row_count":{}}},"graphics":{{"state_available":{},"page_shows_dgpu":{},"has_igpu":{},"has_dgpu":{},"has_nvidia_dgpu":{},"nvidia_loaded":{},"user_consumers":{},"system_consumers":{},"user_fixture_chars":{},"system_fixture_chars":{},"can_enable_discrete_graphics":{},"discrete_graphics_enabling":{},"recovery_control_visible":{},"recovery_control_enabled":{},"normal_mode_selector_visible":{}}},"dgpu_dialog":{{"visible":{},"active_tab":{},"user_count":{},"system_count":{},"loading":{},"action_running":{},"command_expanded":{},"pending_close":{},"close_all_confirming":{}}},"dialogs":{{"layout_ok":{},"preset_leave_visible":{},"conflict_visible":{},"update_visible":{},"compositor_restart_visible":{}}}}}"#
            ),
            page,
            page_name,
            app.get_language_index(),
            app.get_font_scale_index(),
            app.get_text_scale(),
            app.get_layout_viewport_width(),
            app.get_layout_viewport_height(),
            app.get_dashboard_action_layout_ok(),
            app.get_dashboard_gpu_cards_stacked(),
            app.get_performance_preset_layout_ok(),
            app.get_settings_tab_layout_ok(),
            app.get_settings_general_label_fits(),
            app.get_settings_appearance_label_fits(),
            app.get_settings_tab_icons_centered(),
            app.get_settings_tabs_width(),
            app.get_settings_general_tab_right(),
            app.get_settings_appearance_tab_x(),
            app.get_settings_appearance_tab_right(),
            app.get_preset_dialog_layout_ok(),
            app.get_layout_viewport_width(),
            app.get_layout_viewport_height(),
            app.get_dashboard_action_layout_ok(),
            app.get_dashboard_gpu_cards_stacked(),
            app.get_gpus().row_count(),
            app.get_fans().row_count(),
            storage.row_count(),
            storage_capacity_frac_valid,
            app.get_gpu_advisories().row_count(),
            app.get_performance_preset_layout_ok(),
            app.get_performance_preset_apply_enabled(),
            app.get_presets().row_count(),
            app.get_cpu_attrs().row_count(),
            app.get_gpu_attrs().row_count(),
            app.get_firmware_profile_attrs().row_count(),
            app.get_fan_curve_visible_point_count(),
            app.get_fan_curve_readout_valid(),
            app.get_firmware_profile_editor_visible(),
            app.get_has_bat_power(),
            app.get_has_system_power(),
            app.get_has_rapid_charge(),
            app.get_conservation(),
            app.get_settings_active_tab(),
            app.get_settings_tab_layout_ok(),
            app.get_settings_general_label_fits(),
            app.get_settings_appearance_label_fits(),
            app.get_settings_tab_icons_centered(),
            app.get_settings_tabs_width(),
            app.get_settings_general_tab_right(),
            app.get_settings_appearance_tab_x(),
            app.get_settings_appearance_tab_right(),
            app.get_settings_scroll_viewport_y(),
            app.get_settings_scroll_bottom_y(),
            app.get_app_rules().row_count(),
            app.get_sysinfo().row_count(),
            app.get_gpu_state_available(),
            app.get_graphics_page_shows_dgpu(),
            app.get_has_igpu(),
            app.get_has_dgpu(),
            app.get_has_nvidia_dgpu(),
            app.get_nvidia_loaded(),
            app.get_has_dgpu_consumers(),
            app.get_has_system_dgpu_consumers(),
            app.get_dgpu_consumers_text().chars().count(),
            app.get_system_dgpu_consumers_text().chars().count(),
            app.get_can_enable_discrete_graphics(),
            app.get_discrete_graphics_enabling(),
            app.get_can_enable_discrete_graphics(),
            app.get_can_enable_discrete_graphics() && !app.get_discrete_graphics_enabling(),
            !app.get_can_enable_discrete_graphics() && app.get_gpu_mode_options().row_count() > 0,
            app.get_dgpu_consumers_dialog_shown(),
            app.get_dgpu_consumers_dialog_tab(),
            app.get_dgpu_user_consumers().row_count(),
            app.get_dgpu_system_consumers().row_count(),
            app.get_dgpu_consumers_dialog_loading(),
            app.get_dgpu_consumers_action_running(),
            !app.get_dgpu_expanded_command_token().is_empty(),
            !app.get_dgpu_pending_close_token().is_empty(),
            app.get_dgpu_close_all_confirming(),
            app.get_preset_dialog_layout_ok(),
            app.get_preset_leave_dialog_visible(),
            app.get_conflict_shown(),
            app.get_install_update_shown(),
            app.get_compositor_restart_shown(),
        )
    })
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen(start))]
pub fn run() -> Result<(), slint::PlatformError> {
    #[cfg(target_arch = "wasm32")]
    console_error_panic_hook::set_once();

    let app = AppWindow::new()?;
    seed_mock_state(&app);
    wire_preview_controls(&app);
    #[cfg(target_arch = "wasm32")]
    PREVIEW_APP.with(|slot| {
        *slot.borrow_mut() = Some(app.as_weak());
    });
    app.run()
}
