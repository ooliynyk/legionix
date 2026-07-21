//! StatusNotifierItem tray: temperature digits in the center, an RPM gauge
//! ring around them, and a menu with platform profiles.

use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Stroke, Transform};

use legionix_core::client;
use legionix_core::i18n::Lang;
use legionix_core::t;

use crate::segdigits;

// Common tray-icon sizes across DEs: KDE panel 22px, GNOME AppIndicator 22px,
// XFCE 24/48, Cinnamon 22, LXQt 22. Rendering the pixmap natively at each
// of these sizes lets the host pick without downscaling — the downscale is
// what turned the arc/digits into a smudge on GNOME.
const SIZES: &[u32] = &[16, 22, 24, 32, 48, 64];
const MAX_RPM: f32 = 7000.0;

pub struct LegionixTray {
    pub temp: i64,
    pub rpm: i64,
    pub cpu_freq_mhz: Option<i64>,
    pub cpu_power_w: Option<f32>,
    pub profile: String,
    pub choices: Vec<String>,
    pub lang: Lang,
    pub active_preset: String,
    pub show_window: Box<dyn Fn() + Send>,
    pub quit: Box<dyn Fn() + Send>,
}

/// Profile-tinted ring color. Adapts to the tray background so the arc
/// stays legible on both dark and light themes — on light trays we use
/// deep, saturated shades that still read after the tray downscale.
fn ring_accent(profile: &str, light_scheme: bool) -> Color {
    if light_scheme {
        match profile {
            "low-power" | "quiet" => Color::from_rgba8(0x1E, 0x3A, 0x8A, 255),
            "balanced" => Color::from_rgba8(0x14, 0x53, 0x2D, 255),
            "performance" => Color::from_rgba8(0x9A, 0x34, 0x12, 255),
            "custom" | "max-power" => Color::from_rgba8(0x7F, 0x1D, 0x1D, 255),
            _ => Color::from_rgba8(0x1F, 0x29, 0x37, 255),
        }
    } else {
        match profile {
            "low-power" | "quiet" => Color::from_rgba8(109, 157, 197, 255),
            "balanced" => Color::from_rgba8(127, 166, 111, 255),
            "performance" => Color::from_rgba8(197, 142, 80, 255),
            "custom" | "max-power" => Color::from_rgba8(226, 35, 26, 255),
            _ => Color::from_rgba8(140, 140, 140, 255),
        }
    }
}

/// Bright Legion Power Button palette for the temperature digits. Adapts to
/// the system tray background: on a light tray, the "balanced=white" case is
/// unreadable, so we swap it for a dark gray.
fn digit_accent(profile: &str, light_scheme: bool) -> Color {
    match profile {
        "low-power" | "quiet" => Color::from_rgba8(0x3A, 0x82, 0xF6, 255),
        "balanced" if light_scheme => Color::from_rgba8(0x33, 0x33, 0x33, 255),
        "balanced" => Color::from_rgba8(0xF5, 0xF5, 0xF5, 255),
        "performance" => Color::from_rgba8(0xEF, 0x44, 0x44, 255),
        "custom" | "max-power" => Color::from_rgba8(0xA8, 0x55, 0xF7, 255),
        _ => Color::from_rgba8(140, 140, 140, 255),
    }
}

/// Render the tray icon at a given side length. All sizes share the same
/// geometry so the visual identity is preserved from 16px up.
fn render_icon(size: u32, temp: i64, rpm: i64, profile: &str) -> ksni::Icon {
    let mut pixmap = Pixmap::new(size, size).expect("pixmap");
    let s = size as f32;
    let center = s / 2.0;
    // Everything below scales off `s` so a 16px pixmap gets thinner strokes +
    // smaller digits instead of a downscaled 64px blob.
    let padding = (s * 0.08).max(1.0);
    let radius = center - padding;
    let stroke_w = (s * 0.11).max(1.5);
    let digit_size = s * 0.55;
    let light_scheme = crate::theme::current_scheme() == 1;

    let mut ring = Paint::default();
    ring.set_color(if light_scheme {
        Color::from_rgba8(0, 0, 0, 130)
    } else {
        Color::from_rgba8(128, 128, 128, 70)
    });
    ring.anti_alias = true;
    let circle = {
        let mut pb = PathBuilder::new();
        pb.push_circle(center, center, radius);
        pb.finish().expect("circle")
    };
    let stroke = Stroke {
        width: stroke_w,
        ..Stroke::default()
    };
    pixmap
        .as_mut()
        .stroke_path(&circle, &ring, &stroke, Transform::identity(), None);

    // Gauge arc: fraction of MAX_RPM, drawn as short chords.
    let fraction = (rpm as f32 / MAX_RPM).clamp(0.0, 1.0);
    if fraction > 0.0 {
        let mut arc_paint = Paint::default();
        arc_paint.set_color(ring_accent(profile, light_scheme));
        arc_paint.anti_alias = true;
        let steps = (fraction * 60.0).ceil() as usize;
        let mut pb = PathBuilder::new();
        for i in 0..=steps {
            let angle = -90.0_f32.to_radians()
                + fraction * std::f32::consts::TAU * (i as f32 / steps.max(1) as f32);
            let (sin, cos) = angle.sin_cos();
            let (x, y) = (center + radius * cos, center + radius * sin);
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        if let Some(path) = pb.finish() {
            pixmap
                .as_mut()
                .stroke_path(&path, &arc_paint, &stroke, Transform::identity(), None);
        }
    }

    // Skip the temperature digits below ~20px — they'd be one indecipherable
    // blob. The ring + arc still convey load state at that size.
    if size >= 22 {
        segdigits::draw_number(
            &mut pixmap.as_mut(),
            temp.clamp(0, 999) as u32,
            center,
            center,
            digit_size,
            digit_accent(profile, light_scheme),
        );
    }

    // tiny-skia stores premultiplied RGBA; SNI wants ARGB32 network byte
    // order — alpha first, then unpremultiplied R/G/B big-endian.
    let data = pixmap
        .data()
        .chunks_exact(4)
        .flat_map(|px| {
            let (r, g, b, a) = (px[0] as u32, px[1] as u32, px[2] as u32, px[3] as u32);
            let un = |v: u32| match (v * 255).checked_div(a) {
                Some(x) => x.min(255) as u8,
                None => 0,
            };
            [a as u8, un(r), un(g), un(b)]
        })
        .collect();

    ksni::Icon {
        width: size as i32,
        height: size as i32,
        data,
    }
}

impl ksni::Tray for LegionixTray {
    fn id(&self) -> String {
        "legionix".into()
    }

    fn title(&self) -> String {
        "legionix".into()
    }

    // left click on the tray icon
    fn activate(&mut self, _x: i32, _y: i32) {
        (self.show_window)();
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        SIZES
            .iter()
            .map(|&s| render_icon(s, self.temp, self.rpm, &self.profile))
            .collect()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let code = self.lang.code();
        // Localize the profile name; fall back to the raw driver value on miss.
        let profile_display = {
            let key = format!("profile.{}", self.profile);
            let tr = t!(&key, locale = code);
            if tr == key {
                self.profile.clone()
            } else {
                tr.into_owned()
            }
        };
        // Inline the active preset next to the profile:
        // "Power Mode: Custom [perf opt]".
        let label = t!("card.platform_profile", locale = code);
        // Only surface the active preset in Custom / Max-Power — that's
        // where firmware tunables actually take effect. In other profiles
        // the badge would be misleading.
        let show_preset = !self.active_preset.is_empty()
            && matches!(self.profile.as_str(), "custom" | "max-power");
        let profile_line = if show_preset {
            format!("{label}: {profile_display} [{}]", self.active_preset)
        } else {
            format!("{label}: {profile_display}")
        };
        // Stats line: CPU temp/freq/power then fan RPM.
        let mut cpu_bits: Vec<String> = vec![format!("{}°C", self.temp)];
        if let Some(freq) = self.cpu_freq_mhz {
            cpu_bits.push(format!("{freq} MHz"));
        }
        if let Some(pw) = self.cpu_power_w {
            cpu_bits.push(format!("{pw:.0} W"));
        }
        let stats_line = format!("CPU {} · {} RPM", cpu_bits.join(" · "), self.rpm);
        ksni::ToolTip {
            title: stats_line,
            description: profile_line,
            icon_name: String::new(),
            icon_pixmap: vec![],
        }
    }

    fn menu(&self) -> Vec<ksni::menu::MenuItem<Self>> {
        use ksni::menu::*;
        let mut items: Vec<MenuItem<Self>> = Vec::new();

        items.push(
            StandardItem {
                label: t!("tray.open", locale = self.lang.code()).into_owned(),
                activate: Box::new(|tray: &mut Self| (tray.show_window)()),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);

        for choice in &self.choices {
            let c = choice.clone();
            let display = {
                let key = format!("profile.{choice}");
                let translated = t!(&key, locale = self.lang.code());
                if translated == key {
                    choice.clone()
                } else {
                    translated.into_owned()
                }
            };
            let label = if *choice == self.profile {
                format!("● {display}")
            } else {
                format!("   {display}")
            };
            items.push(
                StandardItem {
                    label,
                    activate: Box::new(move |_tray: &mut Self| {
                        let c = c.clone();
                        std::thread::spawn(move || {
                            if let Some(proxy) = client::connect()
                                && let Err(e) = proxy.set_profile(&c)
                            {
                                log::warn!("tray: set_profile {c:?} failed: {e}");
                            }
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: t!("tray.quit", locale = self.lang.code()).into_owned(),
                activate: Box::new(|tray: &mut Self| (tray.quit)()),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

/// Spawn the tray and its refresh loop on a dedicated thread running an
/// async-io executor (ksni 0.3 is async).
pub fn spawn(show_window: Box<dyn Fn() + Send>, quit: Box<dyn Fn() + Send>) {
    use ksni::TrayMethods;

    std::thread::spawn(move || {
        async_io::block_on(async move {
            let tray = LegionixTray {
                temp: 0,
                rpm: 0,
                cpu_freq_mhz: None,
                cpu_power_w: None,
                profile: String::from("?"),
                choices: vec![],
                lang: crate::i18n::effective_lang(),
                active_preset: String::new(),
                show_window,
                quit,
            };
            let handle = match tray.spawn().await {
                Ok(h) => h,
                Err(e) => {
                    log::warn!("tray unavailable (no StatusNotifier host?): {e}");
                    return;
                }
            };

            loop {
                let snap = crate::service::snapshot();
                let (profile, choices) = match legionix_core::profile::ProfileInterface::discover()
                {
                    Ok(iface) => (
                        iface.current().unwrap_or_else(|_| "?".into()),
                        iface.choices.clone(),
                    ),
                    Err(_) => ("?".into(), vec![]),
                };
                let lang = crate::i18n::effective_lang();
                let active_preset = legionix_core::preset::Store::load()
                    .ok()
                    .and_then(|store| {
                        let live = legionix_core::attributes::list().unwrap_or_default();
                        store.find_active(&live).map(|p| p.name.clone())
                    })
                    .unwrap_or_default();
                let updated = handle
                    .update(move |tray| {
                        tray.temp = snap.cpu_temp_c.unwrap_or(0);
                        tray.rpm = snap.fans.iter().copied().max().unwrap_or(0);
                        tray.cpu_freq_mhz = snap.cpu_freq_mhz;
                        tray.cpu_power_w = snap.cpu_power_w;
                        tray.profile = profile.clone();
                        tray.choices = choices.clone();
                        tray.lang = lang;
                        tray.active_preset = active_preset;
                    })
                    .await;
                if updated.is_none() {
                    break; // tray host went away
                }
                async_io::Timer::after(std::time::Duration::from_secs(3)).await;
            }
        });
    });
}
