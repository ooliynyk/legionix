//! Icon rendering — pure `tiny-skia`. Ring + gauge arc + temp digits.

use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::segdigits;

// Common tray-icon sizes across DEs: KDE panel 22, GNOME AppIndicator 22,
// XFCE 24/48, Cinnamon 22, LXQt 22. GNOME AppIndicator variants sometimes
// pick the *first* SNI pixmap rather than the closest one, then scale it to
// the panel. Start with 24px so that path receives a native/downscaled icon,
// never the old 16px bitmap enlarged to 22–24px. The remaining entries still
// let compliant hosts select their exact and hi-DPI targets.
pub const SIZES: &[u32] = &[24, 22, 16, 32, 48, 64, 96, 128, 192, 256];

/// Fallback fan ceiling used when the bridge module isn't loaded / firmware
/// didn't answer `Fan_Get_MaxSpeed`. Callers should pass the real value
/// from the snapshot; this only kicks in for the bootstrap path.
pub const FALLBACK_MAX_RPM: u32 = 7000;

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
    let center = s / 2.0;
    let padding = (s * 0.12).max(2.0);
    let radius = center - padding;
    let stroke_w = (s * 0.08).max(1.2);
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
    // 0.72 breathing factor (was 0.85) — the earlier margin left 2-digit
    // labels visually touching the ring's anti-aliased edge at small
    // icons (22 / 24), which read as "digits climb on the ring".
    let available_w = s * 0.68 * 0.72;
    let digit_size = (available_w / width_per_h).min(s * 0.5);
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

    // Fan gauge fraction is pre-computed by the caller from per-fan
    // firmware max (see legionix-gui/src/service.rs — peak of each fan
    // normalised against its own LENOVO_FAN_METHOD.Fan_Get_MaxSpeed).
    let fraction = fan_frac.clamp(0.0, 1.0);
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
