//! Translated UI strings built via rust-i18n. `ui_text(lang)` is re-run whenever
//! the language changes so the whole struct is re-pushed to the window.

use legionix_core::i18n::Lang;
use legionix_core::t;
use slint::SharedString;

use crate::UiText;

fn s(key: impl AsRef<str>, lang: Lang) -> SharedString {
    t!(key.as_ref(), locale = lang.code()).as_ref().into()
}

/// Warning shown when no StatusNotifierItem host is running (no tray icon).
pub fn tray_warning(lang: Lang, gnome: bool) -> String {
    let key = if gnome {
        "tray.no_host_gnome"
    } else {
        "tray.no_host_generic"
    };
    t!(key, locale = lang.code()).into_owned()
}

pub fn ui_text(lang: Lang) -> UiText {
    UiText {
        dashboard: s("nav.dashboard", lang),
        performance: s("nav.performance", lang),
        battery: s("nav.battery", lang),
        system: s("nav.system", lang),
        settings: s("nav.settings", lang),
        graphics: s("nav.graphics", lang),
        settings_general: s("settings.general", lang),
        settings_appearance: s("settings.appearance", lang),
        open_logs_label: s("app.open_logs", lang),
        status_copy: s("app.copy_status", lang),
        status_dismiss: s("app.dismiss_status", lang),
        open_settings: s("app.open_settings", lang),
        cpu: s("card.cpu", lang),
        gpu: s("card.gpu", lang),
        ram: s("card.ram", lang),
        storage: s("card.storage", lang),
        nvme: s("card.nvme", lang),
        power: s("card.power", lang),
        platform_profile: s("card.platform_profile", lang),
        platform_profile_desc: s("card.platform_profile_desc", lang),
        perf_hint: s("perf.hint", lang),
        apply_preset: s("perf.apply_preset", lang),
        apply_changes: s("perf.apply_changes", lang),
        reset_changes: s("perf.reset_changes", lang),
        firmware_profiles: s("perf.firmware_profiles", lang),
        firmware_profiles_desc: s("perf.firmware_profiles_desc", lang),
        firmware_profiles_apply: s("perf.firmware_profiles_apply", lang),
        charge: s("card.charge", lang),
        power_source: s("card.power_source", lang),
        conservation: s("battery.conservation", lang),
        conservation_desc: s("battery.conservation_desc", lang),
        rapid_charge: s("battery.rapid_charge", lang),
        rapid_charge_desc: s("battery.rapid_charge_desc", lang),
        bat_status_charging: s("battery.status_charging", lang),
        bat_status_discharging: s("battery.status_discharging", lang),
        bat_status_full: s("battery.status_full", lang),
        bat_status_idle: s("battery.status_idle", lang),
        bat_status_unknown: s("battery.status_unknown", lang),
        bat_health: s("battery.health", lang),
        bat_capacity_now: s("battery.capacity_now", lang),
        bat_capacity_design: s("battery.capacity_design", lang),
        bat_rate: s("battery.rate", lang),
        system_power: s("battery.system_power", lang),
        bat_voltage: s("battery.voltage", lang),
        bat_temp: s("battery.temp", lang),
        bat_cycles: s("battery.cycles", lang),
        bat_model: s("battery.model", lang),
        bat_technology: s("battery.technology", lang),
        language: s("settings.language", lang),
        language_desc: s("settings.language_desc", lang),
        automatic: s("settings.automatic", lang),
        start_on_login: s("settings.start_on_login", lang),
        start_desc: s("settings.start_desc", lang),
        about_desc: s("system.about_desc", lang),
        daemon_desc: s("system.daemon_desc", lang),
        system_copy_all: s("system.copy_all", lang),
        gpu_mode: s("system.gpu_mode", lang),
        gpu_mode_desc: s("system.gpu_mode_desc", lang),
        dgpu_group: s("system.dgpu_group", lang),
        dgpu_reboot_action: s("system.dgpu_reboot_action", lang),
        dgpu_group_desc: s("system.dgpu_group_desc", lang),
        gpu_mode_hybrid: s("system.gpu_mode_hybrid", lang),
        gpu_mode_igpu_only: s("system.gpu_mode_igpu_only", lang),
        gpu_mode_auto: s("system.gpu_mode_auto", lang),
        gpu_mode_dgpu_only: s("system.gpu_mode_dgpu_only", lang),
        gpu_mode_sending: s("system.gpu_mode_sending", lang),
        enable_discrete_graphics: s("system.enable_discrete_graphics", lang),
        enable_discrete_graphics_running: s("system.enable_discrete_graphics_running", lang),
        dgpu_enable_complete: s("system.dgpu_enable_complete", lang),
        dgpu_enable_reboot_required: s("system.dgpu_enable_reboot_required", lang),
        dgpu_enable_partial: s("system.dgpu_enable_partial", lang),
        dgpu_enable_failed: s("system.dgpu_enable_failed", lang),
        deactivate_dgpu: s("system.deactivate_dgpu", lang),
        dgpu_consumers: s("system.dgpu_consumers", lang),
        dgpu_system_consumers: s("system.dgpu_system_consumers", lang),
        dgpu_no_consumers: s("system.dgpu_no_consumers", lang),
        dgpu_view_holders: s("system.dgpu_view_holders", lang),
        dgpu_holders_loading: s("system.dgpu_holders_loading", lang),
        dgpu_apps_tab: s("system.dgpu_apps_tab", lang),
        dgpu_system_holders_tab: s("system.dgpu_system_holders_tab", lang),
        dgpu_no_user_holders: s("system.dgpu_no_user_holders", lang),
        dgpu_no_system_holders: s("system.dgpu_no_system_holders", lang),
        dgpu_pid: s("system.dgpu_pid", lang),
        dgpu_executable: s("system.dgpu_executable", lang),
        dgpu_command: s("system.dgpu_command", lang),
        dgpu_command_hidden: s("system.dgpu_command_hidden", lang),
        dgpu_protected_details_hidden: s("system.dgpu_protected_details_hidden", lang),
        dgpu_cgroup: s("system.dgpu_cgroup", lang),
        dgpu_holder_pids: s("system.dgpu_holder_pids", lang),
        dgpu_open_nodes: s("system.dgpu_open_nodes", lang),
        dgpu_protection_reason: s("system.dgpu_protection_reason", lang),
        dgpu_close_app: s("system.dgpu_close_app", lang),
        dgpu_close_all: s("system.dgpu_close_all", lang),
        dgpu_close_confirm: s("system.dgpu_close_confirm", lang),
        dgpu_close_all_confirm: s("system.dgpu_close_all_confirm", lang),
        dgpu_close_warning: s("system.dgpu_close_warning", lang),
        dgpu_copy_command: s("system.dgpu_copy_command", lang),
        dgpu_details: s("system.dgpu_details", lang),
        dgpu_hide_details: s("system.dgpu_hide_details", lang),
        dgpu_refresh_holders: s("system.dgpu_refresh_holders", lang),
        dgpu_close: s("system.dgpu_close", lang),
        dgpu_value_unavailable: s("system.dgpu_value_unavailable", lang),
        gpu_state_unavailable: s("system.gpu_state_unavailable", lang),
        gpu_state_unavailable_desc: s("system.gpu_state_unavailable_desc", lang),
        gpu_no_controls: s("system.gpu_no_controls", lang),
        gpu_no_controls_desc: s("system.gpu_no_controls_desc", lang),
        dgpu_protection_scan_incomplete: s("system.dgpu_protection_scan_incomplete", lang),
        dgpu_protection_missing_facts: s("system.dgpu_protection_missing_facts", lang),
        dgpu_protection_ambiguous: s("system.dgpu_protection_ambiguous", lang),
        dgpu_protection_foreign_user: s("system.dgpu_protection_foreign_user", lang),
        dgpu_protection_root_owned: s("system.dgpu_protection_root_owned", lang),
        dgpu_protection_system: s("system.dgpu_protection_system", lang),
        dgpu_protection_caller: s("system.dgpu_protection_caller", lang),
        dgpu_driver: s("system.dgpu_driver", lang),
        dgpu_driver_desc: s("system.dgpu_driver_desc", lang),
        dgpu_power: s("system.dgpu_power", lang),
        dgpu_power_desc: s("system.dgpu_power_desc", lang),
        dgpu_load_modules: s("system.dgpu_load_modules", lang),
        dgpu_unload_modules: s("system.dgpu_unload_modules", lang),
        dgpu_unload_blocked: s("system.dgpu_unload_blocked", lang),
        gpu_restart_compositor: s("system.gpu_restart_compositor", lang),
        gpu_restart_compositor_confirm: s("system.gpu_restart_compositor_confirm", lang),
        dgpu_blacklist: s("system.dgpu_blacklist", lang),
        dgpu_blacklist_desc: s("system.dgpu_blacklist_desc", lang),
        dgpu_blacklist_needs_reboot: s("system.dgpu_blacklist_needs_reboot", lang),
        gpu_framebuffer: s("system.gpu_framebuffer", lang),
        gpu_framebuffer_desc: s("system.gpu_framebuffer_desc", lang),
        gpu_framebuffer_boot_vga: s("system.gpu_framebuffer_boot_vga", lang),
        gpu_framebuffer_boot_vga_desc: s("system.gpu_framebuffer_boot_vga_desc", lang),
        gpu_framebuffer_reboot: s("system.gpu_framebuffer_reboot", lang),
        dgpu_no_igpu_warning: s("system.dgpu_no_igpu_warning", lang),
        installer_title: s("installer.title", lang),
        installer_running: s("installer.running", lang),
        installer_log_tail: s("installer.log_tail", lang),
        installer_copy_log: s("installer.copy_log", lang),
        installer_restart_now: s("installer.restart_now", lang),
        installer_restart_later: s("installer.restart_later", lang),
        installer_reboot_required: s("installer.reboot_required", lang),
        installer_reboot_now: s("installer.reboot_now", lang),
        installer_reboot_later: s("installer.reboot_later", lang),
        installer_close: s("installer.close", lang),
        fan_curve: s("perf.fan_curve", lang),
        fan_curve_desc: s("perf.fan_curve_desc", lang),
        fan_curve_temperature: s("perf.fan_curve_temperature", lang),
        fan_curve_unsupported: s("perf.fan_curve_unsupported", lang),
        fan_curve_apply: s("perf.fan_curve_apply", lang),
        fan_curve_reset: s("perf.fan_curve_reset", lang),
        fan_curve_y_label: s("perf.fan_curve_y_label", lang),
        fan_curve_level: s("perf.fan_curve_level", lang),
        fan_curve_table: s("perf.fan_curve_table", lang),
        fan_curve_custom_required: s("perf.fan_curve_custom_required", lang),
        fan_curve_switch_apply: s("perf.fan_curve_switch_apply", lang),
        fan_curve_custom_unavailable: s("perf.fan_curve_custom_unavailable", lang),
        font_size: s("settings.font_size", lang),
        font_size_desc: s("settings.font_size_desc", lang),
        font_xs: s("settings.font_xs", lang),
        font_small: s("settings.font_small", lang),
        font_normal: s("settings.font_normal", lang),
        font_large: s("settings.font_large", lang),
        font_xl: s("settings.font_xl", lang),
        theme: s("settings.theme", lang),
        theme_desc: s("settings.theme_desc", lang),
        theme_auto: s("settings.theme_auto", lang),
        theme_dark: s("settings.theme_dark", lang),
        theme_light: s("settings.theme_light", lang),
        fn_lock: s("settings.fn_lock", lang),
        fn_lock_desc: s("settings.fn_lock_desc", lang),
        usb_charging: s("settings.usb_charging", lang),
        usb_charging_desc: s("settings.usb_charging_desc", lang),
        tray_icon_style: s("settings.tray_icon_style", lang),
        tray_icon_style_desc: s("settings.tray_icon_style_desc", lang),
        tray_icon_digits: s("tray.icon_style_digits", lang),
        tray_icon_dial: s("tray.icon_style_dial", lang),
        tray_icon_cyberdeck: s("tray.icon_style_cyberdeck", lang),
        tray_icon_industrial_stencil: s("tray.icon_style_industrial_stencil", lang),
        auto_profile_desc: s("settings.auto_profile_desc", lang),
        auto_profile_ac: s("settings.auto_profile_ac", lang),
        auto_profile_battery: s("settings.auto_profile_battery", lang),
        auto_profile_off: s("settings.auto_profile_off", lang),
        app_rules: s("settings.app_rules", lang),
        app_rules_desc: s("settings.app_rules_desc", lang),
        app_rules_placeholder: s("settings.app_rules_placeholder", lang),
        app_rules_add: s("settings.app_rules_add", lang),
        app_rules_remove: s("settings.app_rules_remove", lang),
        camera_privacy: s("settings.camera_privacy", lang),
        camera_privacy_desc: s("settings.camera_privacy_desc", lang),
        camera_privacy_unsupported: s("settings.camera_privacy_unsupported", lang),
        frequency: s("card.frequency", lang),
        utilization: s("card.utilization", lang),
        power_w: s("card.power_w", lang),
        gpu_boot_vga: s("card.gpu_boot_vga", lang),
        used: s("card.used", lang),
        total: s("card.total", lang),
        temperature: s("card.temperature", lang),
        capacity: s("card.capacity", lang),
        read: s("card.read", lang),
        write: s("card.write", lang),
        cooling: s("card.cooling", lang),
        applied: s("card.applied", lang),
        applied_tick_hint: s("attr.applied_tick", lang),
        gear_hint: s("attr.gear_hint", lang),
        preset_conflict_title: s("preset.conflict_title", lang),
        preset_overwrite: s("preset.overwrite", lang),
        preset_rename: s("preset.rename", lang),
        preset_skip: s("preset.skip", lang),
        preset_export_all: s("preset.export_all", lang),
        preset_export_one: s("preset.export_one", lang),
        preset_import_file: s("preset.import_file", lang),
        preset_import_llt: s("preset.import_llt", lang),
        preset_delete: s("preset.delete", lang),
        preset_active: s("preset.active", lang),
        preset_selected: s("preset.selected", lang),
        preset_none_active: s("preset.none_active", lang),
        preset_save: s("preset.save", lang),
        preset_new: s("preset.new", lang),
        preset_new_placeholder: s("preset.new_placeholder", lang),
        preset_create: s("preset.create", lang),
        preset_cancel: s("preset.cancel", lang),
        preset_clone: s("preset.clone", lang),
        preset_clone_placeholder: s("preset.clone_placeholder", lang),
        preset_clone_action: s("preset.clone_action", lang),
        preset_edit_name: s("preset.rename_preset", lang),
        preset_edit_name_placeholder: s("preset.rename_preset_placeholder", lang),
        preset_edit_name_action: s("preset.rename_preset_action", lang),
        preset_actions: s("preset.actions", lang),
        preset_tray_color: s("preset.tray_color", lang),
        preset_tray_color_desc: s("preset.tray_color_desc", lang),
        preset_tray_color_default: s("preset.tray_color_default", lang),
        preset_tray_color_placeholder: s("preset.tray_color_placeholder", lang),
        preset_tray_color_apply: s("preset.tray_color_apply", lang),
        preset_quick_desc: s("preset.quick_desc", lang),
        preset_source: s("preset.source", lang),
        preset_source_current: s("preset.source_current", lang),
        preset_load_builtin: s("preset.load_builtin", lang),
        preset_leave_title: s("preset.leave_title", lang),
        preset_leave_message_save: s("preset.leave_message_save", lang),
        preset_leave_message_apply: s("preset.leave_message_apply", lang),
        preset_leave_message_both: s("preset.leave_message_both", lang),
        preset_apply_save: s("preset.apply_save", lang),
        preset_leave_discard: s("preset.leave_discard", lang),
        clamp_title: s("clamp.title", lang),
        clamp_message: s("clamp.message", lang),
        clamp_apply_only: s("clamp.apply_only", lang),
        clamp_apply_save: s("clamp.apply_save", lang),
        updates: s("settings.updates", lang),
        updates_desc: s("settings.updates_desc", lang),
        auto_update: s("settings.auto_update", lang),
        update_interval: s("settings.update_interval", lang),
        dashboard_refresh_interval: s("settings.dashboard_refresh_interval", lang),
        dashboard_refresh_interval_desc: s("settings.dashboard_refresh_interval_desc", lang),
        time_sec: s("time.sec", lang),
        time_min: s("time.min", lang),
        time_hour: s("time.hour", lang),
        check_now: s("settings.check_now", lang),
        update_none: s("settings.update_none", lang),
        apply_update: s("settings.apply_update", lang),
        update_restart_prompt: s("settings.update_restart_prompt", lang),
        restart_later: s("settings.restart_later", lang),
        update_available_label: s("settings.update_available_label", lang),
        tray_install_extension: s("tray.install_extension", lang),
        fans_unavailable: s("card.fans_unavailable", lang),
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use i_slint_backend_testing::ElementHandle;
    use legionix_core::i18n::Lang;
    use slint::{ComponentHandle, ModelRc, PhysicalSize, VecModel};

    use super::ui_text;
    use crate::AppWindow;

    #[test]
    fn preset_action_labels_resolve_in_every_shipped_locale() {
        for lang in [Lang::En, Lang::Uk] {
            let text = ui_text(lang);
            for value in [
                text.preset_export_all,
                text.preset_export_one,
                text.preset_import_file,
                text.preset_import_llt,
                text.preset_delete,
                text.preset_clone,
                text.preset_edit_name,
                text.preset_actions,
                text.preset_tray_color,
                text.preset_tray_color_desc,
                text.preset_tray_color_default,
                text.preset_tray_color_placeholder,
                text.preset_tray_color_apply,
                text.apply_preset,
                text.preset_load_builtin,
                text.preset_leave_title,
                text.preset_leave_message_save,
                text.preset_leave_message_apply,
                text.preset_leave_message_both,
                text.preset_apply_save,
                text.preset_leave_discard,
                text.firmware_profiles,
                text.firmware_profiles_desc,
                text.firmware_profiles_apply,
            ] {
                assert!(
                    !value.contains("preset."),
                    "unresolved preset action label in {}: {value}",
                    lang.code()
                );
            }
        }
    }

    #[test]
    fn dashboard_refresh_labels_resolve_in_every_shipped_locale() {
        for lang in [Lang::En, Lang::Uk] {
            let text = ui_text(lang);
            for value in [
                text.dashboard_refresh_interval,
                text.dashboard_refresh_interval_desc,
                text.time_sec,
            ] {
                assert!(
                    !value.contains("settings.") && !value.contains("time."),
                    "unresolved dashboard refresh label in {}: {value}",
                    lang.code()
                );
            }
        }
    }

    #[test]
    fn tray_theme_selector_exposes_every_localized_style_semantically() {
        i_slint_backend_testing::init_no_event_loop();
        for lang in [Lang::En, Lang::Uk] {
            let text = ui_text(lang);
            let accessible_label = text.tray_icon_style.to_string();
            let labels = [
                text.tray_icon_dial.to_string(),
                text.tray_icon_digits.to_string(),
                text.tray_icon_cyberdeck.to_string(),
                text.tray_icon_industrial_stencil.to_string(),
            ];
            assert_eq!(
                labels.len(),
                legionix_core::gui_config::TRAY_ICON_STYLE_VALUES.len()
            );
            assert!(
                labels.iter().all(|label| !label.contains("tray.")),
                "unresolved tray theme label in {}",
                lang.code()
            );
            assert_eq!(
                labels
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                labels.len(),
                "tray theme labels must be distinct in {}",
                lang.code()
            );

            let app = AppWindow::new().expect("create headless AppWindow");
            app.set_t(text);
            app.set_page(3);
            app.set_settings_active_tab(1);
            app.set_text_scale(1.3);
            app.window().set_size(PhysicalSize::new(780, 700));
            let selected_index = Rc::new(Cell::new(-1));
            let selected_index_from_callback = Rc::clone(&selected_index);
            app.on_set_tray_icon_style(move |index| {
                selected_index_from_callback.set(index);
            });
            slint::platform::update_timers_and_animations();

            for (index, expected) in labels.iter().enumerate() {
                app.set_tray_icon_style_index(index as i32);
                slint::platform::update_timers_and_animations();
                let selector =
                    ElementHandle::find_by_accessible_label(&app, accessible_label.as_str())
                        .find(|element| {
                            element.accessible_role()
                                == Some(i_slint_backend_testing::AccessibleRole::Combobox)
                        })
                        .expect("tray theme ComboBox");
                assert_eq!(
                    selector.accessible_value().as_deref(),
                    Some(expected.as_str()),
                    "wrong semantic tray theme value at index {index} in {}",
                    lang.code()
                );
            }

            app.set_tray_icon_style_index(0);
            slint::platform::update_timers_and_animations();
            let selector = ElementHandle::find_by_accessible_label(&app, accessible_label.as_str())
                .find(|element| {
                    element.accessible_role()
                        == Some(i_slint_backend_testing::AccessibleRole::Combobox)
                })
                .expect("tray theme ComboBox");
            selector.invoke_accessible_expand_action();
            slint::platform::update_timers_and_animations();
            ElementHandle::find_by_accessible_label(&app, labels[1].as_str())
                .find(|element| {
                    element.accessible_role()
                        == Some(i_slint_backend_testing::AccessibleRole::ListItem)
                })
                .expect("tray theme popup item")
                .invoke_accessible_default_action();
            slint::platform::update_timers_and_animations();
            assert_eq!(
                selected_index.get(),
                1,
                "tray theme popup selection did not reach the GUI callback in {}",
                lang.code()
            );
        }
    }

    #[test]
    fn preset_tray_colour_picker_is_semantically_actionable() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().expect("create headless AppWindow");
        app.set_t(ui_text(Lang::En));
        app.set_page(1);
        app.set_presets(ModelRc::new(VecModel::from(vec!["Gaming".into()])));
        app.set_selected_preset_index(0);
        app.set_selected_preset_name("Gaming".into());
        app.set_editor_preset_name("Gaming".into());
        app.window().set_size(PhysicalSize::new(980, 700));
        slint::platform::update_timers_and_animations();

        let colour_button = ElementHandle::find_by_accessible_label(&app, "Tray colour: Gaming")
            .next()
            .expect("preset tray colour button");
        assert_eq!(
            colour_button.accessible_role(),
            Some(i_slint_backend_testing::AccessibleRole::Button)
        );
        colour_button.invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
        assert_eq!(app.get_performance_preset_color_picker_activation(), 1);
    }

    #[test]
    fn dirty_preset_blocks_navigation_and_offers_apply_and_save() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().expect("create headless AppWindow");
        app.set_t(ui_text(Lang::En));
        app.set_page(1);
        app.set_presets(ModelRc::new(VecModel::from(vec!["Gaming".into()])));
        app.set_selected_preset_index(0);
        app.set_selected_preset_name("Gaming".into());
        app.set_editor_preset_name("Gaming".into());
        app.set_has_dirty(true);
        app.set_has_writes(true);
        app.window().set_size(PhysicalSize::new(980, 700));

        let combined_called = Rc::new(Cell::new(false));
        let called = Rc::clone(&combined_called);
        app.on_apply_save_preset(move |name| {
            assert_eq!(name.as_str(), "Gaming");
            called.set(true);
        });
        slint::platform::update_timers_and_animations();

        ElementHandle::find_by_accessible_label(&app, "Dashboard")
            .next()
            .expect("dashboard nav item")
            .invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
        assert_eq!(app.get_page(), 1, "dirty editor must retain the page");
        assert!(app.get_preset_leave_dialog_visible());

        ElementHandle::find_by_accessible_label(&app, "Apply and save")
            .next()
            .expect("contextual combined action")
            .invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
        assert!(combined_called.get());
        assert_eq!(app.get_page(), 1);
    }

    #[test]
    fn dirty_preset_blocks_another_preset_preview() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().expect("create headless AppWindow");
        app.set_t(ui_text(Lang::En));
        app.set_page(1);
        app.set_presets(ModelRc::new(VecModel::from(vec![
            "Gaming".into(),
            "Quiet".into(),
        ])));
        app.set_selected_preset_index(0);
        app.set_selected_preset_name("Gaming".into());
        app.set_editor_preset_name("Gaming".into());
        app.set_has_dirty(true);
        app.window().set_size(PhysicalSize::new(980, 700));
        slint::platform::update_timers_and_animations();

        app.invoke_request_preset_selection("Quiet".into(), 1);
        slint::platform::update_timers_and_animations();

        assert_eq!(app.get_selected_preset_name().as_str(), "Gaming");
        assert_eq!(app.get_selected_preset_index(), 0);
        assert!(app.get_preset_leave_dialog_visible());
    }

    #[test]
    fn performance_preset_dropdown_selects_and_cancel_restores_committed_value() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().expect("create headless AppWindow");
        app.set_t(ui_text(Lang::En));
        app.set_page(1);
        app.set_presets(ModelRc::new(VecModel::from(vec![
            "Gaming".into(),
            "Quiet".into(),
        ])));
        app.set_selected_preset_index(0);
        app.set_selected_preset_name("Gaming".into());
        app.set_editor_preset_name("Gaming".into());
        app.window().set_size(PhysicalSize::new(980, 700));
        slint::platform::update_timers_and_animations();

        let selector = || {
            ElementHandle::find_by_accessible_label(&app, "Selected preset")
                .find(|element| {
                    element.accessible_role()
                        == Some(i_slint_backend_testing::AccessibleRole::Combobox)
                })
                .expect("performance preset dropdown")
        };
        let choose = |name: &str| {
            selector().invoke_accessible_default_action();
            slint::platform::update_timers_and_animations();
            ElementHandle::find_by_accessible_label(&app, name)
                .find(|element| {
                    element.accessible_role()
                        == Some(i_slint_backend_testing::AccessibleRole::ListItem)
                })
                .unwrap_or_else(|| panic!("missing preset dropdown item {name:?}"))
                .invoke_accessible_default_action();
            slint::platform::update_timers_and_animations();
        };

        assert_eq!(selector().accessible_value().as_deref(), Some("Gaming"));
        choose("Quiet");
        assert_eq!(app.get_selected_preset_name().as_str(), "Quiet");
        assert_eq!(app.get_selected_preset_index(), 1);
        assert_eq!(selector().accessible_value().as_deref(), Some("Quiet"));

        app.set_editor_preset_name("Quiet".into());
        app.set_has_dirty(true);
        choose("Gaming");
        assert!(app.get_preset_leave_dialog_visible());
        assert_eq!(selector().accessible_value().as_deref(), Some("Gaming"));

        ElementHandle::find_by_accessible_label(&app, "Cancel")
            .next()
            .expect("cancel preset leave")
            .invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
        assert!(!app.get_preset_leave_dialog_visible());
        assert_eq!(app.get_selected_preset_name().as_str(), "Quiet");
        assert_eq!(app.get_selected_preset_index(), 1);
        assert_eq!(selector().accessible_value().as_deref(), Some("Quiet"));
    }

    #[test]
    fn discarding_preset_changes_reloads_saved_values_and_does_not_nag_again() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().expect("create headless AppWindow");
        app.set_t(ui_text(Lang::En));
        app.set_page(1);
        app.set_presets(ModelRc::new(VecModel::from(vec!["Gaming".into()])));
        app.set_selected_preset_index(0);
        app.set_selected_preset_name("Gaming".into());
        app.set_editor_preset_name("Gaming".into());
        app.set_has_dirty(true);
        app.set_has_writes(true);
        app.window().set_size(PhysicalSize::new(980, 700));

        let previewed = Rc::new(Cell::new(false));
        let previewed_from_callback = Rc::clone(&previewed);
        let weak = app.as_weak();
        app.on_preview_preset(move |name| {
            assert_eq!(name.as_str(), "Gaming");
            previewed_from_callback.set(true);
            if let Some(app) = weak.upgrade() {
                // The persisted preset can legitimately differ from live
                // firmware. That alone must not reopen the leave dialog.
                app.set_has_dirty(false);
                app.set_has_writes(true);
            }
        });
        slint::platform::update_timers_and_animations();

        ElementHandle::find_by_accessible_label(&app, "Dashboard")
            .next()
            .expect("dashboard nav item")
            .invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
        assert!(app.get_preset_leave_dialog_visible());

        ElementHandle::find_by_accessible_label(&app, "Discard and continue")
            .next()
            .expect("discard preset changes action")
            .invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
        assert!(previewed.get(), "discard must reload the persisted preset");
        assert_eq!(app.get_page(), 0);
        assert!(!app.get_preset_leave_dialog_visible());

        app.set_page(1);
        ElementHandle::find_by_accessible_label(&app, "Dashboard")
            .next()
            .expect("dashboard nav item")
            .invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
        assert_eq!(app.get_page(), 0);
        assert!(
            !app.get_preset_leave_dialog_visible(),
            "persisted-vs-live drift must not nag after discard"
        );
    }

    #[test]
    fn entering_performance_immediately_selects_the_active_preset() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().expect("create headless AppWindow");
        app.set_t(ui_text(Lang::En));
        app.set_page(0);
        app.set_presets(ModelRc::new(VecModel::from(vec![
            "Gaming".into(),
            "Quiet".into(),
        ])));
        app.set_active_preset_index(0);
        app.set_active_preset_name("Gaming".into());
        app.set_selected_preset_index(1);
        app.set_selected_preset_name("Quiet".into());
        app.set_editor_preset_name("Quiet".into());
        app.window().set_size(PhysicalSize::new(980, 700));

        let previewed = Rc::new(Cell::new(false));
        let previewed_from_callback = Rc::clone(&previewed);
        app.on_preview_preset(move |name| {
            assert_eq!(name.as_str(), "Gaming");
            previewed_from_callback.set(true);
        });
        slint::platform::update_timers_and_animations();

        ElementHandle::find_by_accessible_label(&app, "Performance")
            .next()
            .expect("performance nav item")
            .invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();

        assert_eq!(app.get_page(), 1);
        assert_eq!(app.get_selected_preset_name().as_str(), "Gaming");
        assert_eq!(app.get_selected_preset_index(), 0);
        assert!(previewed.get(), "active preset must be previewed on entry");
        let selector = ElementHandle::find_by_accessible_label(&app, "Selected preset")
            .find(|element| {
                element.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Combobox)
            })
            .expect("performance preset dropdown");
        assert_eq!(selector.accessible_value().as_deref(), Some("Gaming"));
    }

    #[test]
    fn dashboard_power_and_preset_dropdowns_share_geometry() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().expect("create headless AppWindow");
        app.set_t(ui_text(Lang::En));
        app.set_page(0);
        app.set_profile("custom".into());
        app.set_choices(ModelRc::new(VecModel::from(vec!["custom".into()])));
        app.set_choices_display(ModelRc::new(VecModel::from(vec!["Custom".into()])));
        app.set_profile_index(0);
        app.set_presets(ModelRc::new(VecModel::from(vec!["Gaming".into()])));
        app.set_active_preset_index(0);
        app.set_active_preset_name("Gaming".into());
        app.set_active_preset_has_tray_color(true);
        app.set_active_preset_tray_color(slint::Color::from_rgb_u8(0x8B, 0x6F, 0xB0));
        // Storage now belongs to the telemetry grid ahead of the action
        // section. Give this geometry-only test enough viewport height to
        // instantiate both dashboard selectors without altering production
        // scroll behaviour.
        app.window().set_size(PhysicalSize::new(980, 1_400));
        slint::platform::update_timers_and_animations();

        let power = ElementHandle::find_by_element_id(&app, "DashboardPage::profile-combo")
            .next()
            .expect("power mode dropdown");
        let preset = ElementHandle::find_by_element_id(&app, "DashboardPage::preset-combo")
            .next()
            .expect("active preset dropdown");
        assert_eq!(power.size(), preset.size());
    }
}
