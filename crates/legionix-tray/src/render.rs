//! Icon rendering — panel-native temperature digits drawn with `tiny-skia`.
//!
//! The artwork is a flat metric readout: the temperature fills the canvas at
//! the same visual height as neighbouring panel glyphs, with a thin
//! accent-coloured underline showing fan speed (its colour encodes the power
//! profile). It uses no ring or gradients; the only depth is one pixel-snapped
//! shadow behind the condensed cockpit digits.

use tiny_skia::{Color, Paint, Pixmap, Rect, Transform};
#[cfg(test)]
use tiny_skia::{FilterQuality, PixmapPaint};

use crate::segdigits;

// Native logical and HiDPI targets used by common SNI hosts. GNOME's
// AppIndicator extension sorts pixmaps by area and selects the smallest one
// large enough for `icon-size * ceil(scale)`, so its user-selectable 20/22px
// sizes need explicit 40/44px variants. Ascending order remains friendliest
// to simpler hosts; 256px is retained for extra-large non-GNOME panels.
pub const SIZES: &[u32] = &[16, 20, 22, 24, 32, 40, 44, 48, 64, 96, 128, 192, 256];

/// Which artwork the tray renders; persisted as a stable `tray_icon_style`
/// string in gui.json.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum IconStyle {
    #[default]
    Dial,
    Digits,
    WastelandTerminal,
    NixieBank,
    Cyberdeck,
    Blueprint,
    IndustrialStencil,
    ClockworkChronometer,
    CassetteCore,
    CrystalShard,
    OrbitalRelay,
    OverheatedTux,
}

impl IconStyle {
    pub const ALL: [Self; 12] = [
        Self::Dial,
        Self::Digits,
        Self::WastelandTerminal,
        Self::NixieBank,
        Self::Cyberdeck,
        Self::Blueprint,
        Self::IndustrialStencil,
        Self::ClockworkChronometer,
        Self::CassetteCore,
        Self::CrystalShard,
        Self::OrbitalRelay,
        Self::OverheatedTux,
    ];

    pub fn from_config(value: &str) -> Self {
        match value {
            "digits" => Self::Digits,
            "dial" => Self::Dial,
            "wasteland-terminal" => Self::WastelandTerminal,
            "nixie-bank" => Self::NixieBank,
            "cyberdeck" => Self::Cyberdeck,
            "blueprint" => Self::Blueprint,
            "industrial-stencil" => Self::IndustrialStencil,
            "clockwork-chronometer" => Self::ClockworkChronometer,
            "cassette-core" => Self::CassetteCore,
            "crystal-shard" => Self::CrystalShard,
            "orbital-relay" => Self::OrbitalRelay,
            "overheated-tux" => Self::OverheatedTux,
            _ => Self::Dial,
        }
    }

    pub fn config_value(self) -> &'static str {
        match self {
            Self::Digits => "digits",
            Self::Dial => "dial",
            Self::WastelandTerminal => "wasteland-terminal",
            Self::NixieBank => "nixie-bank",
            Self::Cyberdeck => "cyberdeck",
            Self::Blueprint => "blueprint",
            Self::IndustrialStencil => "industrial-stencil",
            Self::ClockworkChronometer => "clockwork-chronometer",
            Self::CassetteCore => "cassette-core",
            Self::CrystalShard => "crystal-shard",
            Self::OrbitalRelay => "orbital-relay",
            Self::OverheatedTux => "overheated-tux",
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Digits => "tray.icon_style_digits",
            Self::Dial => "tray.icon_style_dial",
            Self::WastelandTerminal => "tray.icon_style_wasteland_terminal",
            Self::NixieBank => "tray.icon_style_nixie_bank",
            Self::Cyberdeck => "tray.icon_style_cyberdeck",
            Self::Blueprint => "tray.icon_style_blueprint",
            Self::IndustrialStencil => "tray.icon_style_industrial_stencil",
            Self::ClockworkChronometer => "tray.icon_style_clockwork_chronometer",
            Self::CassetteCore => "tray.icon_style_cassette_core",
            Self::CrystalShard => "tray.icon_style_crystal_shard",
            Self::OrbitalRelay => "tray.icon_style_orbital_relay",
            Self::OverheatedTux => "tray.icon_style_overheated_tux",
        }
    }
}

/// Muted accent shade per power profile. The light-scheme variants are
/// deeper so they retain contrast on light panels; dark panels get softer,
/// brighter companions without falling back to raw rainbow primaries.
#[cfg(test)]
pub(crate) fn accent(profile: &str, light_scheme: bool) -> Color {
    accent_with_custom(profile, light_scheme, None)
}

pub(crate) fn accent_with_custom(
    profile: &str,
    light_scheme: bool,
    custom_color: Option<[u8; 3]>,
) -> Color {
    if matches!(profile, "custom" | "max-power")
        && let Some([r, g, b]) = custom_color
    {
        return Color::from_rgba8(r, g, b, 255);
    }
    let (r, g, b) = match (profile, light_scheme) {
        ("low-power" | "quiet", true) => (0x42, 0x6F, 0x8F),
        ("low-power" | "quiet", false) => (0x6F, 0xAF, 0xC1),
        ("balanced", true) => (0x3F, 0x7A, 0x5B),
        ("balanced", false) => (0x6F, 0xAE, 0x86),
        ("performance", true) => (0xA8, 0x50, 0x3D),
        ("performance", false) => (0xC9, 0x82, 0x52),
        ("custom" | "max-power", true) => (0x6E, 0x56, 0x8D),
        ("custom" | "max-power", false) => (0x9D, 0x7C, 0xB2),
        (_, true) => (0x4B, 0x55, 0x63),
        (_, false) => (0xB8, 0xC0, 0xCC),
    };
    Color::from_rgba8(r, g, b, 255)
}

/// One state colour drives both the digits and the fan indicator: the
/// profile accent normally, blending into alarm red as the CPU heats up
/// (from BLEND_FROM °C, fully red at BLEND_TO °C). Temperature is the load
/// signal a glance should catch, and both glyph and bar shifting together
/// reads as one instrument rather than two.
const BLEND_FROM: f32 = 80.0;
const BLEND_TO: f32 = 92.0;

#[cfg(test)]
pub(crate) fn state_color(profile: &str, temp: u32, light_scheme: bool) -> Color {
    state_color_with_custom(profile, temp, light_scheme, None)
}

pub(crate) fn state_color_with_custom(
    profile: &str,
    temp: u32,
    light_scheme: bool,
    custom_color: Option<[u8; 3]>,
) -> Color {
    let base = accent_with_custom(profile, light_scheme, custom_color);
    let red = if light_scheme {
        Color::from_rgba8(0xA8, 0x42, 0x3D, 255)
    } else {
        Color::from_rgba8(0xD3, 0x6B, 0x63, 255)
    };
    let t = ((temp as f32 - BLEND_FROM) / (BLEND_TO - BLEND_FROM)).clamp(0.0, 1.0);
    // Exact endpoints: float mixing at t=1.0 is not bit-identical to the
    // target colour, and the endpoints are what tests and users compare.
    if t <= 0.0 {
        return base;
    }
    if t >= 1.0 {
        return red;
    }
    let mix = |a: f32, b: f32| a + (b - a) * t;
    Color::from_rgba(
        mix(base.red(), red.red()),
        mix(base.green(), red.green()),
        mix(base.blue(), red.blue()),
        1.0,
    )
    .expect("blended state colour")
}

/// Pixel-snapped glyph shadow: one solid dark copy offset by a whole pixel.
/// This is the only depth device the tray allows itself — it stays crisp at
/// panel sizes (unlike gradients) and doubles as contrast backing for the
/// coloured digits on busy panels.
pub(crate) fn glyph_shadow_offset(size: u32) -> f32 {
    (size as f32 * 0.045).round().max(1.0)
}

pub(crate) fn glyph_shadow_color(light_scheme: bool) -> Color {
    if light_scheme {
        Color::from_rgba8(0x00, 0x00, 0x00, 70)
    } else {
        Color::from_rgba8(0x00, 0x00, 0x00, 150)
    }
}

pub(crate) fn glyph_shadow_color_with_custom(
    light_scheme: bool,
    custom_color: Option<[u8; 3]>,
) -> Color {
    if let Some([r, g, b]) = custom_color {
        let brightness = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
        if !light_scheme && brightness < 56 {
            return Color::from_rgba8(0xFF, 0xFF, 0xFF, 135);
        }
        if light_scheme && brightness > 215 {
            return Color::from_rgba8(0x00, 0x00, 0x00, 105);
        }
    }
    glyph_shadow_color(light_scheme)
}

/// Vertical split of the canvas: digits above, fan underline below, one
/// pixel-snapped gap between. Returns (digit_area_h, gap, underline_h).
fn bands(size: u32) -> (f32, f32, f32) {
    let s = size as f32;
    let underline = (s * 0.10).round().max(1.0);
    let gap = (s * 0.08).round().max(1.0);
    (s - underline - gap, gap, underline)
}

fn render_pixmap_with_custom(
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
    custom_color: Option<[u8; 3]>,
) -> Pixmap {
    let mut pixmap = Pixmap::new(size, size).expect("pixmap");
    let s = size as f32;
    let temp = temp.clamp(0, 999) as u32;
    let (area_h, _gap, underline_h) = bands(size);

    let digit_color = state_color_with_custom(profile, temp, light_scheme, custom_color);
    let shadow = glyph_shadow_offset(size);
    let shadow_color = glyph_shadow_color_with_custom(light_scheme, custom_color);

    // Digits, centred in the band above the underline; a pixel-snapped
    // shadow pass first, the state-coloured glyphs on top.
    if size <= 17 {
        // The integer pixel font is the only thing that stays legible here;
        // ≥100°C shows the honest HI marker (exact value in the tooltip).
        let pixel = (size / 8).max(1) as f32;
        segdigits::draw_compact_number(
            &mut pixmap.as_mut(),
            temp,
            s / 2.0 + shadow,
            area_h / 2.0 + shadow,
            pixel,
            shadow_color,
        );
        segdigits::draw_compact_number(
            &mut pixmap.as_mut(),
            temp,
            s / 2.0,
            area_h / 2.0,
            pixel,
            digit_color,
        );
    } else {
        // Seven-segment metrics: regular for 1–2 digits, compacted for 3 so
        // the extra digit trades stroke air rather than glyph height.
        let (width_ratio, gap_ratio, stroke_ratio) = if temp >= 100 {
            (0.50, 0.14, 0.30)
        } else {
            (0.52, 0.16, 0.34)
        };
        let count = if temp >= 100 {
            3.0
        } else if temp >= 10 {
            2.0
        } else {
            1.0
        };
        let width_per_h = count * width_ratio + (count - 1.0) * width_ratio * gap_ratio;
        let digit_h = (s * 0.98 / width_per_h).min(area_h);
        segdigits::draw_number_tech(
            &mut pixmap.as_mut(),
            temp,
            s / 2.0 + shadow,
            area_h / 2.0 + shadow,
            digit_h,
            shadow_color,
            width_ratio,
            gap_ratio,
            stroke_ratio,
        );
        segdigits::draw_number_tech(
            &mut pixmap.as_mut(),
            temp,
            s / 2.0,
            area_h / 2.0,
            digit_h,
            digit_color,
            width_ratio,
            gap_ratio,
            stroke_ratio,
        );
    }

    // Fan underline: faint full-width track, accent fill from the left.
    let y = s - underline_h;
    let mut track = Paint::default();
    track.set_color(if light_scheme {
        Color::from_rgba8(0x1F, 0x29, 0x37, 60)
    } else {
        Color::from_rgba8(0xFF, 0xFF, 0xFF, 55)
    });
    pixmap.fill_rect(
        Rect::from_xywh(0.0, y, s, underline_h).expect("track"),
        &track,
        Transform::identity(),
        None,
    );
    let fill_w = (s * fan_frac.clamp(0.0, 1.0)).round();
    if fill_w >= 1.0 {
        let mut fill = Paint::default();
        fill.set_color(state_color_with_custom(
            profile,
            temp,
            light_scheme,
            custom_color,
        ));
        pixmap.fill_rect(
            Rect::from_xywh(0.0, y, fill_w, underline_h).expect("fill"),
            &fill,
            Transform::identity(),
            None,
        );
    }

    pixmap
}

#[cfg(test)]
fn render_pixmap(size: u32, temp: i64, fan_frac: f32, profile: &str, light_scheme: bool) -> Pixmap {
    render_pixmap_with_custom(size, temp, fan_frac, profile, light_scheme, None)
}

#[cfg(test)]
pub fn render_icon(
    style: IconStyle,
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
) -> ksni::Icon {
    render_icon_with_custom(style, size, temp, fan_frac, profile, light_scheme, None)
}

pub fn render_icon_with_custom(
    style: IconStyle,
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
    custom_color: Option<[u8; 3]>,
) -> ksni::Icon {
    let pixmap = match style {
        IconStyle::Digits => {
            render_pixmap_with_custom(size, temp, fan_frac, profile, light_scheme, custom_color)
        }
        IconStyle::Dial => crate::dial::render_pixmap_with_custom(
            size,
            temp,
            fan_frac,
            profile,
            light_scheme,
            custom_color,
        ),
        IconStyle::ClockworkChronometer
        | IconStyle::CassetteCore
        | IconStyle::CrystalShard
        | IconStyle::OrbitalRelay => crate::artifacts::render_pixmap_with_custom(
            style,
            size,
            temp,
            fan_frac,
            profile,
            light_scheme,
            custom_color,
        ),
        IconStyle::OverheatedTux => crate::tux::render_pixmap_with_custom(
            size,
            temp,
            fan_frac,
            profile,
            light_scheme,
            custom_color,
        ),
        style => crate::collection::render_pixmap_with_custom(
            style,
            size,
            temp,
            fan_frac,
            profile,
            light_scheme,
            custom_color,
        ),
    };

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

#[cfg(test)]
mod tests {
    use super::*;

    /// Pixels of the digit band (everything above the gap + underline).
    fn digit_band(icon: &ksni::Icon) -> Vec<u8> {
        let size = icon.width as usize;
        let (area_h, ..) = bands(size as u32);
        let rows = area_h as usize;
        icon.data[..size * rows * 4].to_vec()
    }

    fn underline_band(icon: &ksni::Icon) -> Vec<u8> {
        let size = icon.width as usize;
        let (_, _, underline) = bands(size as u32);
        let from = size * (size - underline as usize) * 4;
        icon.data[from..].to_vec()
    }

    fn changed_pixels(left: &ksni::Icon, right: &ksni::Icon) -> usize {
        left.data
            .chunks_exact(4)
            .zip(right.data.chunks_exact(4))
            .filter(|(left, right)| left != right)
            .count()
    }

    fn visible_pixels_in_top_quarter(icon: &ksni::Icon) -> usize {
        let size = icon.width as usize;
        icon.data[..size * (size / 4) * 4]
            .chunks_exact(4)
            .filter(|pixel| pixel[0] != 0)
            .count()
    }

    fn pixels_with_panel_contrast(icon: &ksni::Icon, light_scheme: bool) -> usize {
        let background = if light_scheme { 238.0 } else { 35.0 };
        icon.data
            .chunks_exact(4)
            .filter(|pixel| {
                let alpha = f32::from(pixel[0]) / 255.0;
                let foreground = f32::from(pixel[1]) * 0.299
                    + f32::from(pixel[2]) * 0.587
                    + f32::from(pixel[3]) * 0.114;
                let composited = foreground * alpha + background * (1.0 - alpha);
                (composited - background).abs() >= 38.0
            })
            .count()
    }

    #[test]
    fn stable_style_inventory_round_trips_and_unknown_values_use_dial() {
        assert_eq!(
            IconStyle::ALL.len(),
            legionix_core::gui_config::TRAY_ICON_STYLE_VALUES.len()
        );
        let mut labels = std::collections::HashSet::new();
        for (style, value) in IconStyle::ALL
            .into_iter()
            .zip(legionix_core::gui_config::TRAY_ICON_STYLE_VALUES)
        {
            assert_eq!(style.config_value(), value);
            assert_eq!(IconStyle::from_config(value), style);
            for locale in ["en", "uk"] {
                let label = legionix_core::t!(style.label_key(), locale = locale).into_owned();
                assert!(
                    !label.starts_with("tray."),
                    "unresolved {locale} menu label for {style:?}"
                );
                assert!(
                    labels.insert((locale, label)),
                    "duplicate {locale} menu label for {style:?}"
                );
            }
        }
        assert_eq!(
            IconStyle::from_config("hand-edited-unknown"),
            IconStyle::Dial
        );
        assert_eq!(IconStyle::from_config("mecha-crest"), IconStyle::Dial);
        assert_eq!(IconStyle::from_config("soulshot-crystal"), IconStyle::Dial);
        assert_eq!(IconStyle::from_config("brasswork"), IconStyle::Dial);
        assert_eq!(IconStyle::from_config("zone-detector"), IconStyle::Dial);
        assert_eq!(IconStyle::from_config("reactor-hex"), IconStyle::Dial);
    }

    #[test]
    fn every_style_covers_native_sizes_schemes_and_temperature_widths() {
        for style in IconStyle::ALL {
            for &size in SIZES {
                for light in [false, true] {
                    let one = render_icon(style, size, 8, 0.5, "balanced", light);
                    let two = render_icon(style, size, 68, 0.5, "balanced", light);
                    let three = render_icon(style, size, 108, 0.5, "balanced", light);
                    for icon in [&one, &two, &three] {
                        assert_eq!(icon.width, size as i32);
                        assert_eq!(icon.height, size as i32);
                        assert_eq!(icon.data.len(), (size * size * 4) as usize);
                        assert!(
                            pixels_with_panel_contrast(icon, light)
                                >= ((size * size) / 40).max(5) as usize,
                            "{style:?} at {size}px has too little contrast on the {} scheme",
                            if light { "light" } else { "dark" }
                        );
                    }
                    assert_ne!(
                        one.data, two.data,
                        "{style:?} lost 1/2-digit behavior at {size}px"
                    );
                    assert_ne!(
                        two.data, three.data,
                        "{style:?} lost 2/3-digit behavior at {size}px"
                    );
                    assert!(
                        changed_pixels(&one, &two) >= ((size * size) / 64).max(4) as usize,
                        "{style:?} temperature face is too small at {size}px"
                    );
                }
            }
        }
    }

    #[test]
    fn every_style_encodes_fan_fraction_and_profile_accent_at_every_size() {
        for style in IconStyle::ALL {
            for &size in SIZES {
                for light in [false, true] {
                    let stopped = render_icon(style, size, 62, 0.0, "balanced", light);
                    let half = render_icon(style, size, 62, 0.5, "balanced", light);
                    let full = render_icon(style, size, 62, 1.0, "balanced", light);
                    assert_ne!(
                        stopped.data, half.data,
                        "{style:?} ignores partial fan speed at {size}px"
                    );
                    assert_ne!(
                        half.data, full.data,
                        "{style:?} cannot distinguish half/full fan at {size}px"
                    );
                    let performance = render_icon(style, size, 62, 1.0, "performance", light);
                    assert_ne!(
                        full.data, performance.data,
                        "{style:?} ignores the profile accent at {size}px"
                    );
                }
            }
        }
    }

    #[test]
    fn every_style_keeps_extreme_custom_colours_legible_on_both_schemes() {
        for style in IconStyle::ALL {
            for &size in SIZES {
                for light in [false, true] {
                    let black = render_icon_with_custom(
                        style,
                        size,
                        62,
                        0.72,
                        "custom",
                        light,
                        Some([0, 0, 0]),
                    );
                    let white = render_icon_with_custom(
                        style,
                        size,
                        62,
                        0.72,
                        "custom",
                        light,
                        Some([255, 255, 255]),
                    );
                    assert_ne!(
                        black.data, white.data,
                        "{style:?} drops extreme custom colours at {size}px"
                    );
                    for (name, icon) in [("black", &black), ("white", &white)] {
                        assert!(
                            pixels_with_panel_contrast(icon, light)
                                >= ((size * size) / 40).max(5) as usize,
                            "{style:?} {name} custom colour loses contrast at {size}px on the {} scheme",
                            if light { "light" } else { "dark" }
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn collection_has_distinct_panel_size_compositions() {
        let mut signatures = std::collections::HashSet::new();
        for style in IconStyle::ALL {
            let icon = render_icon(style, 24, 68, 0.55, "balanced", false);
            assert!(
                signatures.insert(icon.data),
                "{style:?} duplicates another theme's 24px composition"
            );
        }
    }

    #[test]
    fn overheated_tux_adds_a_steam_wisp_at_each_thermal_threshold() {
        let visible = |temp| {
            visible_pixels_in_top_quarter(&render_icon(
                IconStyle::OverheatedTux,
                64,
                temp,
                0.5,
                "balanced",
                false,
            ))
        };
        let cool = visible(74);
        let one_wisp = visible(75);
        let two_wisps = visible(84);
        let three_wisps = visible(92);
        assert!(one_wisp > cool, "75°C must add the first steam wisp");
        assert!(two_wisps > one_wisp, "84°C must add the second steam wisp");
        assert!(
            three_wisps > two_wisps,
            "92°C must add the third steam wisp"
        );
    }

    #[test]
    fn renders_temperature_at_every_advertised_size() {
        for &size in SIZES {
            let icon = render_icon(IconStyle::Digits, size, 88, 0.75, "balanced", false);
            assert_eq!(icon.width, size as i32);
            assert_eq!(icon.height, size as i32);
            assert_eq!(icon.data.len(), (size * size * 4) as usize);
            assert!(
                digit_band(&icon)
                    != digit_band(&render_icon(
                        IconStyle::Digits,
                        size,
                        11,
                        0.75,
                        "balanced",
                        false
                    )),
                "{size}px icon lost its temperature glyphs"
            );
        }
    }

    #[test]
    fn digits_stay_fixed_while_the_fan_gauge_animates() {
        for &size in SIZES {
            let no_fan = render_icon(IconStyle::Digits, size, 88, 0.0, "balanced", false);
            let full_fan = render_icon(IconStyle::Digits, size, 88, 1.0, "balanced", false);
            assert_eq!(
                digit_band(&no_fan),
                digit_band(&full_fan),
                "{size}px digit band changes with fan speed"
            );
        }
    }

    #[test]
    fn underline_tracks_fan_fraction_and_profile() {
        for &size in SIZES {
            let low = render_icon(IconStyle::Digits, size, 88, 0.25, "balanced", false);
            let high = render_icon(IconStyle::Digits, size, 88, 1.0, "balanced", false);
            assert_ne!(
                underline_band(&low),
                underline_band(&high),
                "{size}px underline ignores fan fraction"
            );
            let other_profile = render_icon(IconStyle::Digits, size, 88, 1.0, "performance", false);
            assert_ne!(
                underline_band(&high),
                underline_band(&other_profile),
                "{size}px underline ignores the profile accent"
            );
        }
    }

    #[test]
    fn state_color_blends_accent_into_red_with_temperature() {
        for light in [false, true] {
            let cool = state_color("balanced", 60, light);
            let mid = state_color("balanced", 86, light);
            let hot = state_color("balanced", 99, light);
            assert_eq!(
                cool,
                accent("balanced", light),
                "cool digits keep the accent"
            );
            assert_eq!(
                hot,
                state_color("performance", 99, light),
                "full red is profile-independent"
            );
            assert!(
                mid.red() > cool.red() && mid.red() < hot.red(),
                "mid-range blends"
            );
            assert!(mid.green() < cool.green(), "green fades on the way to red");
        }
    }

    #[test]
    fn custom_preset_colour_drives_both_artwork_styles_only_in_custom_mode() {
        let violet = Some([0x7C, 0x3A, 0xED]);
        for style in IconStyle::ALL {
            let default = render_icon_with_custom(style, 24, 62, 0.72, "custom", false, None);
            let overridden = render_icon_with_custom(style, 24, 62, 0.72, "custom", false, violet);
            assert_ne!(
                default.data, overridden.data,
                "{style:?} ignores the active preset colour"
            );

            let balanced = render_icon_with_custom(style, 24, 62, 0.72, "balanced", false, None);
            let balanced_with_override =
                render_icon_with_custom(style, 24, 62, 0.72, "balanced", false, violet);
            assert_eq!(
                balanced.data, balanced_with_override.data,
                "{style:?} leaked Custom preset colour into another profile"
            );
        }
    }

    #[test]
    fn extreme_custom_colours_get_scheme_contrast_backing() {
        assert_ne!(
            glyph_shadow_color_with_custom(false, Some([0, 0, 0])),
            glyph_shadow_color(false),
            "black must not disappear on a dark panel"
        );
        assert_ne!(
            glyph_shadow_color_with_custom(true, Some([255, 255, 255])),
            glyph_shadow_color(true),
            "white must not disappear on a light panel"
        );
    }

    #[test]
    fn digits_fill_most_of_the_glyph_band() {
        // The whole point of the flat layout: panel-size digits must span
        // nearly the full canvas height like neighbouring status glyphs.
        for &size in &[16_u32, 20, 22, 24, 32, 44, 48] {
            let icon = render_icon(IconStyle::Digits, size, 88, 0.0, "balanced", false);
            let s = size as usize;
            let mut min_y = s;
            let mut max_y = 0;
            for (index, px) in icon.data.chunks_exact(4).enumerate() {
                if px[0] > 128 {
                    let y = index / s;
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
            let (area_h, ..) = bands(size);
            let coverage = (max_y - min_y + 1) as f32 / area_h;
            assert!(
                coverage >= 0.55,
                "{size}px digits cover only {coverage:.2} of the glyph band"
            );
        }
    }

    #[test]
    #[ignore = "developer aid: writes /tmp/legionix-tray-preview-<style>.png"]
    fn writes_visual_preview_sheet() {
        for style in IconStyle::ALL {
            write_preview_sheet(style);
        }
    }

    fn write_preview_sheet(style: IconStyle) {
        let preview_sizes = [16_u32, 20, 22, 24, 32, 40, 44, 48, 64];
        let cell_w = 128;
        let row_h = 152;
        // Rows cover the colour states: cool (profile accent), mid-blend,
        // and full alarm red, on both panel schemes.
        let variants = [(false, 55), (false, 88), (true, 55), (true, 100)];
        let mut sheet = Pixmap::new(
            cell_w * preview_sizes.len() as u32,
            row_h * variants.len() as u32,
        )
        .expect("preview sheet");

        for (row, (light_scheme, temp)) in variants.into_iter().enumerate() {
            let background = if light_scheme {
                Color::from_rgba8(232, 235, 240, 255)
            } else {
                Color::from_rgba8(38, 40, 46, 255)
            };
            let rect = tiny_skia::Rect::from_xywh(
                0.0,
                row as f32 * row_h as f32,
                sheet.width() as f32,
                row_h as f32,
            )
            .expect("preview background");
            let mut background_paint = Paint::default();
            background_paint.set_color(background);
            sheet.fill_rect(rect, &background_paint, Transform::identity(), None);

            for (column, size) in preview_sizes.into_iter().enumerate() {
                let icon = match style {
                    IconStyle::Digits => {
                        render_pixmap(size, temp, 0.72, "performance", light_scheme)
                    }
                    IconStyle::Dial => {
                        crate::dial::render_pixmap(size, temp, 0.72, "performance", light_scheme)
                    }
                    IconStyle::ClockworkChronometer
                    | IconStyle::CassetteCore
                    | IconStyle::CrystalShard
                    | IconStyle::OrbitalRelay => crate::artifacts::render_pixmap_with_custom(
                        style,
                        size,
                        temp,
                        0.72,
                        "performance",
                        light_scheme,
                        None,
                    ),
                    IconStyle::OverheatedTux => crate::tux::render_pixmap_with_custom(
                        size,
                        temp,
                        0.72,
                        "performance",
                        light_scheme,
                        None,
                    ),
                    style => crate::collection::render_pixmap_with_custom(
                        style,
                        size,
                        temp,
                        0.72,
                        "performance",
                        light_scheme,
                        None,
                    ),
                };
                let zoom = (96.0 / size as f32).max(1.0);
                let x = column as f32 * cell_w as f32 + (cell_w as f32 - size as f32 * zoom) / 2.0;
                let y = row as f32 * row_h as f32 + (row_h as f32 - size as f32 * zoom) / 2.0;
                let paint = PixmapPaint {
                    quality: FilterQuality::Nearest,
                    ..PixmapPaint::default()
                };
                let display_size = (size as f32 * zoom).round() as u32;
                let mut enlarged =
                    Pixmap::new(display_size, display_size).expect("enlarged preview icon");
                enlarged.draw_pixmap(
                    0,
                    0,
                    icon.as_ref(),
                    &paint,
                    Transform::from_scale(zoom, zoom),
                    None,
                );
                sheet.draw_pixmap(
                    x.round() as i32,
                    y.round() as i32,
                    enlarged.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
        }

        sheet
            .save_png(format!(
                "/tmp/legionix-tray-preview-{}.png",
                style.config_value()
            ))
            .expect("save tray preview");
    }
}
