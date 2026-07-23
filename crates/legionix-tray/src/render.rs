//! Icon rendering — a scale-aware thermal medallion drawn with `tiny-skia`.

use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, PathBuilder, Pixmap,
    Point, RadialGradient, SpreadMode, Stroke, Transform,
};
#[cfg(test)]
use tiny_skia::{FilterQuality, PixmapPaint};

use crate::segdigits;

// Native logical and HiDPI targets used by common SNI hosts. GNOME's
// AppIndicator extension sorts pixmaps by area and selects the smallest one
// large enough for `icon-size * ceil(scale)`, so its user-selectable 20/22px
// sizes need explicit 40/44px variants. Ascending order remains friendliest
// to simpler hosts; 256px is retained for extra-large non-GNOME panels.
pub const SIZES: &[u32] = &[16, 20, 22, 24, 32, 40, 44, 48, 64, 96, 128, 192, 256];

#[derive(Clone, Copy)]
struct Accent {
    highlight: Color,
    base: Color,
    deep: Color,
}

fn accent(profile: &str, light_scheme: bool) -> Accent {
    match (profile, light_scheme) {
        ("low-power" | "quiet", true) => Accent {
            highlight: Color::from_rgba8(0x60, 0xA5, 0xFA, 255),
            base: Color::from_rgba8(0x25, 0x63, 0xEB, 255),
            deep: Color::from_rgba8(0x1E, 0x3A, 0x8A, 255),
        },
        ("low-power" | "quiet", false) => Accent {
            highlight: Color::from_rgba8(0xBA, 0xE6, 0xFD, 255),
            base: Color::from_rgba8(0x60, 0xA5, 0xFA, 255),
            deep: Color::from_rgba8(0x25, 0x63, 0xEB, 255),
        },
        ("balanced", true) => Accent {
            highlight: Color::from_rgba8(0x86, 0xEF, 0xAC, 255),
            base: Color::from_rgba8(0x16, 0xA3, 0x4A, 255),
            deep: Color::from_rgba8(0x14, 0x53, 0x2D, 255),
        },
        ("balanced", false) => Accent {
            highlight: Color::from_rgba8(0xD9, 0xFC, 0xC8, 255),
            base: Color::from_rgba8(0x7F, 0xA6, 0x6F, 255),
            deep: Color::from_rgba8(0x3F, 0x62, 0x3B, 255),
        },
        ("performance", true) => Accent {
            highlight: Color::from_rgba8(0xFD, 0xBA, 0x74, 255),
            base: Color::from_rgba8(0xEA, 0x58, 0x0C, 255),
            deep: Color::from_rgba8(0x9A, 0x34, 0x12, 255),
        },
        ("performance", false) => Accent {
            highlight: Color::from_rgba8(0xFE, 0xD7, 0xA3, 255),
            base: Color::from_rgba8(0xFB, 0x92, 0x3C, 255),
            deep: Color::from_rgba8(0xC2, 0x41, 0x0C, 255),
        },
        ("custom" | "max-power", true) => Accent {
            highlight: Color::from_rgba8(0xF0, 0xAB, 0xFC, 255),
            base: Color::from_rgba8(0xC0, 0x26, 0xD3, 255),
            deep: Color::from_rgba8(0x70, 0x19, 0xA8, 255),
        },
        ("custom" | "max-power", false) => Accent {
            highlight: Color::from_rgba8(0xF5, 0xD0, 0xFE, 255),
            base: Color::from_rgba8(0xD9, 0x46, 0xEF, 255),
            deep: Color::from_rgba8(0x93, 0x33, 0xEA, 255),
        },
        (_, true) => Accent {
            highlight: Color::from_rgba8(0xD1, 0xD5, 0xDB, 255),
            base: Color::from_rgba8(0x6B, 0x72, 0x80, 255),
            deep: Color::from_rgba8(0x1F, 0x29, 0x37, 255),
        },
        (_, false) => Accent {
            highlight: Color::from_rgba8(0xF3, 0xF4, 0xF6, 255),
            base: Color::from_rgba8(0x9C, 0xA3, 0xAF, 255),
            deep: Color::from_rgba8(0x4B, 0x55, 0x63, 255),
        },
    }
}

fn with_alpha(color: Color, alpha: u8) -> Color {
    Color::from_rgba(
        color.red(),
        color.green(),
        color.blue(),
        alpha as f32 / 255.0,
    )
    .expect("valid alpha")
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
    glow_width: f32,
    glow_alpha: u8,
    rim_alpha_light: u8,
    rim_alpha_dark: u8,
}

/// Pixel-fitted artwork recipes. Every advertised SNI pixmap is drawn at its
/// final physical resolution with its own geometry; no finished bitmap is
/// scaled into another size.
fn recipe(size: u32) -> Recipe {
    match size {
        16 => Recipe {
            padding: 1.4,
            stroke: 1.85,
            safe_gap: 0.85,
            digit_scale: 0.90,
            digit_width: 0.55,
            digit_gap: 0.20,
            segment_stroke: 0.27,
            glow_width: 1.16,
            glow_alpha: 34,
            rim_alpha_light: 42,
            rim_alpha_dark: 70,
        },
        20 => Recipe {
            padding: 1.25,
            stroke: 2.10,
            safe_gap: 0.95,
            digit_scale: 0.91,
            digit_width: 0.56,
            digit_gap: 0.21,
            segment_stroke: 0.265,
            glow_width: 1.18,
            glow_alpha: 40,
            rim_alpha_light: 46,
            rim_alpha_dark: 76,
        },
        22 => Recipe {
            padding: 1.40,
            stroke: 2.22,
            safe_gap: 1.00,
            digit_scale: 0.92,
            digit_width: 0.56,
            digit_gap: 0.22,
            segment_stroke: 0.26,
            glow_width: 1.19,
            glow_alpha: 43,
            rim_alpha_light: 48,
            rim_alpha_dark: 80,
        },
        24 => Recipe {
            padding: 1.55,
            stroke: 2.35,
            safe_gap: 1.05,
            digit_scale: 0.92,
            digit_width: 0.57,
            digit_gap: 0.22,
            segment_stroke: 0.255,
            glow_width: 1.20,
            glow_alpha: 46,
            rim_alpha_light: 50,
            rim_alpha_dark: 84,
        },
        32 => Recipe {
            padding: 2.10,
            stroke: 3.00,
            safe_gap: 1.25,
            digit_scale: 0.93,
            digit_width: 0.57,
            digit_gap: 0.24,
            segment_stroke: 0.26,
            glow_width: 1.23,
            glow_alpha: 52,
            rim_alpha_light: 54,
            rim_alpha_dark: 90,
        },
        40 => Recipe {
            padding: 2.75,
            stroke: 3.55,
            safe_gap: 1.45,
            digit_scale: 0.94,
            digit_width: 0.58,
            digit_gap: 0.25,
            segment_stroke: 0.25,
            glow_width: 1.26,
            glow_alpha: 58,
            rim_alpha_light: 58,
            rim_alpha_dark: 96,
        },
        44 => Recipe {
            padding: 3.00,
            stroke: 3.85,
            safe_gap: 1.55,
            digit_scale: 0.94,
            digit_width: 0.58,
            digit_gap: 0.25,
            segment_stroke: 0.245,
            glow_width: 1.27,
            glow_alpha: 60,
            rim_alpha_light: 59,
            rim_alpha_dark: 98,
        },
        48 => Recipe {
            padding: 3.30,
            stroke: 4.10,
            safe_gap: 1.65,
            digit_scale: 0.945,
            digit_width: 0.58,
            digit_gap: 0.26,
            segment_stroke: 0.24,
            glow_width: 1.28,
            glow_alpha: 62,
            rim_alpha_light: 60,
            rim_alpha_dark: 100,
        },
        64 => Recipe {
            padding: 4.50,
            stroke: 5.25,
            safe_gap: 2.00,
            digit_scale: 0.95,
            digit_width: 0.59,
            digit_gap: 0.27,
            segment_stroke: 0.235,
            glow_width: 1.30,
            glow_alpha: 66,
            rim_alpha_light: 62,
            rim_alpha_dark: 104,
        },
        96 => Recipe {
            padding: 7.00,
            stroke: 7.60,
            safe_gap: 2.80,
            digit_scale: 0.955,
            digit_width: 0.59,
            digit_gap: 0.28,
            segment_stroke: 0.23,
            glow_width: 1.32,
            glow_alpha: 70,
            rim_alpha_light: 64,
            rim_alpha_dark: 108,
        },
        128 => Recipe {
            padding: 9.50,
            stroke: 9.80,
            safe_gap: 3.60,
            digit_scale: 0.96,
            digit_width: 0.60,
            digit_gap: 0.28,
            segment_stroke: 0.225,
            glow_width: 1.33,
            glow_alpha: 72,
            rim_alpha_light: 66,
            rim_alpha_dark: 110,
        },
        192 => Recipe {
            padding: 14.50,
            stroke: 14.20,
            safe_gap: 5.20,
            digit_scale: 0.965,
            digit_width: 0.60,
            digit_gap: 0.29,
            segment_stroke: 0.22,
            glow_width: 1.34,
            glow_alpha: 74,
            rim_alpha_light: 68,
            rim_alpha_dark: 112,
        },
        256 => Recipe {
            padding: 19.50,
            stroke: 18.60,
            safe_gap: 6.80,
            digit_scale: 0.97,
            digit_width: 0.60,
            digit_gap: 0.30,
            segment_stroke: 0.215,
            glow_width: 1.35,
            glow_alpha: 76,
            rim_alpha_light: 70,
            rim_alpha_dark: 114,
        },
        other => {
            let s = other as f32;
            Recipe {
                padding: s * 0.075,
                stroke: s * 0.08,
                safe_gap: (s * 0.035).max(0.8),
                digit_scale: 0.94,
                digit_width: 0.58,
                digit_gap: 0.26,
                segment_stroke: 0.24,
                glow_width: 1.28,
                glow_alpha: 60,
                rim_alpha_light: 58,
                rim_alpha_dark: 98,
            }
        }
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
        if temp.clamp(0, 999) >= 100 {
            // Three digits need their own compact glyph recipe at panel sizes;
            // squeezing the two-digit strokes made 100 look like three blocks.
            match size {
                0..=16 => {
                    recipe.digit_width = 0.58;
                    recipe.digit_gap = 0.02;
                    recipe.segment_stroke = 0.27;
                    recipe.digit_scale = 0.82;
                }
                17..=20 => {
                    recipe.digit_width = 0.50;
                    recipe.digit_gap = 0.13;
                    recipe.segment_stroke = 0.23;
                    recipe.digit_scale = 0.88;
                }
                21..=24 => {
                    recipe.digit_width = 0.52;
                    recipe.digit_gap = 0.16;
                    recipe.segment_stroke = 0.235;
                    recipe.digit_scale = 0.90;
                }
                25..=32 => {
                    recipe.digit_width = 0.54;
                    recipe.digit_gap = 0.19;
                    recipe.segment_stroke = 0.24;
                    recipe.digit_scale = 0.92;
                }
                _ => {}
            }
        }
        let s = size as f32;
        let center = s / 2.0;
        let stroke_w = recipe.stroke;
        let radius = center - recipe.padding;
        let width_per_h = width_per_h(temp, recipe);

        // The complete digit bounding box, including all of its corners, must
        // fit inside a circle that is separated from the ring's inner edge by
        // safe_gap. This is stricter than width-only sizing and guarantees
        // that 1/2/3-digit temperatures never touch or overlap the gauge.
        // The 1.38× arc glow is part of the visible ring, so reserve against
        // its inner edge rather than only the nominal gauge stroke.
        let safe_radius = radius - stroke_w * recipe.glow_width * 0.5 - recipe.safe_gap;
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
    let s = size as f32;
    let layout = Layout::new(size, temp);
    let Layout {
        center,
        radius,
        stroke_w,
        digit_h,
        recipe,
        ..
    } = layout;
    let accent = accent(profile, light_scheme);

    let centre_radius = radius - stroke_w * 0.52;
    let centre_circle = circle(center, center, centre_radius);

    // A restrained lower rim gives the medallion depth without relying on an
    // external drop shadow, which tray hosts may clip against arbitrary panel
    // backgrounds.
    let mut lower_rim = Paint::default();
    lower_rim.set_color(Color::from_rgba8(
        0,
        0,
        0,
        if light_scheme {
            recipe.rim_alpha_light
        } else {
            recipe.rim_alpha_dark
        },
    ));
    pixmap.as_mut().fill_path(
        &circle(
            center,
            center + stroke_w * 0.24,
            centre_radius + stroke_w * 0.12,
        ),
        &lower_rim,
        FillRule::Winding,
        Transform::identity(),
        None,
    );

    // The off-centre radial gradient reads as a softly lit instrument face.
    // It remains subtle enough that compact, downsampled variants retain
    // clear digit contrast.
    let (centre_hi, centre_mid, centre_lo) = if light_scheme {
        (
            Color::from_rgba8(255, 255, 255, 255),
            Color::from_rgba8(239, 242, 247, 255),
            Color::from_rgba8(201, 207, 218, 255),
        )
    } else {
        (
            Color::from_rgba8(70, 72, 82, 255),
            Color::from_rgba8(31, 32, 38, 255),
            Color::from_rgba8(12, 13, 17, 255),
        )
    };
    let mut centre_paint = Paint::default();
    centre_paint.shader = RadialGradient::new(
        Point::from_xy(center - centre_radius * 0.28, center - centre_radius * 0.32),
        0.0,
        Point::from_xy(center, center),
        centre_radius * 1.22,
        vec![
            GradientStop::new(0.0, centre_hi),
            GradientStop::new(0.52, centre_mid),
            GradientStop::new(1.0, centre_lo),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .expect("centre gradient");
    centre_paint.force_hq_pipeline = true;
    pixmap.as_mut().fill_path(
        &centre_circle,
        &centre_paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );

    let track_circle = circle(center, center, radius);
    let stroke = Stroke {
        width: stroke_w,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    let mut track_shadow = Paint::default();
    track_shadow.set_color(Color::from_rgba8(
        0,
        0,
        0,
        if light_scheme { 72 } else { 120 },
    ));
    let shadow_stroke = Stroke {
        width: stroke_w * 1.16,
        ..stroke.clone()
    };
    pixmap.as_mut().stroke_path(
        &track_circle,
        &track_shadow,
        &shadow_stroke,
        Transform::from_translate(0.0, stroke_w * 0.12),
        None,
    );

    let (track_hi, track_lo) = if light_scheme {
        (
            Color::from_rgba8(118, 125, 139, 205),
            Color::from_rgba8(31, 41, 55, 235),
        )
    } else {
        (
            Color::from_rgba8(185, 190, 201, 155),
            Color::from_rgba8(63, 66, 75, 215),
        )
    };
    let mut track = Paint::default();
    track.shader = LinearGradient::new(
        Point::from_xy(s * 0.24, s * 0.18),
        Point::from_xy(s * 0.76, s * 0.82),
        vec![
            GradientStop::new(0.0, track_hi),
            GradientStop::new(1.0, track_lo),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .expect("track gradient");
    pixmap
        .as_mut()
        .stroke_path(&track_circle, &track, &stroke, Transform::identity(), None);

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
            let mut glow = Paint::default();
            glow.set_color(with_alpha(accent.base, recipe.glow_alpha));
            let glow_stroke = Stroke {
                width: stroke_w * recipe.glow_width,
                ..stroke.clone()
            };
            pixmap
                .as_mut()
                .stroke_path(&path, &glow, &glow_stroke, Transform::identity(), None);

            let mut arc_paint = Paint::default();
            arc_paint.shader = LinearGradient::new(
                Point::from_xy(s * 0.24, s * 0.16),
                Point::from_xy(s * 0.78, s * 0.84),
                vec![
                    GradientStop::new(0.0, accent.highlight),
                    GradientStop::new(0.48, accent.base),
                    GradientStop::new(1.0, accent.deep),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            )
            .expect("arc gradient");
            pixmap
                .as_mut()
                .stroke_path(&path, &arc_paint, &stroke, Transform::identity(), None);
        }
    }

    let digit_color = if light_scheme {
        Color::from_rgba8(20, 24, 32, 255)
    } else {
        Color::from_rgba8(247, 249, 252, 255)
    };
    if size == 16 {
        segdigits::draw_compact_number(
            &mut pixmap.as_mut(),
            temp.clamp(0, 999) as u32,
            center,
            center,
            digit_color,
        );
    } else {
        let shadow_offset = stroke_w * 0.1;
        segdigits::draw_number_styled(
            &mut pixmap.as_mut(),
            temp.clamp(0, 999) as u32,
            center + shadow_offset,
            center + shadow_offset,
            digit_h,
            Color::from_rgba8(0, 0, 0, if light_scheme { 48 } else { 175 }),
            recipe.digit_width,
            recipe.digit_gap,
            recipe.segment_stroke,
        );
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

fn render_output_pixmap(
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
) -> Pixmap {
    render_pixmap(size, temp, fan_frac, profile, light_scheme)
}

pub fn render_icon(
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
) -> ksni::Icon {
    let pixmap = render_output_pixmap(size, temp, fan_frac, profile, light_scheme);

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
        // The centre is backed and therefore stays unchanged while the fan
        // gauge animates around it. This covers the GNOME/AppIndicator 16px
        // path where the old implementation omitted the temperature outright.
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
                let shadow_reach = layout.stroke_w * 0.1 * 2.0_f32.sqrt();
                let ring_inner_edge =
                    layout.radius - layout.stroke_w * layout.recipe.glow_width * 0.5;
                let visible_gap = ring_inner_edge - digit_half_diagonal - shadow_reach;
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
                let icon = render_output_pixmap(size, temp, 0.72, "performance", light_scheme);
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
