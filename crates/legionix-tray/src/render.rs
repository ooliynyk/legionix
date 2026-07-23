//! Icon rendering — a scale-aware thermal medallion drawn with `tiny-skia`.

use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Paint,
    PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, SpreadMode, Stroke, Transform,
};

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
}

fn safe_gap(logical_size: u32, scale: u32) -> f32 {
    ((logical_size as f32 * 0.035).max(0.6)) * scale as f32
}

fn width_per_h(temp: i64) -> f32 {
    match temp.clamp(0, 999) {
        100..=999 => 2.06,
        10..=99 => 1.32,
        _ => 0.58,
    }
}

impl Layout {
    fn new(logical_size: u32, scale: u32, temp: i64) -> Self {
        let render_scale = scale as f32;
        let s = logical_size as f32 * render_scale;
        let center = s / 2.0;
        let stroke_w = ((logical_size as f32 * 0.095).max(1.5)) * render_scale;
        let padding = ((logical_size as f32 * 0.075).max(1.0)) * render_scale;
        let radius = center - padding;
        let safe_gap = safe_gap(logical_size, scale);
        let width_per_h = width_per_h(temp);

        // The complete digit bounding box, including all of its corners, must
        // fit inside a circle that is separated from the ring's inner edge by
        // safe_gap. This is stricter than width-only sizing and guarantees
        // that 1/2/3-digit temperatures never touch or overlap the gauge.
        // The 1.38× arc glow is part of the visible ring, so reserve against
        // its inner edge rather than only the nominal gauge stroke.
        let safe_radius = radius - stroke_w * 0.69 - safe_gap;
        let digit_h = 2.0 * safe_radius / (width_per_h * width_per_h + 1.0).sqrt() * 0.94;

        Self {
            center,
            radius,
            stroke_w,
            digit_h,
        }
    }
}

fn circle(cx: f32, cy: f32, radius: f32) -> tiny_skia::Path {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, radius);
    pb.finish().expect("circle")
}

fn render_pixmap(
    logical_size: u32,
    scale: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
) -> Pixmap {
    let render_size = logical_size * scale;
    let mut pixmap = Pixmap::new(render_size, render_size).expect("pixmap");
    let s = render_size as f32;
    let layout = Layout::new(logical_size, scale, temp);
    let Layout {
        center,
        radius,
        stroke_w,
        digit_h,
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
        if light_scheme { 62 } else { 105 },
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
            glow.set_color(with_alpha(
                accent.base,
                if logical_size <= 20 { 48 } else { 72 },
            ));
            let glow_stroke = Stroke {
                width: stroke_w * 1.38,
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
    let shadow_offset = stroke_w * 0.1;
    segdigits::draw_number(
        &mut pixmap.as_mut(),
        temp.clamp(0, 999) as u32,
        center + shadow_offset,
        center + shadow_offset,
        digit_h,
        Color::from_rgba8(0, 0, 0, if light_scheme { 48 } else { 175 }),
    );
    segdigits::draw_number(
        &mut pixmap.as_mut(),
        temp.clamp(0, 999) as u32,
        center,
        center,
        digit_h,
        digit_color,
    );

    pixmap
}

fn render_output_pixmap(
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
) -> Pixmap {
    // Compact and common desktop sizes are supersampled before a bicubic
    // downscale. This preserves rounded edges and the restrained gradient
    // without falling back to the old hard 1px/no-AA compact branch.
    let scale = if size <= 32 { 3 } else { 1 };
    let rendered = render_pixmap(size, scale, temp, fan_frac, profile, light_scheme);
    if scale == 1 {
        rendered
    } else {
        let mut downsampled = Pixmap::new(size, size).expect("downsample pixmap");
        let paint = PixmapPaint {
            quality: FilterQuality::Bicubic,
            ..PixmapPaint::default()
        };
        downsampled.draw_pixmap(
            0,
            0,
            rendered.as_ref(),
            &paint,
            Transform::from_scale(1.0 / scale as f32, 1.0 / scale as f32),
            None,
        );
        downsampled
    }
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
            let scale = if size <= 32 { 3 } else { 1 };
            for temp in [8, 88, 188] {
                let layout = Layout::new(size, scale, temp);
                let width_per_h = width_per_h(temp);
                let digit_half_diagonal =
                    layout.digit_h * (width_per_h * width_per_h + 1.0).sqrt() / 2.0;
                let shadow_reach = layout.stroke_w * 0.1 * 2.0_f32.sqrt();
                let ring_inner_edge = layout.radius - layout.stroke_w * 0.69;
                let visible_gap = ring_inner_edge - digit_half_diagonal - shadow_reach;
                let safe_gap = safe_gap(size, scale);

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
