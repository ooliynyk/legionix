//! Icon rendering — pure `tiny-skia`. Ring + gauge arc + temp digits.

use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::segdigits;

// Advertise the compact native sizes first. GNOME/AppIndicator commonly picks
// the first pixmap and scales it to its tiny panel slot; a 24px source looks
// soft when reduced to 16px. KDE and HiDPI hosts still get their exact larger
// variants from the remaining entries.
pub const SIZES: &[u32] = &[16, 20, 22, 24, 32, 48, 64, 96, 128, 192, 256];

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

pub fn render_icon(size: u32, temp: i64, fan_frac: f32, profile: &str) -> ksni::Icon {
    let mut pixmap = Pixmap::new(size, size).expect("pixmap");
    let s = size as f32;
    let compact = size <= 20;
    let center = s / 2.0;
    // Keep the gauge on the outer edge, even at 16px. This preserves a
    // dedicated centre area for the temperature instead of making the fan
    // animation visually collide with the digits.
    let padding = if compact {
        1.0
    } else {
        (s * 0.085).clamp(1.0, 3.0)
    };
    let radius = center - padding;
    let stroke_w = if compact {
        1.0
    } else {
        (s * 0.07).clamp(0.9, 2.5)
    };
    // Digit height sized to actually FIT inside the ring's inner
    // circle, not just scale off the icon. Constraint math:
    //   ring inner-edge diameter = 2 · (radius − stroke_w/2) ≈ s · 0.68
    //   3-digit label width      = 2.06 · digit_h  (see segdigits::draw_number)
    //   2-digit label width      = 1.32 · digit_h
    // Solve for digit_h with a 15% breathing margin, and cap at 55% of
    // icon size so single-digit values don't blow up huge.
    let n_digits = if (100..=999).contains(&temp) {
        3
    } else if (10..=99).contains(&temp) {
        2
    } else {
        1
    };
    let width_per_h = match n_digits {
        3 => 2.06,
        2 => 1.32,
        _ => 0.58,
    };
    // The filled centre disc below cleanly separates the text from the
    // animated ring, so it can use almost all of the ring's inner diameter.
    // This makes the common two-digit temperature legible at 16px too.
    let available_w = s * 0.76 * 0.88;
    let digit_size = (available_w / width_per_h).min(s * 0.5);
    let light_scheme = crate::theme::current_scheme() == 1;

    // A stable centre backing is deliberately painted before the ring and
    // gauge. SNI hosts may pick any advertised pixmap and rescale it; without
    // this backing, anti-aliased arc pixels bleed into the tiny digit cells.
    let mut centre = Paint::default();
    centre.set_color(if light_scheme {
        Color::from_rgba8(248, 248, 250, if compact { 255 } else { 235 })
    } else {
        Color::from_rgba8(20, 20, 23, if compact { 255 } else { 235 })
    });
    centre.anti_alias = !compact;
    let centre_circle = {
        let mut pb = PathBuilder::new();
        pb.push_circle(center, center, (radius - stroke_w * 0.65).max(1.0));
        pb.finish().expect("centre circle")
    };
    pixmap.as_mut().fill_path(
        &centre_circle,
        &centre,
        FillRule::Winding,
        Transform::identity(),
        None,
    );

    let mut ring = Paint::default();
    ring.set_color(if light_scheme {
        Color::from_rgba8(0, 0, 0, 130)
    } else {
        Color::from_rgba8(128, 128, 128, 70)
    });
    ring.anti_alias = !compact;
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

    // Fan gauge fraction is pre-computed by the caller from per-fan
    // firmware max (see legionix-gui/src/service.rs — peak of each fan
    // normalised against a firmware-declared ceiling).
    let fraction = fan_frac.clamp(0.0, 1.0);
    if fraction > 0.0 {
        let mut arc_paint = Paint::default();
        arc_paint.set_color(ring_accent(profile, light_scheme));
        arc_paint.anti_alias = !compact;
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

    segdigits::draw_number(
        &mut pixmap.as_mut(),
        temp.clamp(0, 999) as u32,
        center,
        center,
        digit_size,
        digit_accent(profile, light_scheme),
    );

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
            let icon = render_icon(*size, 88, 0.75, "balanced");
            assert_eq!(icon.width, *size as i32);
            assert_eq!(icon.height, *size as i32);
            assert_eq!(icon.data.len(), (*size * *size * 4) as usize);
            assert!(
                centre_pixels(&icon) != centre_pixels(&render_icon(*size, 11, 0.75, "balanced")),
                "{size}px icon lost its temperature glyphs"
            );
        }
    }

    #[test]
    fn sixteen_pixel_icon_keeps_temperature_separate_from_the_outer_gauge() {
        let no_fan = render_icon(16, 88, 0.0, "balanced");
        let full_fan = render_icon(16, 88, 1.0, "balanced");
        // The centre is backed and therefore stays unchanged while the fan
        // gauge animates around it. This covers the GNOME/AppIndicator 16px
        // path where the old implementation omitted the temperature outright.
        assert_eq!(centre_pixels(&no_fan), centre_pixels(&full_fan));
    }
}
