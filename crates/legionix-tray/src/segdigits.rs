//! Rounded seven-segment digits for the tray icon.
//!
//! The geometry stays dependency-free and scales with the icon, while round
//! caps avoid the thin, harsh rectangles that look especially cheap in large
//! panel slots.

use tiny_skia::{Color, LineCap, Paint, PathBuilder, PixmapMut, Stroke, Transform};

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

fn segment(pixmap: &mut PixmapMut, from: (f32, f32), to: (f32, f32), thickness: f32, color: Color) {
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
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// Draw a single digit in a cell of `w`×`h` at (`x`, `y`).
fn draw_digit(pixmap: &mut PixmapMut, digit: u8, x: f32, y: f32, w: f32, h: f32, color: Color) {
    // Keep the stroke proportional at every advertised size. The previous
    // 2px cap made 48–256px digits progressively thinner, while the 0.8px
    // floor produced hard hairlines at 16px.
    let t = w * 0.23;
    let seg = DIGITS[digit as usize % 10];
    let left = x + t * 0.55;
    let right = x + w - t * 0.55;
    let top = y + t * 0.55;
    let middle = y + h * 0.5;
    let bottom = y + h - t * 0.55;
    let joint_gap = t * 0.52;

    if seg & A != 0 {
        segment(pixmap, (left, top), (right, top), t, color);
    }
    if seg & D != 0 {
        segment(pixmap, (left, bottom), (right, bottom), t, color);
    }
    if seg & G != 0 {
        segment(pixmap, (left, middle), (right, middle), t, color);
    }
    if seg & F != 0 {
        segment(
            pixmap,
            (left, top + joint_gap),
            (left, middle - joint_gap),
            t,
            color,
        );
    }
    if seg & B != 0 {
        segment(
            pixmap,
            (right, top + joint_gap),
            (right, middle - joint_gap),
            t,
            color,
        );
    }
    if seg & E != 0 {
        segment(
            pixmap,
            (left, middle + joint_gap),
            (left, bottom - joint_gap),
            t,
            color,
        );
    }
    if seg & C != 0 {
        segment(
            pixmap,
            (right, middle + joint_gap),
            (right, bottom - joint_gap),
            t,
            color,
        );
    }
}

/// Draw an unsigned number centered around (`cx`, `cy`).
pub fn draw_number(
    pixmap: &mut PixmapMut,
    value: u32,
    cx: f32,
    cy: f32,
    digit_h: f32,
    color: Color,
) {
    let text = value.min(999).to_string();
    let digit_w = digit_h * 0.58;
    let gap = digit_w * 0.28;
    let total = text.len() as f32 * digit_w + (text.len() as f32 - 1.0) * gap;
    let mut x = cx - total / 2.0;
    let y = cy - digit_h / 2.0;
    for ch in text.chars() {
        draw_digit(pixmap, ch as u8 - b'0', x, y, digit_w, digit_h, color);
        x += digit_w + gap;
    }
}
