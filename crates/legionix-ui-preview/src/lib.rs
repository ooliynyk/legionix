//! Browser-only visual laboratory for the production Legionix Slint tree.
//!
//! This crate deliberately has no dependency on the daemon, HAL or Linux
//! session APIs. It renders the exact production `app.slint` with deterministic
//! mock data so browser automation can inspect every page and text scale
//! without touching hardware.

#[cfg(target_arch = "wasm32")]
use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery};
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

#[cfg(target_arch = "wasm32")]
fn localized_modal_copy(lang: Lang, kind: &str) -> &'static str {
    match (lang, kind) {
        (Lang::En, "conflict") => concat!(
            "A preset named “Long deterministic workstation and gaming profile” already exists. ",
            "Choose whether to replace it, import a renamed copy, or skip this item while keeping every other imported preset."
        ),
        (Lang::Uk, "conflict") => concat!(
            "Профіль із назвою «Довгий детермінований профіль для робочої станції та ігор» уже існує. ",
            "Виберіть, чи замінити його, імпортувати перейменовану копію або пропустити цей елемент, зберігши всі інші імпортовані профілі."
        ),
        (Lang::En, "clamp") => {
            "Long deterministic preset with firmware limits and localized overflow coverage"
        }
        (Lang::Uk, "clamp") => {
            "Довгий детермінований профіль з обмеженнями прошивки та перевіркою локалізованого переповнення"
        }
        (Lang::En, "update-version") => "v99.42.7-preview-with-a-deliberately-long-version-label",
        (Lang::Uk, "update-version") => "v99.42.7-перегляд-із-навмисно-довгою-позначкою-версії",
        (Lang::En, "update-published") => {
            "Published 31 July 2026 · deterministic browser fixture · no network request performed"
        }
        (Lang::Uk, "update-published") => {
            "Опубліковано 31 липня 2026 року · детермінований браузерний макет · мережевий запит не виконувався"
        }
        (Lang::En, "tray-warning") => {
            "StatusNotifier host is unavailable; install the desktop extension to keep Legionix controls visible in the system tray."
        }
        (Lang::Uk, "tray-warning") => {
            "Вузол StatusNotifier недоступний; установіть розширення стільниці, щоб елементи керування Legionix залишалися видимими в системному треї."
        }
        (Lang::En, "installer-running") => {
            "Installing the verified Legionix package and validating the local service handoff…"
        }
        (Lang::Uk, "installer-running") => {
            "Встановлення перевіреного пакета Legionix і перевірка локальної передачі керування службі…"
        }
        (Lang::En, "installer-success") => {
            "Installation completed successfully; the browser fixture did not change this computer."
        }
        (Lang::Uk, "installer-success") => {
            "Встановлення успішно завершено; браузерний макет не змінював цей комп’ютер."
        }
        (Lang::En, "installer-warning") => {
            "Installation completed with a deterministic warning: the optional tray integration needs manual review."
        }
        (Lang::Uk, "installer-warning") => {
            "Встановлення завершено з детермінованим попередженням: додаткову інтеграцію з треєм потрібно перевірити вручну."
        }
        (Lang::En, "installer-failure") => {
            "Installation stopped safely before activation because the deterministic verification step failed."
        }
        (Lang::Uk, "installer-failure") => {
            "Встановлення безпечно зупинено до активації, оскільки детермінована перевірка завершилася невдало."
        }
        (Lang::En, "installer-reboot") => {
            "Installation completed; a restart is required to activate the verified kernel integration."
        }
        (Lang::Uk, "installer-reboot") => {
            "Встановлення завершено; для активації перевіреної інтеграції з ядром потрібне перезавантаження."
        }
        _ => "",
    }
}

#[cfg(target_arch = "wasm32")]
fn set_installer_fixture(app: &AppWindow, lang: Lang, variant: &str) -> Result<(), &'static str> {
    let (step, finished, ok, warning, reboot, label_key) = match variant {
        "running" => (5, false, false, false, false, "installer-running"),
        "success" => (8, true, true, false, false, "installer-success"),
        "warning" => (8, true, true, true, false, "installer-warning"),
        "warning-reboot" => (8, true, true, true, true, "installer-warning"),
        "failure" => (6, true, false, false, false, "installer-failure"),
        "reboot" => (8, true, true, false, true, "installer-reboot"),
        _ => {
            return Err(
                "installer variant must be running, success, warning, warning-reboot, failure or reboot",
            );
        }
    };
    let log = match lang {
        Lang::En => concat!(
            "[01/08] Verifying deterministic release metadata and archive checksum\n",
            "[02/08] Preparing an isolated browser-only installation fixture\n",
            "[03/08] Preserving the existing service and desktop integration state\n",
            "[04/08] Validating a deliberately long journal line for wrapping without touching the filesystem, process table, package manager, or network\n",
            "[05/08] Modeling installer progress in memory only\n",
            "[06/08] Recording the requested terminal state for semantic assertions\n"
        ),
        Lang::Uk => concat!(
            "[01/08] Перевірка детермінованих метаданих випуску та контрольної суми архіву\n",
            "[02/08] Підготовка ізольованого браузерного макета встановлення\n",
            "[03/08] Збереження поточного стану служби та інтеграції з робочим столом\n",
            "[04/08] Перевірка навмисно довгого рядка журналу без доступу до файлової системи, процесів, менеджера пакунків або мережі\n",
            "[05/08] Моделювання поступу встановлення лише в пам’яті\n",
            "[06/08] Запис запитаного кінцевого стану для семантичних перевірок\n"
        ),
    };
    app.set_installer_shown(true);
    app.set_installer_step(step);
    app.set_installer_step_total(8);
    app.set_installer_step_label(localized_modal_copy(lang, label_key).into());
    app.set_installer_log(log.into());
    app.set_installer_finished(finished);
    app.set_installer_ok(ok);
    app.set_installer_warning(warning);
    app.set_installer_reboot_required(reboot);
    Ok(())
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
            read_rate: "312 MiB/s".into(),
            write_rate: "28 MiB/s".into(),
            utilization: "18".into(),
            utilization_frac: 0.18,
            temperature_frac: 0.49,
        },
        StorageEntry {
            title: "WD Black SN850X 1TB".into(),
            temperature: "46".into(),
            capacity: "391 GiB / 954 GiB".into(),
            capacity_frac: 0.41,
            read_rate: "0 B/s".into(),
            write_rate: "0 B/s".into(),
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
    app.set_camera_privacy_enabled(true);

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
    app.set_gpu_mode_switching(false);
    app.set_can_enable_discrete_graphics(false);
    app.set_discrete_graphics_enabling(false);
    app.set_gpu_reboot_pending(false);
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
    app.set_nvidia_switching(false);
    app.set_nvidia_unload_blocked(true);
    app.set_framebuffer_switching(false);
    app.set_dgpu_deactivation_supported(false);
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

    // The browser audit exposes the same two stable language indices that it
    // accepts through `audit_set_state`: 0 Ukrainian, 1 English. The native
    // settings selector may use a different display index, but leaking that
    // value into a deterministic preview reset made the first semantic state
    // ambiguous.
    set_mock_language(app, Lang::Uk, 0);
    // Reassert the selected profile after rebuilding localized option models.
    // An already-mounted AppSelect can otherwise publish the first renewed
    // display option during the fixture reset, despite the deterministic
    // source profile being Custom.
    app.set_profile("custom".into());
    app.set_profile_index(3);
}

fn wire_preview_controls(app: &AppWindow) {
    let weak = app.as_weak();
    app.on_set_language(move |index| {
        record_audit_callback("set_language", "fixture_mutation", index.to_string());
        if let Some(app) = weak.upgrade() {
            let lang = if index == 1 { Lang::En } else { Lang::Uk };
            set_mock_language(&app, lang, index);
        }
    });

    let weak = app.as_weak();
    app.on_set_font_scale(move |index| {
        record_audit_callback("set_font_scale", "fixture_mutation", index.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_font_scale_index(index);
            app.set_text_scale(font_scale(index));
        }
    });

    let weak = app.as_weak();
    app.on_set_theme(move |index| {
        record_audit_callback("set_theme", "fixture_mutation", index.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_theme_index(index);
            app.set_theme_scheme(if index == 2 { 1 } else { 0 });
        }
    });

    let weak = app.as_weak();
    app.on_set_tray_icon_style(move |index| {
        record_audit_callback("set_tray_icon_style", "fixture_mutation", index.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_tray_icon_style_index(index);
        }
    });

    let weak = app.as_weak();
    app.on_set_profile(move |profile| {
        record_audit_callback("set_profile", "fixture_mutation", profile.to_string());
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
        record_audit_callback("set_profile_on_ac", "fixture_mutation", index.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_profile_on_ac_index(index);
        }
    });
    let weak = app.as_weak();
    app.on_set_preset_on_ac(move |index| {
        record_audit_callback("set_preset_on_ac", "fixture_mutation", index.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_preset_on_ac_index(index);
        }
    });
    let weak = app.as_weak();
    app.on_set_profile_on_battery(move |index| {
        record_audit_callback(
            "set_profile_on_battery",
            "fixture_mutation",
            index.to_string(),
        );
        if let Some(app) = weak.upgrade() {
            app.set_profile_on_battery_index(index);
        }
    });
    let weak = app.as_weak();
    app.on_set_preset_on_battery(move |index| {
        record_audit_callback(
            "set_preset_on_battery",
            "fixture_mutation",
            index.to_string(),
        );
        if let Some(app) = weak.upgrade() {
            app.set_preset_on_battery_index(index);
        }
    });

    let weak = app.as_weak();
    app.on_set_autostart(move |enabled| {
        record_audit_callback("set_autostart", "fixture_mutation", enabled.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_autostart(enabled);
        }
    });

    let weak = app.as_weak();
    app.on_set_auto_update(move |enabled| {
        record_audit_callback("set_auto_update", "fixture_mutation", enabled.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_auto_update(enabled);
        }
    });

    let weak = app.as_weak();
    app.on_set_conservation(move |enabled| {
        record_audit_callback("set_conservation", "fixture_mutation", enabled.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_conservation(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_rapid_charge(move |enabled| {
        record_audit_callback("set_rapid_charge", "fixture_mutation", enabled.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_rapid_charge(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_fn_lock(move |enabled| {
        record_audit_callback("set_fn_lock", "fixture_mutation", enabled.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_fn_lock(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_usb_charging(move |enabled| {
        record_audit_callback("set_usb_charging", "fixture_mutation", enabled.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_usb_charging(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_camera_privacy(move |enabled| {
        record_audit_callback(
            "set_camera_privacy",
            "fixture_mutation",
            enabled.to_string(),
        );
        if let Some(app) = weak.upgrade() {
            app.set_camera_privacy(enabled);
        }
    });

    let weak = app.as_weak();
    app.on_set_gpu_mode(move |mode| {
        record_audit_callback("set_gpu_mode", "fixture_mutation", mode.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_gpu_mode(mode);
            app.set_gpu_mode_index(mode);
        }
    });

    let weak = app.as_weak();
    app.on_set_nvidia_loaded(move |enabled| {
        record_audit_callback("set_nvidia_loaded", "fixture_mutation", enabled.to_string());
        if let Some(app) = weak.upgrade() {
            app.set_nvidia_loaded(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_nvidia_boot_blacklisted(move |enabled| {
        record_audit_callback(
            "set_nvidia_boot_blacklisted",
            "fixture_mutation",
            enabled.to_string(),
        );
        if let Some(app) = weak.upgrade() {
            app.set_nvidia_boot_blacklisted(enabled);
        }
    });
    let weak = app.as_weak();
    app.on_set_nvidia_framebuffer_boot_vga_only(move |enabled| {
        record_audit_callback(
            "set_nvidia_framebuffer_boot_vga_only",
            "fixture_mutation",
            enabled.to_string(),
        );
        if let Some(app) = weak.upgrade() {
            app.set_nvidia_framebuffer_boot_vga_only(enabled);
        }
    });

    let weak = app.as_weak();
    app.on_open_dgpu_consumers_dialog(move || {
        record_audit_callback(
            "open_dgpu_consumers_dialog",
            "fixture_mutation",
            "{}".into(),
        );
        if let Some(app) = weak.upgrade() {
            // The deterministic models are already seeded; completing the
            // preview-only loading state merely reveals those fixtures.
            app.set_dgpu_consumers_dialog_loading(false);
        }
    });
    let weak = app.as_weak();
    app.on_refresh_dgpu_consumers_dialog(move || {
        record_audit_callback(
            "refresh_dgpu_consumers_dialog",
            "fixture_mutation",
            "{}".into(),
        );
        if let Some(app) = weak.upgrade() {
            app.set_dgpu_consumers_dialog_loading(false);
        }
    });
}

fn wire_preview_audit_handlers(app: &AppWindow) {
    macro_rules! trace0 {
        ($method:ident, $name:literal, $intent:literal) => {
            app.$method(move || record_audit_callback($name, $intent, "{}".into()));
        };
    }
    macro_rules! trace1 {
        ($method:ident, $name:literal, $intent:literal) => {
            app.$method(move |value| {
                record_audit_callback($name, $intent, value.to_string());
            });
        };
    }
    macro_rules! trace2 {
        ($method:ident, $name:literal, $intent:literal) => {
            app.$method(move |first, second| {
                record_audit_callback(
                    $name,
                    $intent,
                    format!("{} | {}", first.to_string(), second.to_string()),
                );
            });
        };
    }

    trace1!(on_set_page_hint, "set_page_hint", "fixture_mutation");
    trace0!(on_open_logs, "open_logs", "modeled_external_intent");
    trace0!(on_copy_status, "copy_status", "modeled_external_intent");
    trace2!(
        on_copy_sysinfo_row,
        "copy_sysinfo_row",
        "modeled_external_intent"
    );
    trace0!(
        on_copy_sysinfo_all,
        "copy_sysinfo_all",
        "modeled_external_intent"
    );
    app.on_add_app_rule(move |pattern, profile, preset| {
        record_audit_callback(
            "add_app_rule",
            "fixture_mutation",
            format!("{} | {profile} | {preset}", pattern.as_str()),
        );
    });
    trace1!(on_remove_app_rule, "remove_app_rule", "fixture_mutation");
    trace2!(on_attr_edited, "attr_edited", "fixture_mutation");
    trace2!(
        on_firmware_profile_attr_edited,
        "firmware_profile_attr_edited",
        "fixture_mutation"
    );
    trace0!(
        on_apply_firmware_profile_attrs,
        "apply_firmware_profile_attrs",
        "modeled_external_intent"
    );
    trace0!(on_reset_changes, "reset_changes", "fixture_mutation");
    trace1!(on_apply_preset, "apply_preset", "modeled_external_intent");
    trace1!(
        on_apply_save_preset,
        "apply_save_preset",
        "modeled_external_intent"
    );
    trace1!(
        on_apply_stored_preset,
        "apply_stored_preset",
        "modeled_external_intent"
    );
    trace1!(on_preview_preset, "preview_preset", "fixture_mutation");
    trace1!(on_export_preset, "export_preset", "modeled_external_intent");
    trace0!(
        on_export_all_presets,
        "export_all_presets",
        "modeled_external_intent"
    );
    trace1!(on_delete_preset, "delete_preset", "fixture_mutation");
    trace1!(on_save_preset, "save_preset", "fixture_mutation");
    trace2!(on_create_preset, "create_preset", "fixture_mutation");
    trace2!(on_clone_preset, "clone_preset", "fixture_mutation");
    trace2!(on_rename_preset, "rename_preset", "fixture_mutation");
    trace2!(
        on_set_preset_tray_color,
        "set_preset_tray_color",
        "fixture_mutation"
    );
    trace1!(
        on_load_preset_source,
        "load_preset_source",
        "fixture_mutation"
    );
    trace0!(on_import_file, "import_file", "modeled_external_intent");
    trace0!(on_import_llt, "import_llt", "modeled_external_intent");

    let weak = app.as_weak();
    app.on_conflict_overwrite(move || {
        record_audit_callback("conflict_overwrite", "fixture_mutation", "{}".into());
        if let Some(app) = weak.upgrade() {
            app.set_conflict_shown(false);
        }
    });
    let weak = app.as_weak();
    app.on_conflict_rename(move || {
        record_audit_callback("conflict_rename", "fixture_mutation", "{}".into());
        if let Some(app) = weak.upgrade() {
            app.set_conflict_shown(false);
        }
    });
    let weak = app.as_weak();
    app.on_conflict_skip(move || {
        record_audit_callback("conflict_skip", "fixture_mutation", "{}".into());
        if let Some(app) = weak.upgrade() {
            app.set_conflict_shown(false);
        }
    });
    let weak = app.as_weak();
    app.on_install_update_now(move || {
        record_audit_callback("install_update_now", "modeled_external_intent", "{}".into());
        if let Some(app) = weak.upgrade() {
            app.set_install_update_shown(false);
        }
    });
    let weak = app.as_weak();
    app.on_install_update_later(move || {
        record_audit_callback("install_update_later", "fixture_mutation", "{}".into());
        if let Some(app) = weak.upgrade() {
            app.set_install_update_shown(false);
        }
    });
    let weak = app.as_weak();
    app.on_clamp_apply(move || {
        record_audit_callback("clamp_apply", "modeled_external_intent", "{}".into());
        if let Some(app) = weak.upgrade() {
            app.set_clamp_shown(false);
        }
    });
    let weak = app.as_weak();
    app.on_clamp_apply_save(move |name| {
        record_audit_callback(
            "clamp_apply_save",
            "modeled_external_intent",
            name.to_string(),
        );
        if let Some(app) = weak.upgrade() {
            app.set_clamp_shown(false);
        }
    });
    let weak = app.as_weak();
    app.on_clamp_cancel(move || {
        record_audit_callback("clamp_cancel", "fixture_mutation", "{}".into());
        if let Some(app) = weak.upgrade() {
            app.set_clamp_shown(false);
        }
    });
    trace0!(on_refresh_attrs, "refresh_attrs", "fixture_mutation");
    trace1!(
        on_set_update_check_interval,
        "set_update_check_interval",
        "fixture_mutation"
    );
    trace1!(
        on_set_dashboard_refresh_interval,
        "set_dashboard_refresh_interval",
        "fixture_mutation"
    );
    trace0!(on_check_updates, "check_updates", "modeled_external_intent");
    trace0!(on_apply_update, "apply_update", "modeled_external_intent");
    trace0!(
        on_open_tray_extension_page,
        "open_tray_extension_page",
        "modeled_external_intent"
    );
    let weak = app.as_weak();
    app.on_installer_close(move || {
        record_audit_callback("installer_close", "fixture_mutation", "{}".into());
        if let Some(app) = weak.upgrade() {
            app.set_installer_shown(false);
        }
    });
    trace0!(
        on_installer_restart_now,
        "installer_restart_now",
        "modeled_external_intent"
    );
    trace0!(
        on_installer_copy_log,
        "installer_copy_log",
        "modeled_external_intent"
    );
    trace0!(on_reboot_system, "reboot_system", "modeled_external_intent");
    trace0!(
        on_enable_discrete_graphics,
        "enable_discrete_graphics",
        "modeled_external_intent"
    );
    trace0!(
        on_deactivate_dgpu,
        "deactivate_dgpu",
        "modeled_external_intent"
    );
    trace1!(
        on_confirm_close_dgpu_consumer,
        "confirm_close_dgpu_consumer",
        "modeled_external_intent"
    );
    trace0!(
        on_confirm_close_all_dgpu_consumers,
        "confirm_close_all_dgpu_consumers",
        "modeled_external_intent"
    );
    trace1!(
        on_copy_dgpu_consumer_command,
        "copy_dgpu_consumer_command",
        "modeled_external_intent"
    );
    trace0!(on_set_fan_curve, "set_fan_curve", "modeled_external_intent");
    trace0!(on_reset_fan_curve, "reset_fan_curve", "fixture_mutation");
    trace2!(
        on_edit_fan_curve_point,
        "edit_fan_curve_point",
        "fixture_mutation"
    );
}

#[cfg(target_arch = "wasm32")]
thread_local! {
    static PREVIEW_APP: std::cell::RefCell<Option<slint::Weak<AppWindow>>> =
        const { std::cell::RefCell::new(None) };
    static AUDIT_TRACE: std::cell::RefCell<AuditTrace> =
        std::cell::RefCell::new(AuditTrace::default());
}

#[cfg(target_arch = "wasm32")]
const AUDIT_CALLBACKS: &[&str] = &[
    "set_page_hint",
    "open_logs",
    "copy_status",
    "copy_sysinfo_row",
    "copy_sysinfo_all",
    "set_profile",
    "set_theme",
    "set_tray_icon_style",
    "set_profile_on_ac",
    "set_preset_on_ac",
    "set_profile_on_battery",
    "set_preset_on_battery",
    "add_app_rule",
    "remove_app_rule",
    "attr_edited",
    "firmware_profile_attr_edited",
    "apply_firmware_profile_attrs",
    "reset_changes",
    "apply_preset",
    "apply_save_preset",
    "apply_stored_preset",
    "preview_preset",
    "export_preset",
    "export_all_presets",
    "delete_preset",
    "save_preset",
    "create_preset",
    "clone_preset",
    "rename_preset",
    "set_preset_tray_color",
    "load_preset_source",
    "import_file",
    "import_llt",
    "conflict_overwrite",
    "conflict_rename",
    "conflict_skip",
    "install_update_now",
    "install_update_later",
    "clamp_apply",
    "clamp_apply_save",
    "clamp_cancel",
    "set_conservation",
    "set_rapid_charge",
    "set_fn_lock",
    "set_usb_charging",
    "set_camera_privacy",
    "set_language",
    "set_autostart",
    "set_font_scale",
    "refresh_attrs",
    "set_nvidia_loaded",
    "set_nvidia_boot_blacklisted",
    "set_nvidia_framebuffer_boot_vga_only",
    "set_auto_update",
    "set_update_check_interval",
    "set_dashboard_refresh_interval",
    "check_updates",
    "apply_update",
    "open_tray_extension_page",
    "installer_close",
    "installer_restart_now",
    "installer_copy_log",
    "reboot_system",
    "set_gpu_mode",
    "enable_discrete_graphics",
    "deactivate_dgpu",
    "open_dgpu_consumers_dialog",
    "refresh_dgpu_consumers_dialog",
    "confirm_close_dgpu_consumer",
    "confirm_close_all_dgpu_consumers",
    "copy_dgpu_consumer_command",
    "set_fan_curve",
    "reset_fan_curve",
    "edit_fan_curve_point",
];

#[cfg(target_arch = "wasm32")]
const AUDIT_HELPERS: &[&str] = &[
    "navigate",
    "set_settings_tab",
    "set_graphics_recovery",
    "set_coverage_fixture",
    "set_modal_fixture",
    "set_dgpu_fixture",
    "close_dialogs",
];

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct AuditTrace {
    callback_count: u32,
    last_callback: String,
    last_intent: String,
    last_args: String,
    pending_page: i32,
    modal_fixture: String,
    modal_busy: bool,
    dgpu_fixture: String,
}

#[cfg(target_arch = "wasm32")]
fn record_audit_callback(callback: &str, intent: &str, args: String) {
    AUDIT_TRACE.with(|trace| {
        let mut trace = trace.borrow_mut();
        trace.callback_count += 1;
        trace.last_callback = callback.into();
        trace.last_intent = intent.into();
        trace.last_args = args;
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn record_audit_callback(_callback: &str, _intent: &str, _args: String) {}

#[cfg(target_arch = "wasm32")]
fn json_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for character in value.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            character if character.is_control() => {
                use std::fmt::Write as _;
                let _ = write!(quoted, "\\u{:04x}", character as u32);
            }
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(target_arch = "wasm32")]
fn accessible_role_name(role: AccessibleRole) -> &'static str {
    match role {
        AccessibleRole::Button => "button",
        AccessibleRole::Checkbox => "checkbox",
        AccessibleRole::Combobox => "combobox",
        AccessibleRole::List => "list",
        AccessibleRole::Slider => "slider",
        AccessibleRole::Spinbox => "spinbox",
        AccessibleRole::Tab => "tab",
        AccessibleRole::TabList => "tab-list",
        AccessibleRole::TextInput => "text-input",
        AccessibleRole::Switch => "switch",
        AccessibleRole::ListItem => "list-item",
        AccessibleRole::RadioButton => "radio-button",
        AccessibleRole::RadioGroup => "radio-group",
        AccessibleRole::ProgressIndicator => "progress-indicator",
        AccessibleRole::Region => "region",
        AccessibleRole::Navigation => "navigation",
        AccessibleRole::Main => "main",
        AccessibleRole::Form => "form",
        AccessibleRole::Groupbox => "groupbox",
        AccessibleRole::Image => "image",
        AccessibleRole::Text => "text",
        AccessibleRole::Table => "table",
        AccessibleRole::Tree => "tree",
        AccessibleRole::TabPanel => "tab-panel",
        AccessibleRole::Banner => "banner",
        AccessibleRole::Complementary => "complementary",
        AccessibleRole::ContentInfo => "content-info",
        AccessibleRole::Search => "search",
        AccessibleRole::None => "none",
        _ => "unknown",
    }
}

#[cfg(target_arch = "wasm32")]
fn control_elements(app: &AppWindow) -> Vec<ElementHandle> {
    ElementQuery::from_root(app)
        .match_predicate(|element| {
            let size = element.size();
            element
                .accessible_role()
                .is_some_and(|role| role != AccessibleRole::None)
                && (element
                    .accessible_label()
                    .is_some_and(|label| !label.is_empty())
                    || element.accessible_id().is_some_and(|id| !id.is_empty()))
                && size.width > 0.0
                && size.height > 0.0
        })
        .find_all()
}

#[cfg(target_arch = "wasm32")]
fn control_identity(element: &ElementHandle, index: usize) -> String {
    if let Some(id) = element.accessible_id().filter(|id| !id.is_empty()) {
        return format!("accessible-id:{}#{index}", id.as_str());
    }
    if let Some(id) = element.id().filter(|id| !id.is_empty()) {
        return format!("element-id:{}#{index}", id.as_str());
    }
    let role = element
        .accessible_role()
        .map(accessible_role_name)
        .unwrap_or("unknown");
    let label = element.accessible_label().unwrap_or_default();
    format!("role-label:{role}:{}:{index}", label.as_str())
}

#[cfg(target_arch = "wasm32")]
fn supports_accessible_value_write(element: &ElementHandle) -> bool {
    // `accessible-value` is descriptive for several Slint roles (notably a
    // combobox's selected label).  Advertising a setter there makes a no-op
    // look like a real user action in the browser audit.  Limit writable
    // values to roles whose production accessibility contract actually
    // accepts them.
    matches!(
        element.accessible_role(),
        Some(AccessibleRole::TextInput | AccessibleRole::Slider | AccessibleRole::Spinbox)
    ) && element.accessible_value().is_some()
}

#[cfg(target_arch = "wasm32")]
fn control_json(element: &ElementHandle, index: usize) -> String {
    let role = element
        .accessible_role()
        .map(accessible_role_name)
        .unwrap_or("unknown");
    let label = element.accessible_label().unwrap_or_default();
    let element_id = element.id().unwrap_or_default();
    let accessible_id = element.accessible_id().unwrap_or_default();
    let value = element.accessible_value();
    let position = element.absolute_position();
    let size = element.size();
    let default_action = matches!(
        element.accessible_role(),
        Some(
            AccessibleRole::Button
                | AccessibleRole::Checkbox
                | AccessibleRole::Combobox
                | AccessibleRole::Tab
                | AccessibleRole::Switch
                | AccessibleRole::ListItem
                | AccessibleRole::RadioButton
        )
    );
    format!(
        concat!(
            r#"{{"identity":{},"element_id":{},"accessible_id":{},"label":{},"role":{},"visible":true,"enabled":{},"value":{},"checked":{},"selected":{},"expanded":{},"actions":{{"default":{},"expand":{},"set_value":{},"increment":{},"decrement":{}}},"geometry":{{"x":{},"y":{},"width":{},"height":{}}}}}"#
        ),
        json_quote(&control_identity(element, index)),
        json_quote(element_id.as_str()),
        json_quote(accessible_id.as_str()),
        json_quote(label.as_str()),
        json_quote(role),
        element.accessible_enabled().unwrap_or(true),
        value
            .as_ref()
            .map(|value| json_quote(value.as_str()))
            .unwrap_or_else(|| "null".into()),
        element
            .accessible_checked()
            .map(|value| value.to_string())
            .unwrap_or_else(|| "null".into()),
        element
            .accessible_item_selected()
            .map(|value| value.to_string())
            .unwrap_or_else(|| "null".into()),
        element
            .accessible_expanded()
            .map(|value| value.to_string())
            .unwrap_or_else(|| "null".into()),
        default_action,
        element.accessible_expandable().unwrap_or(false),
        supports_accessible_value_write(element),
        matches!(
            element.accessible_role(),
            Some(AccessibleRole::Slider | AccessibleRole::Spinbox)
        ),
        matches!(
            element.accessible_role(),
            Some(AccessibleRole::Slider | AccessibleRole::Spinbox)
        ),
        position.x,
        position.y,
        size.width,
        size.height,
    )
}

#[cfg(target_arch = "wasm32")]
fn find_control(app: &AppWindow, identity: &str) -> Option<ElementHandle> {
    control_elements(app)
        .into_iter()
        .enumerate()
        .find_map(|(index, element)| {
            (control_identity(&element, index) == identity).then_some(element)
        })
}

#[cfg(target_arch = "wasm32")]
fn model_contains(model: &ModelRc<SharedString>, value: &str) -> bool {
    (0..model.row_count()).any(|row| model.row_data(row).is_some_and(|item| item == value))
}

#[cfg(target_arch = "wasm32")]
fn int_model_contains(model: &ModelRc<i32>, value: i32) -> bool {
    (0..model.row_count()).any(|row| model.row_data(row) == Some(value))
}

#[cfg(target_arch = "wasm32")]
fn reset_dgpu_confirmation_state(app: &AppWindow) {
    app.set_dgpu_pending_close_token("".into());
    app.set_dgpu_close_all_confirming(false);
}

#[cfg(target_arch = "wasm32")]
fn close_audit_dialogs(app: &AppWindow) -> Result<(), &'static str> {
    // Clear every higher-priority request first. A queued preset-leave dialog
    // is intentionally not rendered while another modal owns the slot, so its
    // real Cancel control becomes reachable only after the other requests are
    // dismissed.
    app.set_installer_shown(false);
    app.set_conflict_shown(false);
    app.set_clamp_shown(false);
    app.set_install_update_shown(false);
    app.set_dgpu_consumers_dialog_shown(false);
    // A busy preset-leave modal intentionally disables Cancel. Clear the
    // preview-only pending operation before asking its production Cancel
    // action to close the fixture, exactly as a real completion would.
    app.set_preset_leave_action_running(false);
    if app.get_preset_leave_dialog_visible() {
        let cancel_label = app.get_t().preset_cancel;
        let cancel = ElementHandle::find_by_accessible_label(app, cancel_label.as_str())
            .find(|element| {
                element.accessible_role() == Some(AccessibleRole::Button)
                    && element.accessible_enabled().unwrap_or(true)
            })
            .ok_or("preset-leave cancel control is not accessible")?;
        cancel.invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
    }
    app.set_dgpu_consumers_dialog_loading(false);
    app.set_dgpu_consumers_action_running(false);
    app.set_dgpu_expanded_command_token("".into());
    reset_dgpu_confirmation_state(app);
    AUDIT_TRACE.with(|trace| {
        let mut trace = trace.borrow_mut();
        trace.pending_page = -1;
        trace.modal_fixture.clear();
        trace.modal_busy = false;
        trace.dgpu_fixture.clear();
    });
    if app.get_preset_leave_dialog_visible()
        || app.get_conflict_shown()
        || app.get_clamp_shown()
        || app.get_install_update_shown()
        || app.get_installer_shown()
        || app.get_dgpu_consumers_dialog_shown()
    {
        return Err("one or more preview overlays remained visible after reset");
    }
    Ok(())
}

/// Restore the whole browser-only fixture rather than merely hiding overlays.
///
/// Semantic control tests intentionally exercise real controls, and several of
/// those controls mutate preview properties (for example the platform profile
/// selector).  A modal-only reset lets that mutation leak into the next
/// independent surface, which makes a later assertion test the previous
/// control rather than the requested fixture.  Keep the callback trace: it is
/// cumulative evidence for the real-control coverage run, while the fixture
/// itself must be deterministic for every surface.
#[cfg(target_arch = "wasm32")]
fn reset_mock_fixture(app: &AppWindow) -> Result<(), &'static str> {
    close_audit_dialogs(app)?;
    seed_mock_state(app);

    // `seed_mock_state` owns data models.  These are presentation-only inputs
    // that can be changed by an actual browser control but are not part of a
    // dense data model, so make their initial state explicit here as well.
    app.set_page(0);
    app.set_settings_active_tab(0);
    app.set_font_scale_index(2);
    app.set_text_scale(font_scale(2));
    app.set_theme_index(0);
    app.set_theme_scheme(0);
    app.set_tray_icon_style_index(0);
    app.set_tray_available(true);
    app.set_tray_missing_gnome(false);
    app.set_tray_warning("".into());
    app.set_auto_update(true);
    app.set_update_check_interval_min(1440);
    app.set_dashboard_refresh_interval_ms(2_000);
    app.set_rapid_charge(true);
    app.set_camera_privacy(false);
    app.set_hardware_sync_visible(false);
    app.set_hardware_sync_progress(0.0);
    app.set_hardware_sync_title("".into());
    app.set_hardware_sync_detail("".into());
    app.set_status_tone(0);
    app.set_status_text("".into());
    app.set_nvidia_boot_blacklisted(false);
    app.set_nvidia_framebuffer_boot_vga_only(false);
    app.set_firmware_profile_has_dirty(false);
    app.set_preset_live_dirty(false);
    app.set_preset_baseline_source("".into());
    app.set_preset_baseline_target("".into());
    app.set_has_dirty(false);
    app.set_has_writes(false);
    app.set_preset_applying(false);
    app.set_preset_leave_action_running(false);
    app.set_fan_curve_editing(false);
    app.set_fan_curve_dirty(false);
    app.set_fan_curve_previewing(false);
    app.set_fan_curve_applying(false);
    app.set_dgpu_consumers_scan_complete(true);
    app.set_dgpu_consumers_dialog_tab(0);
    app.set_dgpu_consumers_dialog_loading(false);
    app.set_dgpu_consumers_action_running(false);
    app.set_dgpu_expanded_command_token("".into());
    reset_dgpu_confirmation_state(app);
    // Rebuilding a localized selector model can publish its default row on a
    // later binding pass. Drain that pass before restoring the fixture's
    // advertised Custom profile, otherwise state and the rendered combobox
    // can describe different profiles in the next browser scenario.
    slint::platform::update_timers_and_animations();
    app.set_profile("custom".into());
    app.set_profile_index(3);
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn audit_lang(app: &AppWindow) -> Lang {
    if app.get_language_index() == 1 {
        Lang::En
    } else {
        Lang::Uk
    }
}

#[cfg(target_arch = "wasm32")]
fn set_modal_fixture(app: &AppWindow, kind: &str, variant: &str) -> Result<(), &'static str> {
    let lang = audit_lang(app);
    close_audit_dialogs(app)?;
    match kind {
        "conflict" => {
            app.set_conflict_message(localized_modal_copy(lang, "conflict").into());
            app.set_conflict_shown(true);
        }
        "clamp" => {
            app.set_clamp_preset_name(localized_modal_copy(lang, "clamp").into());
            app.set_clamp_shown(true);
        }
        "preset_leave" => {
            app.set_page(1);
            app.set_editor_preset_name(app.get_selected_preset_name());
            app.set_preset_applying(false);
            app.set_has_dirty(true);
            app.set_has_writes(variant == "both");
            let (name, index) = if app.get_selected_preset_index() == 1 {
                ("Gaming Maximum", 2)
            } else {
                ("Quiet Evening", 1)
            };
            app.invoke_request_preset_selection(name.into(), index);
            app.set_preset_leave_action_running(false);
            if variant == "apply" {
                app.set_has_dirty(false);
                app.set_has_writes(true);
            } else if variant == "busy" {
                app.set_preset_applying(true);
                app.set_preset_leave_action_running(true);
            } else if !matches!(variant, "save" | "both") {
                return Err("preset-leave variant must be save, apply, both or busy");
            }
        }
        "update" => {
            app.set_update_version(localized_modal_copy(lang, "update-version").into());
            app.set_update_published(localized_modal_copy(lang, "update-published").into());
            app.set_install_update_shown(true);
        }
        "installer" => set_installer_fixture(app, lang, variant)?,
        _ => return Err("modal kind must be conflict, clamp, preset_leave, update or installer"),
    }
    AUDIT_TRACE.with(|trace| {
        let mut trace = trace.borrow_mut();
        trace.modal_fixture = format!("{kind}:{variant}");
        trace.modal_busy = kind == "preset_leave" && variant == "busy";
    });
    Ok(())
}

/// Prepare a narrow, browser-only state that exposes a real production
/// control which would otherwise be conditional on a daemon event.  These
/// states never invoke a callback themselves: acceptance still has to happen
/// through an accessibility action on the rendered Slint control.
#[cfg(target_arch = "wasm32")]
fn set_coverage_fixture(app: &AppWindow, kind: &str) -> Result<(), &'static str> {
    close_audit_dialogs(app)?;
    app.set_status_text("".into());

    match kind {
        "startup-sync-start" => {
            app.set_page(0);
            app.set_hardware_sync_title(t!("status.hardware_sync_title").into_owned().into());
            app.set_hardware_sync_detail(t!("status.hardware_sync_probe").into_owned().into());
            app.set_hardware_sync_progress(0.1);
            app.set_hardware_sync_visible(true);
        }
        "startup-sync-mid-toast" => {
            app.set_page(0);
            app.set_hardware_sync_title(t!("status.hardware_sync_title").into_owned().into());
            app.set_hardware_sync_detail(t!("status.hardware_sync_tuning").into_owned().into());
            app.set_hardware_sync_progress(0.45);
            app.set_hardware_sync_visible(true);
            app.set_status_tone(2);
            app.set_status_text(
                match audit_lang(app) {
                    Lang::En => "A deterministic startup notice remains visible while hardware state is reconciled.",
                    Lang::Uk => "Детерміноване сповіщення запуску залишається видимим під час звіряння стану обладнання.",
                }
                .into(),
            );
        }
        "startup-sync-complete" => {
            app.set_page(0);
            app.set_hardware_sync_title(t!("status.hardware_sync_title").into_owned().into());
            app.set_hardware_sync_detail(t!("status.hardware_sync_complete").into_owned().into());
            app.set_hardware_sync_progress(1.0);
            app.set_hardware_sync_visible(true);
        }
        "performance-firmware" => {
            app.set_page(1);
            app.set_firmware_profile_has_dirty(true);
        }
        "performance-reset" => {
            app.set_page(1);
            app.set_has_dirty(true);
        }
        "performance-tray-warning" => {
            app.set_page(1);
            app.set_tray_available(false);
            app.set_tray_missing_gnome(true);
            app.set_tray_warning(localized_modal_copy(audit_lang(app), "tray-warning").into());
        }
        "graphics-actions" => {
            app.set_page(5);
            // Loading the driver, requesting a reboot and asking firmware to
            // power off the discrete adapter are independent visible routes.
            app.set_nvidia_loaded(false);
            app.set_nvidia_unload_blocked(false);
            app.set_dgpu_deactivation_supported(true);
            app.set_gpu_reboot_pending(true);
        }
        "dashboard-graphics-reboot" => {
            // Dashboard hosts its own production instance of the shared
            // GPU-mode selector. Keep this page-local fixture narrow so
            // browser acceptance cannot borrow the Graphics-page route.
            app.set_page(0);
            app.set_gpu_reboot_pending(true);
        }
        "graphics-unavailable" => {
            app.set_page(5);
            app.set_gpu_state_available(false);
            app.set_bridge_available(false);
            app.set_has_igpu(false);
            app.set_has_dgpu(false);
            app.set_has_nvidia_dgpu(false);
            app.set_nvidia_loaded(false);
            app.set_nvidia_unload_blocked(false);
            app.set_gpu_mode_options(ModelRc::new(VecModel::from(Vec::<i32>::new())));
            app.set_gpu_mode_option_icons(ModelRc::new(VecModel::from(Vec::<Image>::new())));
            app.set_gpu_advisories(ModelRc::new(VecModel::from(Vec::<NoticeEntry>::new())));
            app.set_has_dgpu_consumers(false);
            app.set_has_system_dgpu_consumers(false);
            app.set_dgpu_consumers_text("".into());
            app.set_system_dgpu_consumers_text("".into());
        }
        "graphics-no-dgpu" => {
            app.set_page(5);
            app.set_gpu_state_available(true);
            app.set_bridge_available(false);
            app.set_has_igpu(true);
            app.set_has_dgpu(false);
            app.set_has_nvidia_dgpu(false);
            app.set_nvidia_loaded(false);
            app.set_nvidia_unload_blocked(false);
            app.set_gpu_mode_options(ModelRc::new(VecModel::from(Vec::<i32>::new())));
            app.set_gpu_mode_option_icons(ModelRc::new(VecModel::from(Vec::<Image>::new())));
            app.set_gpu_advisories(ModelRc::new(VecModel::from(Vec::<NoticeEntry>::new())));
            app.set_has_dgpu_consumers(false);
            app.set_has_system_dgpu_consumers(false);
            app.set_dgpu_consumers_text("".into());
            app.set_system_dgpu_consumers_text("".into());
        }
        "graphics-no-nvidia" => {
            app.set_page(5);
            app.set_gpu_state_available(true);
            app.set_has_igpu(true);
            app.set_has_dgpu(true);
            app.set_has_nvidia_dgpu(false);
            app.set_nvidia_loaded(false);
            app.set_nvidia_unload_blocked(false);
            app.set_gpu_advisories(ModelRc::new(VecModel::from(Vec::<NoticeEntry>::new())));
            app.set_has_dgpu_consumers(false);
            app.set_has_system_dgpu_consumers(false);
            app.set_dgpu_consumers_text("".into());
            app.set_system_dgpu_consumers_text("".into());
        }
        "graphics-no-nvidia-blacklisted" => {
            app.set_page(5);
            app.set_gpu_state_available(true);
            app.set_has_igpu(true);
            app.set_has_dgpu(true);
            app.set_has_nvidia_dgpu(false);
            app.set_nvidia_loaded(false);
            app.set_nvidia_boot_blacklisted(true);
            app.set_nvidia_unload_blocked(false);
            app.set_dgpu_deactivation_supported(false);
            app.set_gpu_advisories(ModelRc::new(VecModel::from(Vec::<NoticeEntry>::new())));
            app.set_has_dgpu_consumers(false);
            app.set_has_system_dgpu_consumers(false);
            app.set_dgpu_consumers_text("".into());
            app.set_system_dgpu_consumers_text("".into());
        }
        "graphics-no-igpu-active" => {
            app.set_page(5);
            app.set_gpu_state_available(true);
            app.set_has_igpu(false);
            app.set_has_dgpu(true);
            app.set_has_nvidia_dgpu(true);
            app.set_nvidia_loaded(true);
            app.set_nvidia_boot_blacklisted(false);
            app.set_nvidia_unload_blocked(false);
            app.set_dgpu_deactivation_supported(true);
            app.set_gpu_mode(3);
            app.set_gpu_mode_index(3);
        }
        "graphics-switching" => {
            app.set_page(5);
            app.set_gpu_mode_switching(true);
            app.set_nvidia_switching(true);
            app.set_framebuffer_switching(true);
        }
        "dashboard-empty" => {
            app.set_page(0);
            app.set_gpus(ModelRc::new(VecModel::from(Vec::<GpuEntry>::new())));
            app.set_fans(ModelRc::new(VecModel::from(Vec::<FanEntry>::new())));
            app.set_storage(ModelRc::new(VecModel::from(Vec::<StorageEntry>::new())));
        }
        "dashboard-many" => {
            app.set_page(0);
            app.set_gpus(ModelRc::new(VecModel::from(vec![
                GpuEntry {
                    subtitle: "Integrated graphics".into(),
                    status: "Active · display owner".into(),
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
                    subtitle: "Discrete graphics adapter".into(),
                    status: "Active (D0)".into(),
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
                GpuEntry {
                    subtitle: "External graphics adapter with a long deterministic name".into(),
                    status: "Idle".into(),
                    active: false,
                    boot_vga: false,
                    freq: "0".into(),
                    util: "0".into(),
                    power: "0.0".into(),
                    temp: "39".into(),
                    vram_used: "0".into(),
                    vram_total: "8192".into(),
                    freq_frac: 0.0,
                    util_frac: 0.0,
                    temp_frac: 0.39,
                    vram_frac: 0.0,
                    power_frac: 0.0,
                    has_vram: true,
                },
            ])));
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
                FanEntry {
                    label: "Auxiliary 1".into(),
                    rpm: "1800".into(),
                    fraction: 0.36,
                },
                FanEntry {
                    label: "Auxiliary 2 with a long sensor name".into(),
                    rpm: "1750".into(),
                    fraction: 0.35,
                },
                FanEntry {
                    label: "Dock".into(),
                    rpm: "950".into(),
                    fraction: 0.19,
                },
            ])));
            app.set_storage(ModelRc::new(VecModel::from(vec![
                StorageEntry {
                    title: "System NVMe".into(),
                    temperature: "49".into(),
                    capacity: "1.3 TiB / 1.8 TiB".into(),
                    capacity_frac: 0.72,
                    read_rate: "312 MiB/s".into(),
                    write_rate: "28 MiB/s".into(),
                    utilization: "18".into(),
                    utilization_frac: 0.18,
                    temperature_frac: 0.49,
                },
                StorageEntry {
                    title: "Projects NVMe with a long deterministic model name".into(),
                    temperature: "46".into(),
                    capacity: "391 GiB / 954 GiB".into(),
                    capacity_frac: 0.41,
                    read_rate: "0 B/s".into(),
                    write_rate: "0 B/s".into(),
                    utilization: "0".into(),
                    utilization_frac: 0.0,
                    temperature_frac: 0.46,
                },
                StorageEntry {
                    title: "Games SSD".into(),
                    temperature: "44".into(),
                    capacity: "2.8 TiB / 3.6 TiB".into(),
                    capacity_frac: 0.78,
                    read_rate: "1.2 GiB/s".into(),
                    write_rate: "640 MiB/s".into(),
                    utilization: "73".into(),
                    utilization_frac: 0.73,
                    temperature_frac: 0.44,
                },
                StorageEntry {
                    title: "Archive SATA".into(),
                    temperature: "37".into(),
                    capacity: "7.1 TiB / 7.3 TiB".into(),
                    capacity_frac: 0.97,
                    read_rate: "84 MiB/s".into(),
                    write_rate: "12 MiB/s".into(),
                    utilization: "24".into(),
                    utilization_frac: 0.24,
                    temperature_frac: 0.37,
                },
                StorageEntry {
                    title: "Removable media".into(),
                    temperature: "—".into(),
                    capacity: "12 GiB / 29 GiB".into(),
                    capacity_frac: 0.41,
                    read_rate: "4 MiB/s".into(),
                    write_rate: "1 MiB/s".into(),
                    utilization: "7".into(),
                    utilization_frac: 0.07,
                    temperature_frac: 0.0,
                },
            ])));
        }
        "dashboard-camera-privacy-unsupported" => {
            app.set_page(0);
            app.set_has_camera_privacy(true);
            app.set_camera_privacy(false);
            app.set_camera_privacy_enabled(false);
        }
        "battery-absent" => {
            app.set_page(2);
            app.set_has_bat_power(false);
            app.set_has_system_power(false);
            app.set_has_rapid_charge(false);
        }
        "performance-empty-or-unsupported" => {
            app.set_page(1);
            app.set_presets(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
            app.set_preset_source_labels(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
            app.set_cpu_attrs(ModelRc::new(VecModel::from(Vec::<AttrRow>::new())));
            app.set_gpu_attrs(ModelRc::new(VecModel::from(Vec::<AttrRow>::new())));
            app.set_firmware_profile_attrs(ModelRc::new(VecModel::from(Vec::<AttrRow>::new())));
            app.set_fan_curve_points(ModelRc::new(VecModel::from(Vec::<FanCurvePoint>::new())));
            app.set_fan_curve_supported(false);
            app.set_custom_profile_available(false);
            app.set_active_preset_index(-1);
            app.set_selected_preset_index(-1);
            app.set_active_preset_name("".into());
            app.set_selected_preset_name("".into());
            app.set_editor_preset_name("".into());
        }
        "performance-fan-curve-non-custom-available"
        | "performance-fan-curve-non-custom-unavailable" => {
            app.set_page(1);
            app.set_profile("balanced".into());
            app.set_profile_index(1);
            app.set_fan_curve_supported(true);
            app.set_custom_profile_available(kind == "performance-fan-curve-non-custom-available");
            app.set_fan_curve_dirty(true);
        }
        "performance-no-presets" => {
            app.set_page(1);
            app.set_presets(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
            app.set_active_preset_index(-1);
            app.set_selected_preset_index(-1);
            app.set_active_preset_name("".into());
            app.set_selected_preset_name("".into());
            app.set_editor_preset_name("".into());
            app.set_preset_baseline_source("".into());
            app.set_preset_baseline_target("".into());
        }
        "settings-actions" => {
            app.set_page(3);
            app.set_update_available(true);
            app.set_update_version("v0.0.0-browser".into());
            app.set_update_published("browser fixture".into());
            app.set_tray_available(false);
            app.set_tray_missing_gnome(true);
            app.set_tray_warning("Browser fixture: StatusNotifier host unavailable.".into());
        }
        "settings-tray-unavailable-no-gnome" => {
            app.set_page(3);
            app.set_settings_active_tab(0);
            app.set_tray_available(false);
            app.set_tray_missing_gnome(false);
            app.set_tray_warning(
                match audit_lang(app) {
                    Lang::En => "No system tray host is available in this desktop session.",
                    Lang::Uk => "У цьому сеансі стільниці немає доступного вузла системного трея.",
                }
                .into(),
            );
        }
        "toast-copy" => {
            app.set_page(0);
            app.set_status_action_kind(0);
            app.set_status_text("Browser fixture: copy this status message.".into());
        }
        "toast-settings" => {
            app.set_page(0);
            app.set_status_action_kind(1);
            app.set_status_text("Browser fixture: an update is ready.".into());
        }
        _ => {
            return Err(
                "coverage fixture must be startup-sync-start, startup-sync-mid-toast, startup-sync-complete, performance-firmware, performance-reset, performance-tray-warning, performance-fan-curve-non-custom-available, performance-fan-curve-non-custom-unavailable, performance-no-presets, graphics-actions, dashboard-graphics-reboot, graphics-unavailable, graphics-no-dgpu, graphics-no-nvidia, graphics-no-nvidia-blacklisted, graphics-no-igpu-active, graphics-switching, dashboard-empty, dashboard-many, dashboard-camera-privacy-unsupported, battery-absent, performance-empty-or-unsupported, settings-actions, settings-tray-unavailable-no-gnome, toast-copy or toast-settings",
            );
        }
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn set_dgpu_fixture(app: &AppWindow, variant: &str) -> Result<(), &'static str> {
    let lang = audit_lang(app);
    let (user, system, scan_complete, action_running) = match variant {
        "empty" => (Vec::new(), Vec::new(), true, false),
        "incomplete" => (Vec::new(), Vec::new(), false, false),
        "action_running" | "populated" | "loading" => {
            let (user_name, system_reason, protection) = match lang {
                Lang::En => (
                    "Browser render worker with an intentionally long deterministic application name",
                    "Protected graphical-session component; process control is unavailable in the browser fixture.",
                    "The application boundary could not be verified safely, so this row is intentionally not actionable.",
                ),
                Lang::Uk => (
                    "Процес рендерингу браузера з навмисно довгою детермінованою назвою застосунку",
                    "Захищений компонент графічного сеансу; керування процесом недоступне в браузерному макеті.",
                    "Межу застосунку не вдалося безпечно перевірити, тому ця дія навмисно недоступна.",
                ),
            };
            (
                vec![
                    DgpuConsumerEntry {
                        token: "preview-browser-18421-933281".into(),
                        name: user_name.into(),
                        pid: 18_421,
                        executable: "/usr/lib/preview-browser/preview-browser".into(),
                        command: "/usr/lib/preview-browser/preview-browser --fixture-only --long-command-line=semantic-overflow-verification-without-process-access".into(),
                        has_command: true,
                        cgroup: "/user.slice/user-1000.slice/user@1000.service/app.slice/preview-browser.scope".into(),
                        holder_pids: "18421, 18503, 18519".into(),
                        open_nodes: "/dev/nvidiactl ×2\n/dev/nvidia0 ×1\n/dev/nvidia-uvm ×1".into(),
                        protection_reason: "".into(),
                        can_close: true,
                    },
                    DgpuConsumerEntry {
                        token: "preview-protected-24003-1182003".into(),
                        name: protection.into(),
                        pid: 24_003,
                        executable: "/usr/bin/fixture-worker".into(),
                        command: "".into(),
                        has_command: false,
                        cgroup: "/user.slice/user-1000.slice/user@1000.service/app.slice/fixture.scope".into(),
                        holder_pids: "24003".into(),
                        open_nodes: "/dev/nvidiactl ×1".into(),
                        protection_reason: protection.into(),
                        can_close: false,
                    },
                ],
                vec![
                    DgpuConsumerEntry {
                        token: "system-0".into(),
                        name: if lang == Lang::En {
                            "Wayland compositor"
                        } else {
                            "Композитор Wayland"
                        }
                        .into(),
                        pid: 0,
                        executable: "".into(),
                        command: "".into(),
                        has_command: false,
                        cgroup: "".into(),
                        holder_pids: "".into(),
                        open_nodes: "".into(),
                        protection_reason: system_reason.into(),
                        can_close: false,
                    },
                    DgpuConsumerEntry {
                        token: "system-1".into(),
                        name: if lang == Lang::En {
                            "Protected NVIDIA power service"
                        } else {
                            "Захищена служба живлення NVIDIA"
                        }
                        .into(),
                        pid: 0,
                        executable: "".into(),
                        command: "".into(),
                        has_command: false,
                        cgroup: "".into(),
                        holder_pids: "".into(),
                        open_nodes: "".into(),
                        protection_reason: system_reason.into(),
                        can_close: false,
                    },
                ],
                variant != "loading",
                variant == "action_running",
            )
        }
        _ => {
            return Err(
                "dGPU variant must be empty, incomplete, populated, loading or action_running",
            );
        }
    };
    app.set_page(5);
    app.set_dgpu_user_consumers(ModelRc::new(VecModel::from(user)));
    app.set_dgpu_system_consumers(ModelRc::new(VecModel::from(system)));
    app.set_has_dgpu_consumers(app.get_dgpu_user_consumers().row_count() > 0);
    app.set_has_system_dgpu_consumers(app.get_dgpu_system_consumers().row_count() > 0);
    app.set_dgpu_consumers_scan_complete(scan_complete);
    app.set_dgpu_consumers_action_running(action_running);
    app.set_dgpu_consumers_dialog_loading(variant == "loading");
    app.set_dgpu_consumers_dialog_shown(true);
    reset_dgpu_confirmation_state(app);
    AUDIT_TRACE.with(|trace| trace.borrow_mut().dgpu_fixture = variant.into());
    Ok(())
}

/// Dispatch one whitelisted browser audit action. Hardware/process confirmations
/// invoke the production callback but deliberately leave fixture state intact:
/// a browser preview must never pretend that the external action succeeded.
#[cfg(target_arch = "wasm32")]
fn dispatch_audit_action(
    app: &AppWindow,
    action: &str,
    value: i32,
    secondary_value: i32,
    enabled: bool,
    text: &str,
    secondary_text: &str,
) -> Result<(), &'static str> {
    match action {
        "navigate" if (0..=5).contains(&value) => {
            if app.get_page() == 1
                && app.get_preset_editor_ready()
                && (app.get_has_dirty() || app.get_has_writes())
            {
                AUDIT_TRACE.with(|trace| trace.borrow_mut().pending_page = value);
                let variant = if app.get_has_dirty() && app.get_has_writes() {
                    "both"
                } else if app.get_has_dirty() {
                    "save"
                } else {
                    "apply"
                };
                set_modal_fixture(app, "preset_leave", variant)?;
            } else {
                app.set_page(value);
            }
        }
        "navigate" => return Err("page must be in the production range 0..5"),
        "set_page_hint" => app.invoke_set_page_hint(value),
        "open_logs" => app.invoke_open_logs(),
        "copy_status" => app.invoke_copy_status(),
        "copy_sysinfo_row" => app.invoke_copy_sysinfo_row(text.into(), secondary_text.into()),
        "copy_sysinfo_all" => app.invoke_copy_sysinfo_all(),
        "set_profile" if model_contains(&app.get_choices(), text) => {
            app.invoke_set_profile(text.into())
        }
        "set_profile" => return Err("profile must be one of the advertised choices"),
        "set_theme" if (0..=2).contains(&value) => app.invoke_set_theme(value),
        "set_theme" => return Err("theme index must be 0, 1 or 2"),
        "set_tray_icon_style" if (0..=3).contains(&value) => app.invoke_set_tray_icon_style(value),
        "set_tray_icon_style" => return Err("tray icon index must be in 0..3"),
        "set_profile_on_ac"
            if (0..app.get_auto_profile_options().row_count() as i32).contains(&value) =>
        {
            app.invoke_set_profile_on_ac(value)
        }
        "set_profile_on_ac" => return Err("AC profile index is outside the advertised options"),
        "set_profile_on_battery"
            if (0..app.get_auto_profile_options().row_count() as i32).contains(&value) =>
        {
            app.invoke_set_profile_on_battery(value)
        }
        "set_profile_on_battery" => {
            return Err("battery profile index is outside the advertised options");
        }
        "set_preset_on_ac"
            if (0..app.get_automation_preset_options().row_count() as i32).contains(&value) =>
        {
            app.invoke_set_preset_on_ac(value)
        }
        "set_preset_on_ac" => return Err("AC preset index is outside the advertised options"),
        "set_preset_on_battery"
            if (0..app.get_automation_preset_options().row_count() as i32).contains(&value) =>
        {
            app.invoke_set_preset_on_battery(value)
        }
        "set_preset_on_battery" => {
            return Err("battery preset index is outside the advertised options");
        }
        "add_app_rule" => app.invoke_add_app_rule(text.into(), value, secondary_value),
        "remove_app_rule" => app.invoke_remove_app_rule(value),
        "attr_edited" => app.invoke_attr_edited(text.into(), value),
        "firmware_profile_attr_edited" => {
            app.invoke_firmware_profile_attr_edited(text.into(), value)
        }
        "apply_firmware_profile_attrs" => app.invoke_apply_firmware_profile_attrs(),
        "reset_changes" => app.invoke_reset_changes(),
        "apply_preset" => app.invoke_apply_preset(text.into()),
        "apply_save_preset" => app.invoke_apply_save_preset(text.into()),
        "apply_stored_preset" => app.invoke_apply_stored_preset(text.into()),
        "preview_preset" => app.invoke_preview_preset(text.into()),
        "export_preset" => app.invoke_export_preset(text.into()),
        "export_all_presets" => app.invoke_export_all_presets(),
        "delete_preset" => app.invoke_delete_preset(text.into()),
        "save_preset" => app.invoke_save_preset(text.into()),
        "create_preset" => app.invoke_create_preset(text.into(), value),
        "clone_preset" => app.invoke_clone_preset(text.into(), secondary_text.into()),
        "rename_preset" => app.invoke_rename_preset(text.into(), secondary_text.into()),
        "set_preset_tray_color" => {
            app.invoke_set_preset_tray_color(text.into(), secondary_text.into())
        }
        "load_preset_source" => app.invoke_load_preset_source(value),
        "import_file" => app.invoke_import_file(),
        "import_llt" => app.invoke_import_llt(),
        "conflict_overwrite" => app.invoke_conflict_overwrite(),
        "conflict_rename" => app.invoke_conflict_rename(),
        "conflict_skip" => app.invoke_conflict_skip(),
        "install_update_now" => app.invoke_install_update_now(),
        "install_update_later" => app.invoke_install_update_later(),
        "clamp_apply" => app.invoke_clamp_apply(),
        "clamp_apply_save" => app.invoke_clamp_apply_save(text.into()),
        "clamp_cancel" => app.invoke_clamp_cancel(),
        "set_settings_tab" if (0..=1).contains(&value) => {
            if app.get_page() != 3 {
                app.set_page(3);
            }
            app.set_settings_active_tab(value);
        }
        "set_settings_tab" => return Err("settings tab must be 0 or 1"),
        "set_autostart" => app.invoke_set_autostart(enabled),
        "set_auto_update" => app.invoke_set_auto_update(enabled),
        "set_conservation" => app.invoke_set_conservation(enabled),
        "set_rapid_charge" => app.invoke_set_rapid_charge(enabled),
        "set_fn_lock" => app.invoke_set_fn_lock(enabled),
        "set_usb_charging" => app.invoke_set_usb_charging(enabled),
        "set_camera_privacy" => app.invoke_set_camera_privacy(enabled),
        "set_language" if (1..=2).contains(&value) => app.invoke_set_language(value),
        "set_language" => return Err("language index must be 1 or 2"),
        "set_font_scale" if (0..=4).contains(&value) => app.invoke_set_font_scale(value),
        "set_font_scale" => return Err("font scale index must be in 0..4"),
        "refresh_attrs" => app.invoke_refresh_attrs(),
        "set_nvidia_loaded" => app.invoke_set_nvidia_loaded(enabled),
        "set_nvidia_boot_blacklisted" => app.invoke_set_nvidia_boot_blacklisted(enabled),
        "set_nvidia_framebuffer_boot_vga_only" => {
            app.invoke_set_nvidia_framebuffer_boot_vga_only(enabled)
        }
        "set_update_check_interval" if value > 0 => app.invoke_set_update_check_interval(value),
        "set_update_check_interval" => return Err("update interval must be positive"),
        "set_dashboard_refresh_interval" if value > 0 => {
            app.invoke_set_dashboard_refresh_interval(value)
        }
        "set_dashboard_refresh_interval" => return Err("refresh interval must be positive"),
        "check_updates" => app.invoke_check_updates(),
        "apply_update" => app.invoke_apply_update(),
        "open_tray_extension_page" => app.invoke_open_tray_extension_page(),
        "installer_close" => app.invoke_installer_close(),
        "installer_restart_now" => app.invoke_installer_restart_now(),
        "installer_copy_log" => app.invoke_installer_copy_log(),
        "reboot_system" => app.invoke_reboot_system(),
        "set_gpu_mode" if int_model_contains(&app.get_gpu_mode_options(), value) => {
            app.invoke_set_gpu_mode(value)
        }
        "set_gpu_mode" => return Err("GPU mode must be one of the advertised options"),
        "enable_discrete_graphics" => app.invoke_enable_discrete_graphics(),
        "deactivate_dgpu" => app.invoke_deactivate_dgpu(),
        "set_graphics_recovery" if (0..=2).contains(&value) => {
            app.set_page(5);
            app.set_can_enable_discrete_graphics(value != 0);
            app.set_discrete_graphics_enabling(value == 2);
        }
        "set_graphics_recovery" => return Err("recovery state must be 0, 1 or 2"),
        "set_coverage_fixture" => set_coverage_fixture(app, text)?,
        "open_dgpu_consumers_dialog" => {
            app.set_page(5);
            app.set_dgpu_consumers_dialog_shown(true);
            app.set_dgpu_consumers_dialog_loading(true);
            app.set_dgpu_consumers_dialog_tab(0);
            app.set_dgpu_expanded_command_token("".into());
            reset_dgpu_confirmation_state(app);
            app.invoke_open_dgpu_consumers_dialog();
        }
        "refresh_dgpu_consumers_dialog" if app.get_dgpu_consumers_dialog_shown() => {
            app.set_dgpu_consumers_dialog_loading(true);
            app.invoke_refresh_dgpu_consumers_dialog();
        }
        "refresh_dgpu_consumers_dialog" => return Err("GPU consumer dialog is closed"),
        "confirm_close_dgpu_consumer" => app.invoke_confirm_close_dgpu_consumer(text.into()),
        "confirm_close_all_dgpu_consumers" => app.invoke_confirm_close_all_dgpu_consumers(),
        "copy_dgpu_consumer_command" => app.invoke_copy_dgpu_consumer_command(text.into()),
        "set_fan_curve" => app.invoke_set_fan_curve(),
        "reset_fan_curve" => app.invoke_reset_fan_curve(),
        "edit_fan_curve_point" => app.invoke_edit_fan_curve_point(value, secondary_value),
        "set_modal_fixture" => set_modal_fixture(app, text, secondary_text)?,
        "set_dgpu_fixture" => set_dgpu_fixture(app, text)?,
        "close_dialogs" => close_audit_dialogs(app)?,
        _ => return Err("unknown audit action"),
    }
    // Callback trace is recorded exclusively by the AppWindow's on_* handlers.
    // A direct Rust invocation is legacy fixture setup and is never evidence
    // that an accessible production control was activated.
    slint::platform::update_timers_and_animations();
    app.window().request_redraw();
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn audit_pages_json(app: &AppWindow) -> String {
    format!(
        concat!(
            r#"{{"dashboard":{{"layout_ok":{},"horizontal_overflow":{},"content":{{"width":{},"height":{}}},"viewport":{{"width":{},"height":{}}}}},"performance":{{"layout_ok":{},"horizontal_overflow":{},"content":{{"width":{},"height":{}}},"viewport":{{"width":{},"height":{}}},"toolbar":{{"width":{},"combo_width":{},"combo_min_width":{},"more_right":{},"edit_x":{},"edit_width":{},"edit_right":{}}}}},"battery":{{"layout_ok":{},"horizontal_overflow":{},"content":{{"width":{},"height":{}}},"viewport":{{"width":{},"height":{}}}}},"settings":{{"layout_ok":{},"horizontal_overflow":{},"content":{{"width":{},"height":{}}},"viewport":{{"width":{},"height":{}}}}},"system":{{"layout_ok":{},"horizontal_overflow":{},"content":{{"width":{},"height":{}}},"viewport":{{"width":{},"height":{}}}}},"graphics":{{"layout_ok":{},"horizontal_overflow":{},"content":{{"width":{},"height":{}}},"viewport":{{"width":{},"height":{}}}}}}}"#
        ),
        app.get_dashboard_layout_ok(),
        app.get_dashboard_horizontal_overflow(),
        app.get_dashboard_content_width(),
        app.get_dashboard_content_height(),
        app.get_dashboard_viewport_width(),
        app.get_dashboard_viewport_height(),
        app.get_performance_layout_ok(),
        app.get_performance_horizontal_overflow(),
        app.get_performance_content_width(),
        app.get_performance_content_height(),
        app.get_performance_viewport_width(),
        app.get_performance_viewport_height(),
        app.get_performance_toolbar_width(),
        app.get_performance_toolbar_combo_width(),
        app.get_performance_toolbar_combo_min_width(),
        app.get_performance_toolbar_more_right(),
        app.get_performance_toolbar_edit_x(),
        app.get_performance_toolbar_edit_width(),
        app.get_performance_toolbar_edit_right(),
        app.get_battery_layout_ok(),
        app.get_battery_horizontal_overflow(),
        app.get_battery_content_width(),
        app.get_battery_content_height(),
        app.get_battery_viewport_width(),
        app.get_battery_viewport_height(),
        app.get_settings_layout_ok(),
        app.get_settings_horizontal_overflow(),
        app.get_settings_content_width(),
        app.get_settings_content_height(),
        app.get_settings_viewport_width(),
        app.get_settings_viewport_height(),
        app.get_system_layout_ok(),
        app.get_system_horizontal_overflow(),
        app.get_system_content_width(),
        app.get_system_content_height(),
        app.get_system_viewport_width(),
        app.get_system_viewport_height(),
        app.get_graphics_layout_ok(),
        app.get_graphics_horizontal_overflow(),
        app.get_graphics_content_width(),
        app.get_graphics_content_height(),
        app.get_graphics_viewport_width(),
        app.get_graphics_viewport_height(),
    )
}

#[cfg(target_arch = "wasm32")]
fn audit_dialog_text_metrics_json(app: &AppWindow) -> String {
    fn metric(width: f32, preferred_width: f32, height: f32, preferred_height: f32) -> String {
        format!(
            r#"{{"width":{},"preferred_width":{},"height":{},"preferred_height":{}}}"#,
            width, preferred_width, height, preferred_height,
        )
    }

    format!(
        r#"{{"update":{{"body":{{"viewport_width":{},"content_width":{}}},"update_label":{},"version_label":{},"published_label":{}}},"installer":{{"body":{{"viewport_width":{},"content_width":{}}},"title":{},"step_counter":{},"current_step":{},"log_tail_label":{}}}}}"#,
        app.get_update_dialog_body_viewport_width(),
        app.get_update_dialog_body_content_width(),
        metric(
            app.get_update_dialog_update_label_width(),
            app.get_update_dialog_update_label_preferred_width(),
            app.get_update_dialog_update_label_height(),
            app.get_update_dialog_update_label_preferred_height(),
        ),
        metric(
            app.get_update_dialog_version_label_width(),
            app.get_update_dialog_version_label_preferred_width(),
            app.get_update_dialog_version_label_height(),
            app.get_update_dialog_version_label_preferred_height(),
        ),
        metric(
            app.get_update_dialog_published_label_width(),
            app.get_update_dialog_published_label_preferred_width(),
            app.get_update_dialog_published_label_height(),
            app.get_update_dialog_published_label_preferred_height(),
        ),
        app.get_installer_dialog_body_viewport_width(),
        app.get_installer_dialog_body_content_width(),
        metric(
            app.get_installer_dialog_title_width(),
            app.get_installer_dialog_title_preferred_width(),
            app.get_installer_dialog_title_height(),
            app.get_installer_dialog_title_preferred_height(),
        ),
        metric(
            app.get_installer_dialog_step_counter_width(),
            app.get_installer_dialog_step_counter_preferred_width(),
            app.get_installer_dialog_step_counter_height(),
            app.get_installer_dialog_step_counter_preferred_height(),
        ),
        metric(
            app.get_installer_dialog_current_step_width(),
            app.get_installer_dialog_current_step_preferred_width(),
            app.get_installer_dialog_current_step_height(),
            app.get_installer_dialog_current_step_preferred_height(),
        ),
        metric(
            app.get_installer_dialog_log_tail_label_width(),
            app.get_installer_dialog_log_tail_label_preferred_width(),
            app.get_installer_dialog_log_tail_label_height(),
            app.get_installer_dialog_log_tail_label_preferred_height(),
        ),
    )
}

#[cfg(target_arch = "wasm32")]
fn audit_dialogs_layout_json(app: &AppWindow) -> String {
    fn probe(
        layout_ok: bool,
        action_layout_ok: bool,
        action_labels_fit: bool,
        text_layout_ok: bool,
        actions_stacked: bool,
        frame_width: f32,
        frame_height: f32,
    ) -> String {
        format!(
            r#"{{"layout_ok":{},"action_layout_ok":{},"action_labels_fit":{},"text_layout_ok":{},"actions_stacked":{},"frame":{{"width":{},"height":{}}}}}"#,
            layout_ok,
            action_layout_ok,
            action_labels_fit,
            text_layout_ok,
            actions_stacked,
            frame_width,
            frame_height,
        )
    }
    format!(
        r#"{{"conflict":{},"clamp":{},"preset_leave":{},"update":{},"installer":{},"dgpu":{{"layout_ok":{},"action_layout_ok":{},"action_labels_fit":{},"text_layout_ok":{},"actions_stacked":{},"tabs_layout_ok":{},"frame":{{"width":{},"height":{}}}}},"text_metrics":{}}}"#,
        probe(
            app.get_conflict_dialog_layout_ok(),
            app.get_conflict_dialog_action_layout_ok(),
            app.get_conflict_dialog_action_labels_fit(),
            app.get_conflict_dialog_text_layout_ok(),
            app.get_conflict_dialog_actions_stacked(),
            app.get_conflict_dialog_frame_width(),
            app.get_conflict_dialog_frame_height(),
        ),
        probe(
            app.get_clamp_dialog_layout_ok(),
            app.get_clamp_dialog_action_layout_ok(),
            app.get_clamp_dialog_action_labels_fit(),
            app.get_clamp_dialog_text_layout_ok(),
            app.get_clamp_dialog_actions_stacked(),
            app.get_clamp_dialog_frame_width(),
            app.get_clamp_dialog_frame_height(),
        ),
        probe(
            app.get_preset_leave_dialog_layout_ok(),
            app.get_preset_leave_dialog_action_layout_ok(),
            app.get_preset_leave_dialog_action_labels_fit(),
            app.get_preset_leave_dialog_text_layout_ok(),
            app.get_preset_leave_dialog_actions_stacked(),
            app.get_preset_leave_dialog_frame_width(),
            app.get_preset_leave_dialog_frame_height(),
        ),
        probe(
            app.get_update_dialog_layout_ok(),
            app.get_update_dialog_action_layout_ok(),
            app.get_update_dialog_action_labels_fit(),
            app.get_update_dialog_text_layout_ok(),
            app.get_update_dialog_actions_stacked(),
            app.get_update_dialog_frame_width(),
            app.get_update_dialog_frame_height(),
        ),
        probe(
            app.get_installer_dialog_layout_ok(),
            app.get_installer_dialog_action_layout_ok(),
            app.get_installer_dialog_action_labels_fit(),
            app.get_installer_dialog_text_layout_ok(),
            app.get_installer_dialog_actions_stacked(),
            app.get_installer_dialog_frame_width(),
            app.get_installer_dialog_frame_height(),
        ),
        app.get_dgpu_dialog_layout_ok(),
        app.get_dgpu_dialog_action_layout_ok(),
        app.get_dgpu_dialog_action_labels_fit(),
        app.get_dgpu_dialog_text_layout_ok(),
        app.get_dgpu_dialog_actions_stacked(),
        app.get_dgpu_dialog_tabs_layout_ok(),
        app.get_dgpu_dialog_frame_width(),
        app.get_dgpu_dialog_frame_height(),
        audit_dialog_text_metrics_json(app),
    )
}

#[cfg(target_arch = "wasm32")]
fn audit_trace_json() -> String {
    AUDIT_TRACE.with(|trace| {
        let trace = trace.borrow();
        format!(
            r#"{{"callback_count":{},"last_callback":{},"last_intent":{},"last_args":{},"pending_page":{},"modal_fixture":{},"modal_busy":{},"dgpu_fixture":{}}}"#,
            trace.callback_count,
            json_quote(&trace.last_callback),
            json_quote(&trace.last_intent),
            if trace.last_args.is_empty() {
                "null".into()
            } else {
                json_quote(&trace.last_args)
            },
            trace.pending_page,
            json_quote(&trace.modal_fixture),
            trace.modal_busy,
            json_quote(&trace.dgpu_fixture),
        )
    })
}

#[cfg(target_arch = "wasm32")]
fn audit_action_state_json(app: &AppWindow) -> String {
    let audit = audit_trace_json();
    format!(
        concat!(
            r#"{{"page":{},"profile":{},"profile_index":{},"selected_preset":{{"name":{},"index":{}}},"profile_on_ac":{},"preset_on_ac":{},"profile_on_battery":{},"preset_on_battery":{},"settings_tab":{},"switches":{{"autostart":{},"auto_update":{},"conservation":{},"rapid_charge":{},"fn_lock":{},"usb_charging":{},"camera_privacy":{},"nvidia_loaded":{},"nvidia_boot_blacklisted":{},"framebuffer_boot_vga_only":{}}},"hardware_sync":{{"visible":{},"progress":{},"title":{},"detail":{},"status_text":{}}},"performance":{{"fan_curve_supported":{},"custom_profile_available":{},"custom_profile_active":{},"fan_curve_dirty":{},"preset_count":{}}},"tray":{{"available":{},"missing_gnome":{},"warning":{}}},"graphics":{{"gpu_mode":{},"has_igpu":{},"has_nvidia_dgpu":{},"nvidia_boot_blacklisted":{},"dgpu_deactivation_supported":{},"recovery_required":{},"recovery_enabling":{}}},"dgpu_dialog":{{"visible":{},"tab":{},"loading":{},"scan_complete":{},"action_running":{},"user_count":{},"system_count":{},"expanded_token":{},"pending_close_token":{},"close_all_confirming":{}}},"dialogs":{{"preset_leave":{},"conflict":{},"conflict_message":{},"clamp":{},"clamp_name":{},"update":{},"update_version":{},"update_published":{},"installer":{},"installer_step":{},"installer_finished":{},"installer_ok":{},"installer_warning":{},"installer_reboot_required":{},"installer_label":{},"installer_log_chars":{},"installer_log":{{"viewport_y":{},"bottom_y":{},"following":{}}}}},"layout":{{"dashboard":{},"performance":{},"settings":{},"dialogs":{}}},"pages":{},"dialogs_layout":{},"audit":{}}}"#
        ),
        app.get_page(),
        json_quote(app.get_profile().as_str()),
        app.get_profile_index(),
        json_quote(app.get_selected_preset_name().as_str()),
        app.get_selected_preset_index(),
        app.get_profile_on_ac_index(),
        app.get_preset_on_ac_index(),
        app.get_profile_on_battery_index(),
        app.get_preset_on_battery_index(),
        app.get_settings_active_tab(),
        app.get_autostart(),
        app.get_auto_update(),
        app.get_conservation(),
        app.get_rapid_charge(),
        app.get_fn_lock(),
        app.get_usb_charging(),
        app.get_camera_privacy(),
        app.get_nvidia_loaded(),
        app.get_nvidia_boot_blacklisted(),
        app.get_nvidia_framebuffer_boot_vga_only(),
        app.get_hardware_sync_visible(),
        app.get_hardware_sync_progress(),
        json_quote(app.get_hardware_sync_title().as_str()),
        json_quote(app.get_hardware_sync_detail().as_str()),
        json_quote(app.get_status_text().as_str()),
        app.get_fan_curve_supported(),
        app.get_custom_profile_available(),
        app.get_profile().as_str() == "custom",
        app.get_fan_curve_dirty(),
        app.get_presets().row_count(),
        app.get_tray_available(),
        app.get_tray_missing_gnome(),
        json_quote(app.get_tray_warning().as_str()),
        app.get_gpu_mode(),
        app.get_has_igpu(),
        app.get_has_nvidia_dgpu(),
        app.get_nvidia_boot_blacklisted(),
        app.get_dgpu_deactivation_supported(),
        app.get_can_enable_discrete_graphics(),
        app.get_discrete_graphics_enabling(),
        app.get_dgpu_consumers_dialog_shown(),
        app.get_dgpu_consumers_dialog_tab(),
        app.get_dgpu_consumers_dialog_loading(),
        app.get_dgpu_consumers_scan_complete(),
        app.get_dgpu_consumers_action_running(),
        app.get_dgpu_user_consumers().row_count(),
        app.get_dgpu_system_consumers().row_count(),
        json_quote(app.get_dgpu_expanded_command_token().as_str()),
        json_quote(app.get_dgpu_pending_close_token().as_str()),
        app.get_dgpu_close_all_confirming(),
        app.get_preset_leave_dialog_visible(),
        app.get_conflict_shown(),
        json_quote(app.get_conflict_message().as_str()),
        app.get_clamp_shown(),
        json_quote(app.get_clamp_preset_name().as_str()),
        app.get_install_update_shown(),
        json_quote(app.get_update_version().as_str()),
        json_quote(app.get_update_published().as_str()),
        app.get_installer_shown(),
        app.get_installer_step(),
        app.get_installer_finished(),
        app.get_installer_ok(),
        app.get_installer_warning(),
        app.get_installer_reboot_required(),
        json_quote(app.get_installer_step_label().as_str()),
        app.get_installer_log().chars().count(),
        app.get_installer_log_viewport_y(),
        app.get_installer_log_bottom_y(),
        app.get_installer_log_is_following(),
        app.get_dashboard_action_layout_ok(),
        app.get_performance_preset_layout_ok(),
        app.get_settings_tab_layout_ok(),
        app.get_preset_dialog_layout_ok(),
        audit_pages_json(app),
        audit_dialogs_layout_json(app),
        audit,
    )
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_actions_json() -> String {
    let actions = AUDIT_CALLBACKS.iter().chain(AUDIT_HELPERS.iter());
    format!(
        "[{}]",
        actions
            .map(|action| json_quote(action))
            .collect::<Vec<_>>()
            .join(",")
    )
}

/// Coordinate-free access to the production Slint item tree. Unlike the
/// legacy callback dispatcher, this uses the control's real accessibility
/// action and therefore cannot report a callback merely because Rust invoked
/// it directly.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_control_capabilities_json() -> String {
    r#"{"available":true,"backend":"i-slint-backend-testing::ElementHandle","debug_info":true,"coordinate_free":true,"actual_control_actions":true,"forced_disabled_actual_control_actions":true,"dom_aria":false,"legacy_action_api":"synthetic_callback_dispatch_only","capability_gap":null}"#.into()
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_controls_json() -> String {
    PREVIEW_APP.with(|slot| {
        let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) else {
            return r#"{"available":false,"error":"preview is not ready","controls":[]}"#.into();
        };
        let controls = control_elements(&app)
            .iter()
            .enumerate()
            .map(|(index, element)| control_json(element, index))
            .collect::<Vec<_>>();
        format!(
            r#"{{"available":true,"identity_scope":{{"page":{},"language_index":{}}},"visibility_filter":"active_item_tree_and_positive_geometry","controls":[{}]}}"#,
            app.get_page(),
            app.get_language_index(),
            controls.join(","),
        )
    })
}

#[cfg(target_arch = "wasm32")]
fn invoke_control_accessible_action(
    control: &ElementHandle,
    action: &str,
    value: String,
) -> Result<(), &'static str> {
    match action {
        "default"
            if matches!(
                control.accessible_role(),
                Some(
                    AccessibleRole::Button
                        | AccessibleRole::Checkbox
                        | AccessibleRole::Combobox
                        | AccessibleRole::Tab
                        | AccessibleRole::Switch
                        | AccessibleRole::ListItem
                        | AccessibleRole::RadioButton
                )
            ) =>
        {
            control.invoke_accessible_default_action();
            Ok(())
        }
        "expand" if control.accessible_expandable().unwrap_or(false) => {
            control.invoke_accessible_expand_action();
            Ok(())
        }
        "set_value" if supports_accessible_value_write(control) => {
            control.set_accessible_value(value);
            Ok(())
        }
        "increment"
            if matches!(
                control.accessible_role(),
                Some(AccessibleRole::Slider | AccessibleRole::Spinbox)
            ) =>
        {
            control.invoke_accessible_increment_action();
            Ok(())
        }
        "decrement"
            if matches!(
                control.accessible_role(),
                Some(AccessibleRole::Slider | AccessibleRole::Spinbox)
            ) =>
        {
            control.invoke_accessible_decrement_action();
            Ok(())
        }
        "default" => Err("control role does not advertise a default action"),
        "expand" => Err("control is not expandable"),
        "set_value" => Err("control does not expose a writable accessible value"),
        "increment" | "decrement" => Err("control is not a slider or spinbox"),
        _ => Err("action must be default, expand, set_value, increment or decrement"),
    }
}

#[cfg(target_arch = "wasm32")]
fn audit_control_action_json_impl(
    identity: String,
    action: String,
    value: String,
    force_disabled: bool,
) -> String {
    PREVIEW_APP.with(|slot| {
        let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) else {
            return format!(
                r#"{{"ok":false,"identity":{},"action":{},"error":"preview is not ready"}}"#,
                json_quote(&identity),
                json_quote(&action),
            );
        };
        let Some(control) = find_control(&app, &identity) else {
            return format!(
                r#"{{"ok":false,"identity":{},"action":{},"error":"control identity is not visible in the current Slint tree"}}"#,
                json_quote(&identity),
                json_quote(&action),
            );
        };
        let enabled = control.accessible_enabled().unwrap_or(true);
        if !force_disabled && !enabled {
            return format!(
                r#"{{"ok":false,"identity":{},"action":{},"error":"control is disabled"}}"#,
                json_quote(&identity),
                json_quote(&action),
            );
        }
        if force_disabled && enabled {
            return format!(
                r#"{{"ok":false,"identity":{},"action":{},"error":"forced action requires a disabled control"}}"#,
                json_quote(&identity),
                json_quote(&action),
            );
        }
        let before = audit_action_state_json(&app);
        let trace_before = audit_trace_json();
        let result = invoke_control_accessible_action(&control, action.as_str(), value);
        if let Err(error) = result {
            return format!(
                r#"{{"ok":false,"identity":{},"action":{},"error":{}}}"#,
                json_quote(&identity),
                json_quote(&action),
                json_quote(error),
            );
        }
        slint::platform::update_timers_and_animations();
        app.window().request_redraw();
        let after = audit_action_state_json(&app);
        let trace_after = audit_trace_json();
        let dispatch = if force_disabled {
            "forced_actual_accessible_control_action"
        } else {
            "actual_accessible_control_action"
        };
        format!(
            r#"{{"ok":true,"identity":{},"action":{},"dispatch":{},"state_changed":{},"callback_trace":{{"before":{},"after":{}}},"before":{},"after":{}}}"#,
            json_quote(&identity),
            json_quote(&action),
            json_quote(dispatch),
            before != after,
            trace_before,
            trace_after,
            before,
            after,
        )
    })
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_control_action_json(identity: String, action: String, value: String) -> String {
    audit_control_action_json_impl(identity, action, value, false)
}

/// Audit-only escape hatch for proving that product-side modal guards suppress
/// callbacks even when the testing backend invokes an action on a disabled
/// item. This bypasses only the bridge's enabled-state rejection.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_force_disabled_control_action_json(
    identity: String,
    action: String,
    value: String,
) -> String {
    audit_control_action_json_impl(identity, action, value, true)
}

#[cfg(target_arch = "wasm32")]
fn audit_case_args(callback: &str) -> (i32, i32, bool, &'static str, &'static str) {
    match callback {
        "set_profile" => (0, 0, false, "custom", ""),
        "copy_sysinfo_row" => (0, 0, false, "Model", "Legionix deterministic fixture"),
        "set_theme"
        | "set_tray_icon_style"
        | "set_profile_on_ac"
        | "set_preset_on_ac"
        | "set_profile_on_battery"
        | "set_preset_on_battery"
        | "load_preset_source"
        | "set_language"
        | "set_font_scale"
        | "set_gpu_mode" => (1, 0, false, "", ""),
        "add_app_rule" => (2, 0, false, "fixture-game", ""),
        "remove_app_rule" => (0, 0, false, "", ""),
        "attr_edited" => (72, 0, false, "ppt_pl1_spl", ""),
        "firmware_profile_attr_edited" => (82, 0, false, "01010300", ""),
        "apply_preset"
        | "apply_save_preset"
        | "apply_stored_preset"
        | "preview_preset"
        | "export_preset"
        | "delete_preset"
        | "save_preset"
        | "clamp_apply_save" => (0, 0, false, "perf opt", ""),
        "create_preset" => (0, 0, false, "Deterministic new preset", ""),
        "clone_preset" => (0, 0, false, "perf opt", "Deterministic clone"),
        "rename_preset" => (0, 0, false, "perf opt", "Deterministic renamed preset"),
        "set_preset_tray_color" => (0, 0, false, "perf opt", "#7c5cff"),
        "set_conservation"
        | "set_rapid_charge"
        | "set_fn_lock"
        | "set_usb_charging"
        | "set_camera_privacy"
        | "set_autostart"
        | "set_nvidia_loaded"
        | "set_nvidia_boot_blacklisted"
        | "set_nvidia_framebuffer_boot_vga_only"
        | "set_auto_update" => (0, 0, true, "", ""),
        "set_update_check_interval" => (1440, 0, false, "", ""),
        "set_dashboard_refresh_interval" => (2000, 0, false, "", ""),
        "confirm_close_dgpu_consumer" => (0, 0, false, "preview-browser-18421-933281", ""),
        "copy_dgpu_consumer_command" => (0, 0, false, "/usr/bin/fixture --safe", ""),
        "edit_fan_curve_point" => (0, 7, false, "", ""),
        _ => (0, 0, false, "", ""),
    }
}

#[cfg(target_arch = "wasm32")]
fn audit_case_setup(callback: &str) -> &'static str {
    match callback {
        "conflict_overwrite" | "conflict_rename" | "conflict_skip" => {
            r#"[{"action":"set_modal_fixture","args":{"text":"conflict","secondaryText":"default"}}]"#
        }
        "install_update_now" | "install_update_later" => {
            r#"[{"action":"set_modal_fixture","args":{"text":"update","secondaryText":"default"}}]"#
        }
        "clamp_apply" | "clamp_apply_save" | "clamp_cancel" => {
            r#"[{"action":"set_modal_fixture","args":{"text":"clamp","secondaryText":"default"}}]"#
        }
        "installer_close" | "installer_copy_log" => {
            r#"[{"action":"set_modal_fixture","args":{"text":"installer","secondaryText":"success"}}]"#
        }
        "installer_restart_now" => {
            r#"[{"action":"set_modal_fixture","args":{"text":"installer","secondaryText":"reboot"}}]"#
        }
        "refresh_dgpu_consumers_dialog"
        | "confirm_close_dgpu_consumer"
        | "confirm_close_all_dgpu_consumers"
        | "copy_dgpu_consumer_command" => {
            r#"[{"action":"set_dgpu_fixture","args":{"text":"populated"}}]"#
        }
        _ => "[]",
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_cases_json() -> String {
    let mut cases = Vec::new();
    for callback in AUDIT_CALLBACKS {
        let (value, secondary_value, enabled, text, secondary_text) = audit_case_args(callback);
        let intent = if matches!(
            *callback,
            "open_logs"
                | "copy_status"
                | "copy_sysinfo_row"
                | "copy_sysinfo_all"
                | "export_preset"
                | "export_all_presets"
                | "import_file"
                | "import_llt"
                | "install_update_now"
                | "check_updates"
                | "apply_update"
                | "open_tray_extension_page"
                | "installer_restart_now"
                | "installer_copy_log"
                | "reboot_system"
                | "enable_discrete_graphics"
                | "deactivate_dgpu"
                | "confirm_close_dgpu_consumer"
                | "confirm_close_all_dgpu_consumers"
                | "copy_dgpu_consumer_command"
                | "set_fan_curve"
        ) {
            "modeled_external_intent"
        } else {
            "fixture_mutation"
        };
        cases.push(format!(
            concat!(
                r#"{{"id":"callback.{}","coverage":["callback","{}"],"setup":{},"action":"{}","args":{{"value":{},"secondaryValue":{},"enabled":{},"text":{},"secondaryText":{}}},"expect":{{"ok":true,"callback":"{}","intent":"{}","statePath":"audit.last_callback","equals":"{}"}}}}"#
            ),
            callback,
            intent,
            audit_case_setup(callback),
            callback,
            value,
            secondary_value,
            enabled,
            json_quote(text),
            json_quote(secondary_text),
            callback,
            intent,
            callback,
        ));
    }
    let scenarios = [
        (
            "scenario.navigation.clean",
            "navigation",
            "navigate",
            5,
            "",
            "",
            "page",
            "5",
        ),
        (
            "scenario.navigation.dirty_guard",
            "navigation",
            "navigate",
            5,
            "",
            "",
            "audit.pending_page",
            "5",
        ),
        (
            "scenario.settings.appearance_tab",
            "navigation",
            "set_settings_tab",
            1,
            "",
            "",
            "settings_tab",
            "1",
        ),
        (
            "scenario.graphics.recovery_running",
            "graphics",
            "set_graphics_recovery",
            2,
            "",
            "",
            "graphics.recovery_enabling",
            "true",
        ),
        (
            "scenario.coverage.graphics_actions",
            "fixture",
            "set_coverage_fixture",
            0,
            "graphics-actions",
            "",
            "page",
            "5",
        ),
        (
            "scenario.coverage.startup_sync_start",
            "fixture",
            "set_coverage_fixture",
            0,
            "startup-sync-start",
            "",
            "hardware_sync.progress",
            "0.1",
        ),
        (
            "scenario.coverage.startup_sync_mid_toast",
            "fixture",
            "set_coverage_fixture",
            0,
            "startup-sync-mid-toast",
            "",
            "hardware_sync.progress",
            "0.45",
        ),
        (
            "scenario.coverage.startup_sync_complete",
            "fixture",
            "set_coverage_fixture",
            0,
            "startup-sync-complete",
            "",
            "hardware_sync.progress",
            "1.0",
        ),
        (
            "scenario.coverage.fan_curve_non_custom_available",
            "fixture",
            "set_coverage_fixture",
            0,
            "performance-fan-curve-non-custom-available",
            "",
            "performance.custom_profile_available",
            "true",
        ),
        (
            "scenario.coverage.fan_curve_non_custom_unavailable",
            "fixture",
            "set_coverage_fixture",
            0,
            "performance-fan-curve-non-custom-unavailable",
            "",
            "performance.custom_profile_available",
            "false",
        ),
        (
            "scenario.coverage.graphics_no_nvidia_blacklisted",
            "fixture",
            "set_coverage_fixture",
            0,
            "graphics-no-nvidia-blacklisted",
            "",
            "graphics.nvidia_boot_blacklisted",
            "true",
        ),
        (
            "scenario.coverage.graphics_no_igpu_active",
            "fixture",
            "set_coverage_fixture",
            0,
            "graphics-no-igpu-active",
            "",
            "graphics.has_igpu",
            "false",
        ),
        (
            "scenario.coverage.performance_no_presets",
            "fixture",
            "set_coverage_fixture",
            0,
            "performance-no-presets",
            "",
            "performance.preset_count",
            "0",
        ),
        (
            "scenario.coverage.tray_unavailable_no_gnome",
            "fixture",
            "set_coverage_fixture",
            0,
            "settings-tray-unavailable-no-gnome",
            "",
            "tray.missing_gnome",
            "false",
        ),
        (
            "scenario.modal.conflict.long",
            "modal",
            "set_modal_fixture",
            0,
            "conflict",
            "default",
            "dialogs.conflict",
            "true",
        ),
        (
            "scenario.modal.clamp.long",
            "modal",
            "set_modal_fixture",
            0,
            "clamp",
            "default",
            "dialogs.clamp",
            "true",
        ),
        (
            "scenario.modal.preset_leave.save",
            "modal",
            "set_modal_fixture",
            0,
            "preset_leave",
            "save",
            "dialogs.preset_leave",
            "true",
        ),
        (
            "scenario.modal.preset_leave.apply",
            "modal",
            "set_modal_fixture",
            0,
            "preset_leave",
            "apply",
            "dialogs.preset_leave",
            "true",
        ),
        (
            "scenario.modal.preset_leave.both",
            "modal",
            "set_modal_fixture",
            0,
            "preset_leave",
            "both",
            "dialogs.preset_leave",
            "true",
        ),
        (
            "scenario.modal.preset_leave.busy",
            "modal",
            "set_modal_fixture",
            0,
            "preset_leave",
            "busy",
            "audit.modal_busy",
            "true",
        ),
        (
            "scenario.modal.update.long",
            "modal",
            "set_modal_fixture",
            0,
            "update",
            "default",
            "dialogs.update",
            "true",
        ),
        (
            "scenario.modal.installer.running",
            "modal",
            "set_modal_fixture",
            0,
            "installer",
            "running",
            "dialogs.installer_finished",
            "false",
        ),
        (
            "scenario.modal.installer.success",
            "modal",
            "set_modal_fixture",
            0,
            "installer",
            "success",
            "dialogs.installer_ok",
            "true",
        ),
        (
            "scenario.modal.installer.warning",
            "modal",
            "set_modal_fixture",
            0,
            "installer",
            "warning",
            "dialogs.installer_warning",
            "true",
        ),
        (
            "scenario.modal.installer.warning_reboot",
            "modal",
            "set_modal_fixture",
            0,
            "installer",
            "warning-reboot",
            "dialogs.installer_reboot_required",
            "true",
        ),
        (
            "scenario.modal.installer.failure",
            "modal",
            "set_modal_fixture",
            0,
            "installer",
            "failure",
            "dialogs.installer_ok",
            "false",
        ),
        (
            "scenario.modal.installer.reboot",
            "modal",
            "set_modal_fixture",
            0,
            "installer",
            "reboot",
            "dialogs.installer_reboot_required",
            "true",
        ),
        (
            "scenario.dgpu.empty",
            "dgpu",
            "set_dgpu_fixture",
            0,
            "empty",
            "",
            "dgpu_dialog.user_count",
            "0",
        ),
        (
            "scenario.dgpu.incomplete",
            "dgpu",
            "set_dgpu_fixture",
            0,
            "incomplete",
            "",
            "dgpu_dialog.scan_complete",
            "false",
        ),
        (
            "scenario.dgpu.action_running",
            "dgpu",
            "set_dgpu_fixture",
            0,
            "action_running",
            "",
            "dgpu_dialog.action_running",
            "true",
        ),
        (
            "scenario.dgpu.loading",
            "dgpu",
            "set_dgpu_fixture",
            0,
            "loading",
            "",
            "dgpu_dialog.loading",
            "true",
        ),
        (
            "scenario.dialogs.close_all",
            "modal",
            "close_dialogs",
            0,
            "",
            "",
            "dialogs.update",
            "false",
        ),
        (
            "scenario.layout.dashboard",
            "layout",
            "navigate",
            0,
            "",
            "",
            "layout.dashboard",
            "true",
        ),
    ];
    for (id, coverage, action, value, text, secondary_text, path, expected) in scenarios {
        let setup = match id {
            "scenario.navigation.dirty_guard" => {
                r#"[{"action":"set_modal_fixture","args":{"text":"preset_leave","secondaryText":"both"}}]"#
            }
            "scenario.dialogs.close_all" => {
                r#"[{"action":"set_modal_fixture","args":{"text":"update","secondaryText":"default"}}]"#
            }
            _ => "[]",
        };
        cases.push(format!(
            r#"{{"id":"{}","coverage":["{}"],"setup":{},"action":"{}","args":{{"value":{},"secondaryValue":0,"enabled":false,"text":{},"secondaryText":{}}},"expect":{{"ok":true,"callback":null,"intent":null,"statePath":"{}","equals":{}}}}}"#,
            id, coverage, setup, action, value, json_quote(text), json_quote(secondary_text), path, expected,
        ));
    }
    format!("[{}]", cases.join(","))
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_action_json(
    action: String,
    value: i32,
    secondary_value: i32,
    enabled: bool,
    text: String,
    secondary_text: String,
) -> String {
    PREVIEW_APP.with(|slot| {
        let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) else {
            return format!(
                r#"{{"ok":false,"action":{},"error":"preview is not ready","state":null}}"#,
                json_quote(&action)
            );
        };
        let result = dispatch_audit_action(
            &app,
            &action,
            value,
            secondary_value,
            enabled,
            &text,
            &secondary_text,
        );
        let error = result.err();
        format!(
            r#"{{"ok":{},"action":{},"dispatch":"synthetic_callback_dispatch","control_activated":false,"error":{},"state":{}}}"#,
            error.is_none(),
            json_quote(&action),
            error.map(json_quote).unwrap_or_else(|| "null".into()),
            audit_action_state_json(&app),
        )
    })
}

/// Reset the deterministic browser fixture between independent semantic
/// scenarios. This is fixture setup only, never a substitute for a real
/// accessible control action in acceptance coverage.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn audit_reset_fixture() -> bool {
    PREVIEW_APP.with(|slot| {
        let Some(app) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) else {
            return false;
        };
        if reset_mock_fixture(&app).is_err() {
            return false;
        }
        slint::platform::update_timers_and_animations();
        app.window().request_redraw();
        true
    })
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
        // `set_mock_language` replaces the selector model. Flush its reactive
        // update before reasserting the deterministic source profile so the
        // semantic value cannot lag behind the fixture state.
        slint::platform::update_timers_and_animations();
        app.set_profile("custom".into());
        app.set_profile_index(3);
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
                match mode {
                    // Keep disclosure state tied to the exact populated
                    // browser fixture rows. A stale Firefox token meant the
                    // Details and Close confirmation controls never rendered
                    // in the semantic audit despite the fixture claiming the
                    // route was available.
                    1 => "preview-browser-18421-933281",
                    4 => "preview-protected-24003-1182003",
                    5 => "system-0",
                    6 => "system-1",
                    _ => "",
                }
                .into(),
            );
            app.set_dgpu_pending_close_token(
                if mode == 2 {
                    "preview-browser-18421-933281"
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
        let audit = audit_trace_json();
        let storage_capacity_frac_valid = (0..storage.row_count()).all(|row| {
            storage
                .row_data(row)
                .is_some_and(|entry| (0.0..=1.0).contains(&entry.capacity_frac))
        });
        let storage_entries = (0..storage.row_count())
            .filter_map(|row| storage.row_data(row))
            .map(|entry| {
                format!(
                    concat!(
                        r#"{{"title":{},"capacity":{},"utilization":{},"temperature":{},"read_rate":{},"write_rate":{}}}"#
                    ),
                    json_quote(entry.title.as_str()),
                    json_quote(entry.capacity.as_str()),
                    json_quote(entry.utilization.as_str()),
                    json_quote(entry.temperature.as_str()),
                    json_quote(entry.read_rate.as_str()),
                    json_quote(entry.write_rate.as_str()),
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            concat!(
                r#"{{"ready":true,"page":{},"profile":{},"profile_index":{},"page_name":"{}","language_index":{},"font_index":{},"text_scale":{},"viewport_width":{},"viewport_height":{},"dashboard_layout_ok":{},"dashboard_gpu_cards_stacked":{},"navigation_labels_fit":{},"performance_layout_ok":{},"settings_layout_ok":{},"settings_general_label_fits":{},"settings_appearance_label_fits":{},"settings_icons_centered":{},"settings_tabs_width":{},"settings_general_right":{},"settings_appearance_x":{},"settings_appearance_right":{},"dialog_layout_ok":{},"viewport":{{"width":{},"height":{}}},"hardware_sync":{{"visible":{},"progress":{},"title":{},"detail":{},"status_text":{}}},"dashboard":{{"layout_ok":{},"gpu_cards_stacked":{},"gpu_count":{},"fan_count":{},"storage_count":{},"storage_capacity_frac_valid":{},"advisory_count":{},"scroll_viewport_y":{},"scroll_bottom_y":{},"storage_entries":[{}],"camera_privacy_enabled":{},"camera_privacy":{}}},"performance":{{"layout_ok":{},"apply_enabled":{},"preset_count":{},"cpu_attr_count":{},"gpu_attr_count":{},"firmware_attr_count":{},"fan_curve_point_count":{},"fan_curve_supported":{},"custom_profile_available":{},"custom_profile_active":{},"fan_curve_dirty":{},"fan_curve_readout_valid":{},"firmware_editor_visible":{}}},"battery":{{"has_battery_power":{},"has_system_power":{},"has_rapid_charge":{},"conservation":{}}},"settings":{{"active_tab":{},"layout_ok":{},"general_label_fits":{},"appearance_label_fits":{},"icons_centered":{},"tabs_width":{},"general_right":{},"appearance_x":{},"appearance_right":{},"scroll_viewport_y":{},"scroll_bottom_y":{},"app_rule_count":{},"tray_available":{},"tray_missing_gnome":{},"tray_warning":{}}},"system":{{"info_row_count":{}}},"graphics":{{"state_available":{},"page_shows_dgpu":{},"has_igpu":{},"has_dgpu":{},"has_nvidia_dgpu":{},"nvidia_loaded":{},"nvidia_boot_blacklisted":{},"dgpu_deactivation_supported":{},"mode_switching":{},"nvidia_switching":{},"framebuffer_switching":{},"user_consumers":{},"system_consumers":{},"user_fixture_chars":{},"system_fixture_chars":{},"can_enable_discrete_graphics":{},"discrete_graphics_enabling":{},"recovery_control_visible":{},"recovery_control_enabled":{},"normal_mode_selector_visible":{}}},"dgpu_dialog":{{"visible":{},"active_tab":{},"user_count":{},"system_count":{},"loading":{},"action_running":{},"command_expanded":{},"pending_close":{},"close_all_confirming":{}}},"dialogs":{{"layout_ok":{},"preset_leave_visible":{},"conflict_visible":{},"update_visible":{}}},"installer_log":{{"viewport_y":{},"bottom_y":{},"following":{}}},"pages":{},"dialogs_layout":{},"audit":{}}}"#
            ),
            page,
            json_quote(app.get_profile().as_str()),
            app.get_profile_index(),
            page_name,
            app.get_language_index(),
            app.get_font_scale_index(),
            app.get_text_scale(),
            app.get_layout_viewport_width(),
            app.get_layout_viewport_height(),
            app.get_dashboard_action_layout_ok(),
            app.get_dashboard_gpu_cards_stacked(),
            app.get_navigation_labels_fit(),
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
            app.get_hardware_sync_visible(),
            app.get_hardware_sync_progress(),
            json_quote(app.get_hardware_sync_title().as_str()),
            json_quote(app.get_hardware_sync_detail().as_str()),
            json_quote(app.get_status_text().as_str()),
            app.get_dashboard_action_layout_ok(),
            app.get_dashboard_gpu_cards_stacked(),
            app.get_gpus().row_count(),
            app.get_fans().row_count(),
            storage.row_count(),
            storage_capacity_frac_valid,
            app.get_gpu_advisories().row_count(),
            app.get_dashboard_scroll_viewport_y(),
            app.get_dashboard_scroll_bottom_y(),
            storage_entries,
            app.get_camera_privacy_enabled(),
            app.get_camera_privacy(),
            app.get_performance_preset_layout_ok(),
            app.get_performance_preset_apply_enabled(),
            app.get_presets().row_count(),
            app.get_cpu_attrs().row_count(),
            app.get_gpu_attrs().row_count(),
            app.get_firmware_profile_attrs().row_count(),
            app.get_fan_curve_visible_point_count(),
            app.get_fan_curve_supported(),
            app.get_custom_profile_available(),
            app.get_profile().as_str() == "custom",
            app.get_fan_curve_dirty(),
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
            app.get_tray_available(),
            app.get_tray_missing_gnome(),
            json_quote(app.get_tray_warning().as_str()),
            app.get_sysinfo().row_count(),
            app.get_gpu_state_available(),
            app.get_graphics_page_shows_dgpu(),
            app.get_has_igpu(),
            app.get_has_dgpu(),
            app.get_has_nvidia_dgpu(),
            app.get_nvidia_loaded(),
            app.get_nvidia_boot_blacklisted(),
            app.get_dgpu_deactivation_supported(),
            app.get_gpu_mode_switching(),
            app.get_nvidia_switching(),
            app.get_framebuffer_switching(),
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
            app.get_installer_log_viewport_y(),
            app.get_installer_log_bottom_y(),
            app.get_installer_log_is_following(),
            audit_pages_json(&app),
            audit_dialogs_layout_json(&app),
            audit,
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
    wire_preview_audit_handlers(&app);
    #[cfg(target_arch = "wasm32")]
    PREVIEW_APP.with(|slot| {
        *slot.borrow_mut() = Some(app.as_weak());
    });
    app.run()
}
