//! Icon rendering — panel-native temperature digits drawn with `tiny-skia`.
//!
//! The artwork is a flat metric readout: the temperature fills the canvas at
//! the same visual height as neighbouring panel glyphs, with a thin
//! accent-coloured underline showing fan speed (its colour encodes the power
//! profile). No dial, gradients or shadows — a ring inscribes the digits in
//! a circle and shrinks them to half the height of every other icon in a
//! 16px GNOME panel slot, which reads as a speck next to full-height
//! symbolic icons.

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

/// Which artwork the tray renders; persisted as `tray_icon_style` in
/// gui.json ("digits" / "dial").
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum IconStyle {
    #[default]
    Digits,
    Dial,
}

impl IconStyle {
    pub fn from_config(value: &str) -> Self {
        match value {
            "dial" => Self::Dial,
            _ => Self::Digits,
        }
    }

    pub fn config_value(self) -> &'static str {
        match self {
            Self::Digits => "digits",
            Self::Dial => "dial",
        }
    }
}

/// Flat accent colour per power profile. The light-scheme variants are the
/// deeper shades so the accent keeps contrast on light panels; dark
/// panels get the brighter ones. Shared by both icon styles.
pub(crate) fn accent(profile: &str, light_scheme: bool) -> Color {
    let (r, g, b) = match (profile, light_scheme) {
        ("low-power" | "quiet", true) => (0x25, 0x63, 0xEB),
        ("low-power" | "quiet", false) => (0x60, 0xA5, 0xFA),
        ("balanced", true) => (0x16, 0xA3, 0x4A),
        ("balanced", false) => (0x4A, 0xDE, 0x80),
        ("performance", true) => (0xEA, 0x58, 0x0C),
        ("performance", false) => (0xFB, 0x92, 0x3C),
        ("custom" | "max-power", true) => (0xC0, 0x26, 0xD3),
        ("custom" | "max-power", false) => (0xE8, 0x79, 0xF9),
        (_, true) => (0x4B, 0x55, 0x63),
        (_, false) => (0x9C, 0xA3, 0xAF),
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

pub(crate) fn state_color(profile: &str, temp: u32, light_scheme: bool) -> Color {
    let base = accent(profile, light_scheme);
    let red = if light_scheme {
        Color::from_rgba8(0xD3, 0x1F, 0x16, 255)
    } else {
        Color::from_rgba8(0xFF, 0x45, 0x3A, 255)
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

/// Vertical split of the canvas: digits above, fan underline below, one
/// pixel-snapped gap between. Returns (digit_area_h, gap, underline_h).
fn bands(size: u32) -> (f32, f32, f32) {
    let s = size as f32;
    let underline = (s * 0.10).round().max(1.0);
    let gap = (s * 0.08).round().max(1.0);
    (s - underline - gap, gap, underline)
}

fn render_pixmap(size: u32, temp: i64, fan_frac: f32, profile: &str, light_scheme: bool) -> Pixmap {
    let mut pixmap = Pixmap::new(size, size).expect("pixmap");
    let s = size as f32;
    let temp = temp.clamp(0, 999) as u32;
    let (area_h, _gap, underline_h) = bands(size);

    let digit_color = state_color(profile, temp, light_scheme);
    let shadow = glyph_shadow_offset(size);
    let shadow_color = glyph_shadow_color(light_scheme);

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
            (0.52, 0.16, 0.24)
        } else {
            (0.58, 0.26, 0.26)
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
        segdigits::draw_number_styled(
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
        segdigits::draw_number_styled(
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
        fill.set_color(state_color(profile, temp, light_scheme));
        pixmap.fill_rect(
            Rect::from_xywh(0.0, y, fill_w, underline_h).expect("fill"),
            &fill,
            Transform::identity(),
            None,
        );
    }

    pixmap
}

pub fn render_icon(
    style: IconStyle,
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
) -> ksni::Icon {
    let pixmap = match style {
        IconStyle::Digits => render_pixmap(size, temp, fan_frac, profile, light_scheme),
        IconStyle::Dial => crate::dial::render_pixmap(size, temp, fan_frac, profile, light_scheme),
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
    #[ignore = "developer aid: writes /tmp/legionix-tray-preview-{digits,dial}.png"]
    fn writes_visual_preview_sheet() {
        for style in [IconStyle::Digits, IconStyle::Dial] {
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
