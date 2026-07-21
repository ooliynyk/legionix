//! StatusNotifierItem tray: temperature digits in the center, an RPM gauge
//! ring around them, and a menu with platform profiles.

use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Stroke, Transform};

use legionix_core::client;
use legionix_core::i18n::Lang;
use legionix_core::t;

use crate::segdigits;

const SIZE: u32 = 64;
const MAX_RPM: f32 = 7000.0;

pub struct LegionixTray {
    pub temp: i64,
    pub rpm: i64,
    pub profile: String,
    pub choices: Vec<String>,
    pub lang: Lang,
    pub active_preset: String,
    pub show_window: Box<dyn Fn() + Send>,
    pub quit: Box<dyn Fn() + Send>,
}

fn accent(profile: &str) -> Color {
    match profile {
        "low-power" | "quiet" => Color::from_rgba8(0x3A, 0x82, 0xF6, 255),
        "balanced" => Color::from_rgba8(0xF5, 0xF5, 0xF5, 255),
        "performance" => Color::from_rgba8(0xEF, 0x44, 0x44, 255),
        "custom" | "max-power" => Color::from_rgba8(0xA8, 0x55, 0xF7, 255),
        _ => Color::from_rgba8(140, 140, 140, 255),
    }
}

fn render_icon(temp: i64, rpm: i64, profile: &str) -> ksni::Icon {
    let mut pixmap = Pixmap::new(SIZE, SIZE).expect("pixmap");
    let center = SIZE as f32 / 2.0;
    let radius = center - 4.0;

    // background ring (dim)
    let mut ring = Paint::default();
    ring.set_color(Color::from_rgba8(128, 128, 128, 70));
    ring.anti_alias = true;
    let circle = {
        let mut pb = PathBuilder::new();
        pb.push_circle(center, center, radius);
        pb.finish().expect("circle")
    };
    let stroke = Stroke {
        width: 6.0,
        ..Stroke::default()
    };
    pixmap
        .as_mut()
        .stroke_path(&circle, &ring, &stroke, Transform::identity(), None);

    // gauge arc: fraction of MAX_RPM, drawn as short chords for simplicity
    let fraction = (rpm as f32 / MAX_RPM).clamp(0.0, 1.0);
    if fraction > 0.0 {
        let mut arc_paint = Paint::default();
        arc_paint.set_color(accent(profile));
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

    // temperature digits
    segdigits::draw_number(
        &mut pixmap.as_mut(),
        temp.clamp(0, 999) as u32,
        center,
        center,
        26.0,
        accent(profile),
    );

    // RGBA premultiplied -> ARGB32 straight (network byte order)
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
        width: SIZE as i32,
        height: SIZE as i32,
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
        vec![render_icon(self.temp, self.rpm, &self.profile)]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let preset = if self.active_preset.is_empty() {
            String::new()
        } else {
            format!(" · {}", self.active_preset)
        };
        ksni::ToolTip {
            title: format!(
                "{} · CPU {}°C · {} RPM{preset}",
                self.profile, self.temp, self.rpm
            ),
            description: String::new(),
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
                            if let Some(proxy) = client::connect() {
                                let _ = proxy.set_profile(&c);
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
                    eprintln!("tray unavailable (no StatusNotifier host?): {e}");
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
                        let live: std::collections::BTreeMap<String, i64> =
                            legionix_core::attributes::list()
                                .unwrap_or_default()
                                .into_iter()
                                .map(|a| (a.name, a.current))
                                .collect();
                        store.find_active(&live).map(|p| p.name.clone())
                    })
                    .unwrap_or_default();
                let updated = handle
                    .update(move |tray| {
                        tray.temp = snap.cpu_temp_c.unwrap_or(0);
                        tray.rpm = snap.fan1_rpm.unwrap_or(0).max(snap.fan2_rpm.unwrap_or(0));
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
