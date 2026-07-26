//! Two seven-segment faces for the tray icon.
//!
//! The dial keeps softened large-size terminals; the square readout uses
//! squared "cockpit" terminals. Thin panel-size strokes stay butt-capped and
//! pixel-snapped in both styles so antialiasing cannot turn them into blur.

use tiny_skia::{Color, LineCap, Paint, PathBuilder, PixmapMut, Rect, Stroke, Transform};

/// Segment bitmasks: A top, B top-right, C bottom-right, D bottom,
/// E bottom-left, F top-left, G middle.
const A: u8 = 1;
const B: u8 = 2;
const C: u8 = 4;
const D: u8 = 8;
const E: u8 = 16;
const F: u8 = 32;
const G: u8 = 64;

const DIGITS: [u8; 10] = [
    A | B | C | D | E | F,     // 0
    B | C,                     // 1
    A | B | G | E | D,         // 2
    A | B | G | C | D,         // 3
    F | G | B | C,             // 4
    A | F | G | C | D,         // 5
    A | F | G | E | C | D,     // 6
    A | B | C,                 // 7
    A | B | C | D | E | F | G, // 8
    A | B | C | D | F | G,     // 9
];

const COMPACT_DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

fn segment(
    pixmap: &mut PixmapMut,
    from: (f32, f32),
    to: (f32, f32),
    thickness: f32,
    color: Color,
    tech_face: bool,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(from.0, from.1);
    pb.line_to(to.0, to.1);
    let Some(path) = pb.finish() else {
        return;
    };

    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width: thickness,
        // Thin strokes keep butt caps: a round cap on a 1–2px segment ends
        // exactly on the neighbouring snapped row and anti-aliases into a
        // grey smear across the digit's waist.
        line_cap: if thickness < 3.0 {
            LineCap::Butt
        } else if tech_face {
            LineCap::Square
        } else {
            LineCap::Round
        },
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// Native 3×5 glyphs, drawn at an integer `pixel` scale so every cell lands
/// exactly on the grid. Three digits cannot fit a 16px canvas at a legible
/// scale; 100°C and above use the honest `HI` indicator while the tooltip
/// retains the exact value.
pub fn draw_compact_number(
    pixmap: &mut PixmapMut,
    value: u32,
    cx: f32,
    cy: f32,
    pixel: f32,
    color: Color,
) {
    const HIGH: [[u8; 5]; 2] = [
        [0b101, 0b101, 0b111, 0b101, 0b101],
        [0b111, 0b010, 0b010, 0b010, 0b111],
    ];
    let patterns = if value >= 100 {
        HIGH.to_vec()
    } else {
        value
            .to_string()
            .bytes()
            .map(|ch| COMPACT_DIGITS[(ch - b'0') as usize])
            .collect::<Vec<_>>()
    };
    draw_pixel_patterns(pixmap, &patterns, cx, cy, pixel, color);
}

/// Draw the exact value with the native 3×5 pixel face.
///
/// Theme artwork with a full-width rectangular readout can fit all three
/// digits at panel sizes, unlike the compact centre of the dial. Keeping this
/// separate from `draw_compact_number` preserves the dial's honest `HI`
/// fallback while giving stencil/terminal themes a distinct numeral face.
pub fn draw_pixel_number(
    pixmap: &mut PixmapMut,
    value: u32,
    cx: f32,
    cy: f32,
    pixel: f32,
    color: Color,
) {
    let patterns = value
        .min(999)
        .to_string()
        .bytes()
        .map(|ch| COMPACT_DIGITS[(ch - b'0') as usize])
        .collect::<Vec<_>>();
    draw_pixel_patterns(pixmap, &patterns, cx, cy, pixel, color);
}

fn draw_pixel_patterns(
    pixmap: &mut PixmapMut,
    patterns: &[[u8; 5]],
    cx: f32,
    cy: f32,
    pixel: f32,
    color: Color,
) {
    let pixel = pixel.max(1.0).round();
    let glyph_w = 3.0 * pixel;
    let gap = pixel;
    let total = patterns.len() as f32 * glyph_w + (patterns.len() as f32 - 1.0) * gap;
    let origin_x = (cx - total / 2.0).round();
    let origin_y = (cy - 2.5 * pixel).round();
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = false;

    for (digit_index, digit) in patterns.iter().enumerate() {
        let x = origin_x + digit_index as f32 * (glyph_w + gap);
        for (row, bits) in digit.iter().copied().enumerate() {
            for column in 0..3 {
                if bits & (1 << (2 - column)) == 0 {
                    continue;
                }
                let rect = Rect::from_xywh(
                    x + column as f32 * pixel,
                    origin_y + row as f32 * pixel,
                    pixel,
                    pixel,
                )
                .expect("pixel digit cell");
                pixmap.fill_rect(rect, &paint, Transform::identity(), None);
            }
        }
    }
}

/// Draw with metrics selected for one concrete tray-pixmap size. This keeps
/// compact glyphs stout while letting large variants breathe; callers render
/// each SNI size natively rather than scaling one bitmap.
pub fn draw_number_styled(
    pixmap: &mut PixmapMut,
    value: u32,
    cx: f32,
    cy: f32,
    digit_h: f32,
    color: Color,
    width_ratio: f32,
    gap_ratio: f32,
    stroke_ratio: f32,
) {
    draw_number_face(
        pixmap,
        value,
        cx,
        cy,
        digit_h,
        color,
        width_ratio,
        gap_ratio,
        stroke_ratio,
        false,
    );
}

/// Squared, condensed face used by the full-height readout style.
pub fn draw_number_tech(
    pixmap: &mut PixmapMut,
    value: u32,
    cx: f32,
    cy: f32,
    digit_h: f32,
    color: Color,
    width_ratio: f32,
    gap_ratio: f32,
    stroke_ratio: f32,
) {
    draw_number_face(
        pixmap,
        value,
        cx,
        cy,
        digit_h,
        color,
        width_ratio,
        gap_ratio,
        stroke_ratio,
        true,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_number_face(
    pixmap: &mut PixmapMut,
    value: u32,
    cx: f32,
    cy: f32,
    digit_h: f32,
    color: Color,
    width_ratio: f32,
    gap_ratio: f32,
    stroke_ratio: f32,
    tech_face: bool,
) {
    let text = value.min(999).to_string();
    let digit_w = digit_h * width_ratio;
    let gap = digit_w * gap_ratio;
    let total = text.len() as f32 * digit_w + (text.len() as f32 - 1.0) * gap;
    let mut x = cx - total / 2.0;
    let y = cy - digit_h / 2.0;
    for ch in text.chars() {
        draw_digit_styled(
            pixmap,
            ch as u8 - b'0',
            x,
            y,
            digit_w,
            digit_h,
            color,
            stroke_ratio,
            tech_face,
        );
        x += digit_w + gap;
    }
}

fn draw_digit_styled(
    pixmap: &mut PixmapMut,
    digit: u8,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: Color,
    stroke_ratio: f32,
    tech_face: bool,
) {
    // Segments are all axis-aligned, so snap the stroke to whole pixels and
    // its centre line to the grid (integer for even widths, half-integer for
    // odd) — edges then land exactly on pixel boundaries and the digits stay
    // crisp at 20–24px panel sizes instead of smearing into anti-aliasing.
    let t = (w * stroke_ratio).round().max(1.0);
    let snap = |v: f32| {
        if (t as i32) % 2 == 0 {
            v.round()
        } else {
            (v - 0.5).round() + 0.5
        }
    };
    let seg = DIGITS[digit as usize % 10];
    let left = snap(x + t * 0.55);
    let right = snap(x + w - t * 0.55);
    let top = snap(y + t * 0.55);
    let middle = snap(y + h * 0.5);
    let bottom = snap(y + h - t * 0.55);
    // The airy joint break is a large-size nicety; at 1–2px strokes it
    // shreds digits into dashes (a thin "1" reads as a colon), so thin
    // segments join flush instead.
    let joint_gap = if t < 3.0 { 0.0 } else { t * 0.52 };

    if seg & A != 0 {
        segment(pixmap, (left, top), (right, top), t, color, tech_face);
    }
    if seg & D != 0 {
        segment(pixmap, (left, bottom), (right, bottom), t, color, tech_face);
    }
    if seg & G != 0 {
        segment(pixmap, (left, middle), (right, middle), t, color, tech_face);
    }
    if seg & F != 0 {
        segment(
            pixmap,
            (left, top + joint_gap),
            (left, middle - joint_gap),
            t,
            color,
            tech_face,
        );
    }
    if seg & B != 0 {
        segment(
            pixmap,
            (right, top + joint_gap),
            (right, middle - joint_gap),
            t,
            color,
            tech_face,
        );
    }
    if seg & E != 0 {
        segment(
            pixmap,
            (left, middle + joint_gap),
            (left, bottom - joint_gap),
            t,
            color,
            tech_face,
        );
    }
    if seg & C != 0 {
        segment(
            pixmap,
            (right, middle + joint_gap),
            (right, bottom - joint_gap),
            t,
            color,
            tech_face,
        );
    }
}
