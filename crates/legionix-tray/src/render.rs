//! Icon rendering — a flat, panel-native temperature gauge drawn with
//! `tiny-skia`.
//!
//! The artwork is deliberately flat: no gradients, shadows or backing disc.
//! GNOME's top bar (and most other panels) composites small flat symbolic
//! icons; painterly depth at 16–24 px just reads as blur. A transparent
//! centre with high-contrast digits and a single accent-coloured arc stays
//! crisp at every advertised size and blends with the panel like a native
//! indicator.

use tiny_skia::{Color, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
#[cfg(test)]
use tiny_skia::{FilterQuality, PixmapPaint};

use crate::segdigits;

// Native logical and HiDPI targets used by common SNI hosts. GNOME's
// AppIndicator extension sorts pixmaps by area and selects the smallest one
// large enough for `icon-size * ceil(scale)`, so its user-selectable 20/22px
// sizes need explicit 40/44px variants. Ascending order remains friendliest
// to simpler hosts; 256px is retained for extra-large non-GNOME panels.
pub const SIZES: &[u32] = &[16, 20, 22, 24, 32, 40, 44, 48, 64, 96, 128, 192, 256];

/// Flat accent colour per power profile. The light-scheme variants are the
/// deeper shades so the arc keeps contrast on light panels; dark panels get
/// the brighter ones.
fn accent(profile: &str, light_scheme: bool) -> Color {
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

#[derive(Clone, Copy)]
struct Layout {
    center: f32,
    radius: f32,
    stroke_w: f32,
    digit_h: f32,
    recipe: Recipe,
}

#[derive(Clone, Copy)]
struct Recipe {
    padding: f32,
    stroke: f32,
    safe_gap: f32,
    digit_scale: f32,
    digit_width: f32,
    digit_gap: f32,
    segment_stroke: f32,
}

/// Geometry scales linearly with size; the `max()` floors keep hairlines
/// from vanishing at 16 px. Flat paint needs no per-size hand tuning.
fn recipe(size: u32) -> Recipe {
    let s = size as f32;
    Recipe {
        padding: (s * 0.055).max(0.8),
        stroke: (s * 0.09).max(1.7),
        safe_gap: (s * 0.045).max(0.8),
        digit_scale: 0.95,
        digit_width: 0.58,
        digit_gap: 0.26,
        segment_stroke: 0.26,
    }
}

fn width_per_h(temp: i64, recipe: Recipe) -> f32 {
    let count = match temp.clamp(0, 999) {
        100..=999 => 3,
        10..=99 => 2,
        _ => 1,
    };
    count as f32 * recipe.digit_width + (count as f32 - 1.0) * recipe.digit_width * recipe.digit_gap
}

impl Layout {
    fn new(size: u32, temp: i64) -> Self {
        let mut recipe = recipe(size);
        // Three digits need a slightly compacted glyph recipe just above the
        // panel sizes; at 24px and below the compact pixel-font path takes
        // over entirely, so no 7-segment tuning is needed there.
        if temp.clamp(0, 999) >= 100 && (25..=32).contains(&size) {
            recipe.digit_width = 0.54;
            recipe.digit_gap = 0.19;
            recipe.segment_stroke = 0.24;
            recipe.digit_scale = 0.92;
        }
        let s = size as f32;
        let center = s / 2.0;
        let stroke_w = recipe.stroke;
        let radius = center - recipe.padding - stroke_w * 0.5;

        // The complete digit bounding box, including all of its corners, must
        // fit inside a circle that is separated from the ring's inner edge by
        // safe_gap. This is stricter than width-only sizing and guarantees
        // that 1/2/3-digit temperatures never touch or overlap the gauge.
        let safe_radius = radius - stroke_w * 0.5 - recipe.safe_gap;
        let width_per_h = width_per_h(temp, recipe);
        let digit_h =
            2.0 * safe_radius / (width_per_h * width_per_h + 1.0).sqrt() * recipe.digit_scale;

        Self {
            center,
            radius,
            stroke_w,
            digit_h,
            recipe,
        }
    }
}

fn circle(cx: f32, cy: f32, radius: f32) -> tiny_skia::Path {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, radius);
    pb.finish().expect("circle")
}

fn render_pixmap(size: u32, temp: i64, fan_frac: f32, profile: &str, light_scheme: bool) -> Pixmap {
    let mut pixmap = Pixmap::new(size, size).expect("pixmap");
    let layout = Layout::new(size, temp);
    let Layout {
        center,
        radius,
        stroke_w,
        digit_h,
        recipe,
    } = layout;

    let stroke = Stroke {
        width: stroke_w,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    // Faint full-circle track so the gauge reads as a dial even at 0% fan.
    let mut track = Paint::default();
    track.set_color(if light_scheme {
        Color::from_rgba8(0x1F, 0x29, 0x37, 80)
    } else {
        Color::from_rgba8(0xFF, 0xFF, 0xFF, 70)
    });
    track.anti_alias = true;
    pixmap.as_mut().stroke_path(
        &circle(center, center, radius),
        &track,
        &stroke,
        Transform::identity(),
        None,
    );

    // Fan-speed arc, clockwise from 12 o'clock, in the flat profile accent.
    let fraction = fan_frac.clamp(0.0, 1.0);
    if fraction > 0.0 {
        let steps = ((fraction * 96.0).ceil() as usize).max(2);
        let mut pb = PathBuilder::new();
        for i in 0..=steps {
            let angle = -90.0_f32.to_radians()
                + fraction * std::f32::consts::TAU * (i as f32 / steps as f32);
            let (sin, cos) = angle.sin_cos();
            let (x, y) = (center + radius * cos, center + radius * sin);
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        if let Some(path) = pb.finish() {
            let mut arc = Paint::default();
            arc.set_color(accent(profile, light_scheme));
            arc.anti_alias = true;
            pixmap
                .as_mut()
                .stroke_path(&path, &arc, &stroke, Transform::identity(), None);
        }
    }

    let digit_color = if light_scheme {
        Color::from_rgba8(0x14, 0x18, 0x20, 255)
    } else {
        Color::from_rgba8(0xFF, 0xFF, 0xFF, 255)
    };
    // 16px always uses the integer pixel font; 17–24px falls back to it for
    // three-digit temperatures, where pixel-snapped seven-segment rails
    // collide and the glyphs smear together.
    if size == 16 || (size <= 24 && temp.clamp(0, 999) >= 100) {
        segdigits::draw_compact_number(
            &mut pixmap.as_mut(),
            temp.clamp(0, 999) as u32,
            center,
            center,
            digit_color,
        );
    } else {
        segdigits::draw_number_styled(
            &mut pixmap.as_mut(),
            temp.clamp(0, 999) as u32,
            center,
            center,
            digit_h,
            digit_color,
            recipe.digit_width,
            recipe.digit_gap,
            recipe.segment_stroke,
        );
    }

    pixmap
}

pub fn render_icon(
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
) -> ksni::Icon {
    let pixmap = render_pixmap(size, temp, fan_frac, profile, light_scheme);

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

    fn centre_pixels(icon: &ksni::Icon) -> Vec<u8> {
        let size = icon.width as usize;
        // The middle 3/8 is well inside the ring at every advertised size.
        // This is the area reserved for the temperature glyphs.
        let start = size * 5 / 16;
        let end = size * 11 / 16;
        icon.data
            .chunks_exact(4)
            .enumerate()
            .filter_map(|(index, pixel)| {
                let x = index % size;
                let y = index / size;
                (x >= start && x < end && y >= start && y < end).then_some(pixel)
            })
            .flatten()
            .copied()
            .collect()
    }

    #[test]
    fn renders_temperature_in_the_centre_at_every_advertised_size() {
        for size in SIZES {
            let icon = render_icon(*size, 88, 0.75, "balanced", false);
            assert_eq!(icon.width, *size as i32);
            assert_eq!(icon.height, *size as i32);
            assert_eq!(icon.data.len(), (*size * *size * 4) as usize);
            assert!(
                centre_pixels(&icon)
                    != centre_pixels(&render_icon(*size, 11, 0.75, "balanced", false)),
                "{size}px icon lost its temperature glyphs"
            );
        }
    }

    #[test]
    fn sixteen_pixel_icon_keeps_temperature_separate_from_the_outer_gauge() {
        let no_fan = render_icon(16, 88, 0.0, "balanced", false);
        let full_fan = render_icon(16, 88, 1.0, "balanced", false);
        // The centre stays unchanged while the fan gauge animates around it.
        // This covers the GNOME/AppIndicator 16px path where the old
        // implementation omitted the temperature outright.
        assert_eq!(centre_pixels(&no_fan), centre_pixels(&full_fan));
    }

    #[test]
    fn compact_icon_keeps_a_soft_unclipped_outer_edge() {
        for light_scheme in [false, true] {
            let icon = render_icon(16, 88, 1.0, "performance", light_scheme);
            let size = icon.width as usize;
            let max_edge_alpha = icon
                .data
                .chunks_exact(4)
                .enumerate()
                .filter_map(|(index, pixel)| {
                    let x = index % size;
                    let y = index / size;
                    (x == 0 || y == 0 || x + 1 == size || y + 1 == size).then_some(pixel[0])
                })
                .max()
                .unwrap_or_default();
            assert!(
                max_edge_alpha < 250,
                "16px icon reaches the canvas edge opaquely ({max_edge_alpha})"
            );
        }
    }

    #[test]
    fn every_temperature_keeps_a_hard_gap_from_the_ring() {
        for &size in SIZES {
            for temp in [8, 88, 188] {
                let layout = Layout::new(size, temp);
                let width_per_h = width_per_h(temp, layout.recipe);
                let digit_half_diagonal =
                    layout.digit_h * (width_per_h * width_per_h + 1.0).sqrt() / 2.0;
                let ring_inner_edge = layout.radius - layout.stroke_w * 0.5;
                let visible_gap = ring_inner_edge - digit_half_diagonal;
                let safe_gap = layout.recipe.safe_gap;

                assert!(
                    visible_gap >= safe_gap,
                    "{temp} at {size}px leaves only {visible_gap:.2}px; required {:.2}px",
                    safe_gap
                );
            }
        }
    }

    #[test]
    #[ignore = "developer aid: writes /tmp/legionix-tray-preview.png"]
    fn writes_visual_preview_sheet() {
        let preview_sizes = [16_u32, 20, 22, 24, 32, 40, 44, 48, 64];
        let cell_w = 128;
        let row_h = 152;
        let variants = [(false, 88), (false, 100), (true, 88), (true, 100)];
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
                let icon = render_pixmap(size, temp, 0.72, "performance", light_scheme);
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
            .save_png("/tmp/legionix-tray-preview.png")
            .expect("save tray preview");
    }
}
