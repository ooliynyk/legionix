//! Minimal seven-segment digit rendering for the tray icon — no font
//! dependencies, crisp at small sizes.

use tiny_skia::{Color, Paint, PixmapMut, Rect, Transform};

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

fn fill(pixmap: &mut PixmapMut, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(color);
        // Fractional anti-aliasing turns a 1px segment into a grey blur on
        // GNOME's 16px panel icons. Larger icons retain smooth edges.
        paint.anti_alias = w >= 7.0;
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

/// Draw a single digit in a cell of `w`×`h` at (`x`, `y`).
fn draw_digit(pixmap: &mut PixmapMut, digit: u8, x: f32, y: f32, w: f32, h: f32, color: Color) {
    // Do not force a 2px segment at tiny tray sizes: on a 16px icon that
    // consumes nearly half of a glyph and turns the digits into blobs.
    // Fractional strokes are rasterised cleanly by tiny-skia and retain the
    // seven-segment shape after a desktop shell downsamples the pixmap.
    let t = (w * 0.18).clamp(0.8, 2.0);
    let seg = DIGITS[digit as usize % 10];
    let half = (h - t) / 2.0;

    if seg & A != 0 {
        fill(pixmap, x + t * 0.5, y, w - t, t, color);
    }
    if seg & D != 0 {
        fill(pixmap, x + t * 0.5, y + h - t, w - t, t, color);
    }
    if seg & G != 0 {
        fill(pixmap, x + t * 0.5, y + half, w - t, t, color);
    }
    if seg & F != 0 {
        fill(pixmap, x, y + t * 0.6, t, half - t * 0.6, color);
    }
    if seg & B != 0 {
        fill(pixmap, x + w - t, y + t * 0.6, t, half - t * 0.6, color);
    }
    if seg & E != 0 {
        fill(pixmap, x, y + half + t, t, half - t * 0.6, color);
    }
    if seg & C != 0 {
        fill(pixmap, x + w - t, y + half + t, t, half - t * 0.6, color);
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
