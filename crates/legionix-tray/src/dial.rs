//! Dial icon style — the temperature inside a flat fan-speed ring.
//!
//! This is the classic legionix tray look, repainted flat: no gradients or
//! backing disc. Its only depth is the shared pixel-snapped glyph shadow.
//! The ring stays close to the canvas edge so the temperature remains legible
//! at panel sizes; users who prefer the gauge silhouette pick this via
//! `tray_icon_style`.

use tiny_skia::{Color, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::render::{glyph_shadow_color_with_custom, glyph_shadow_offset, state_color_with_custom};
use crate::segdigits;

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

/// Keep the ring thin and near the outer edge: the temperature is the primary
/// signal and must not collapse into a tiny centre glyph at 16–24px.
fn recipe(size: u32) -> Recipe {
    let s = size as f32;
    Recipe {
        padding: (s * 0.025).max(0.5),
        stroke: (s * 0.07).round().max(1.0),
        safe_gap: (s * 0.01).max(0.2),
        // Seven-segment glyphs leave their bounding-box corners empty. The
        // old 1.0 scale treated those transparent corners as painted pixels
        // and made the dial temperature visibly smaller than the rectangular
        // style. Use that real corner clearance to reclaim panel-size text.
        digit_scale: 1.18,
        digit_width: 0.54,
        digit_gap: 0.14,
        segment_stroke: 0.35,
    }
}

fn width_per_h(temp: u32, recipe: Recipe) -> f32 {
    let count = match temp {
        100..=999 => 3,
        10..=99 => 2,
        _ => 1,
    };
    count as f32 * recipe.digit_width + (count as f32 - 1.0) * recipe.digit_width * recipe.digit_gap
}

impl Layout {
    fn new(size: u32, temp: u32) -> Self {
        let mut recipe = recipe(size);
        // Three digits need a slightly compacted glyph recipe just above the
        // panel sizes; at 24px and below the compact pixel-font path takes
        // over entirely, so no seven-segment tuning is needed there.
        if temp >= 100 {
            // Three real digits consume their transparent corner clearance
            // horizontally; keep the conservative scale for that rare case.
            recipe.digit_scale = 1.0;
            if (25..=32).contains(&size) {
                recipe.digit_width = 0.48;
                recipe.digit_gap = 0.12;
                recipe.segment_stroke = 0.30;
                recipe.digit_scale = 0.96;
            }
        }
        let s = size as f32;
        let center = s / 2.0;
        let stroke_w = recipe.stroke;
        let radius = center - recipe.padding - stroke_w * 0.5;

        // Start from the conservative inscribed-rectangle size, then use the
        // recipe's segment-aware scale. Seven-segment glyphs do not paint the
        // bounding-box corners, so a modest scale above 1 remains clear of
        // the circular gauge while making the temperature comparable to the
        // rectangular tray style.
        // Reserve half of the one-pixel shadow reach. The coloured face stays
        // clear of the ring while the dark backing may tuck beneath its inner
        // edge, buying materially larger digits at 16–24px without adding
        // blurry effects or shrinking the gauge.
        let safe_radius = radius
            - stroke_w * 0.5
            - recipe.safe_gap
            - crate::render::glyph_shadow_offset(size) * 0.5;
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

#[cfg(test)]
pub fn render_pixmap(
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
) -> Pixmap {
    render_pixmap_with_custom(size, temp, fan_frac, profile, light_scheme, None)
}

pub fn render_pixmap_with_custom(
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
    custom_color: Option<[u8; 3]>,
) -> Pixmap {
    let mut pixmap = Pixmap::new(size, size).expect("pixmap");
    let temp = temp.clamp(0, 999) as u32;
    let Layout {
        center,
        radius,
        stroke_w,
        digit_h,
        recipe,
    } = Layout::new(size, temp);

    let stroke = Stroke {
        width: stroke_w,
        line_cap: if stroke_w < 3.0 {
            LineCap::Butt
        } else {
            LineCap::Round
        },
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
            arc.set_color(state_color_with_custom(
                profile,
                temp,
                light_scheme,
                custom_color,
            ));
            arc.anti_alias = true;
            pixmap
                .as_mut()
                .stroke_path(&path, &arc, &stroke, Transform::identity(), None);
        }
    }

    // Digits share the state colour with the arc, over a pixel-snapped
    // shadow pass (the tray's one allowed depth device).
    let digit_color = state_color_with_custom(profile, temp, light_scheme, custom_color);
    let shadow = glyph_shadow_offset(size);
    let shadow_color = glyph_shadow_color_with_custom(light_scheme, custom_color);
    // Three-digit temperatures use the honest HI pixel marker at panel sizes.
    // One and two digits keep the larger condensed cockpit glyph even at
    // 16px; the old 3×5 fallback was clear but looked like a tiny speck.
    if size <= 24 && temp >= 100 {
        segdigits::draw_compact_number(
            &mut pixmap.as_mut(),
            temp,
            center + shadow,
            center + shadow,
            1.0,
            shadow_color,
        );
        segdigits::draw_compact_number(
            &mut pixmap.as_mut(),
            temp,
            center,
            center,
            1.0,
            digit_color,
        );
    } else {
        segdigits::draw_number_styled(
            &mut pixmap.as_mut(),
            temp,
            center + shadow,
            center + shadow,
            digit_h,
            shadow_color,
            recipe.digit_width,
            recipe.digit_gap,
            recipe.segment_stroke,
        );
        segdigits::draw_number_styled(
            &mut pixmap.as_mut(),
            temp,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::SIZES;

    #[test]
    fn digit_axes_stay_inside_the_ring() {
        for &size in SIZES {
            for temp in [8, 88, 188] {
                let layout = Layout::new(size, temp);
                let width_per_h = width_per_h(temp, layout.recipe);
                let ring_inner_edge = layout.radius - layout.stroke_w * 0.5;
                let vertical_gap = ring_inner_edge - layout.digit_h / 2.0;
                let horizontal_gap = ring_inner_edge - layout.digit_h * width_per_h / 2.0;
                assert!(
                    vertical_gap >= layout.recipe.safe_gap,
                    "{temp} at {size}px leaves only {vertical_gap:.2}px vertically; required {:.2}px",
                    layout.recipe.safe_gap
                );
                assert!(
                    horizontal_gap >= layout.recipe.safe_gap,
                    "{temp} at {size}px leaves only {horizontal_gap:.2}px horizontally; required {:.2}px",
                    layout.recipe.safe_gap
                );
            }
        }
    }

    #[test]
    fn dial_renders_and_tracks_temperature_at_every_size() {
        for &size in SIZES {
            let hot = render_pixmap(size, 88, 0.75, "balanced", false);
            let cold = render_pixmap(size, 11, 0.75, "balanced", false);
            assert_ne!(
                hot.data(),
                cold.data(),
                "{size}px dial lost its temperature glyphs"
            );
        }
    }

    #[test]
    fn panel_size_digits_are_not_a_tiny_center_speck() {
        for size in [16_u32, 20, 22, 24] {
            let layout = Layout::new(size, 88);
            assert!(
                layout.digit_h >= size as f32 * 0.52,
                "88 at {size}px is only {:.1}px tall",
                layout.digit_h
            );
        }
    }
}
