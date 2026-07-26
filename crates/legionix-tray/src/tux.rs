//! Temperature-reactive Tux tray artwork.
//!
//! Tux warms from charcoal toward burgundy as temperature rises. One, two,
//! and three steam wisps appear at 75, 84, and 92 °C; fan speed lights the
//! ice-floe segments under his feet.

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapMut, Rect, Stroke,
    Transform,
};

use crate::render::{glyph_shadow_color_with_custom, glyph_shadow_offset, state_color_with_custom};
use crate::segdigits;

#[derive(Clone, Copy)]
struct TuxState {
    size: u32,
    s: f32,
    temp: u32,
    fan: f32,
    light: bool,
    signal: Color,
    shadow: Color,
    shadow_offset: f32,
}

impl TuxState {
    fn new(
        size: u32,
        temp: i64,
        fan_frac: f32,
        profile: &str,
        light: bool,
        custom_color: Option<[u8; 3]>,
    ) -> Self {
        Self {
            size,
            s: size as f32,
            temp: temp.clamp(0, 999) as u32,
            fan: fan_frac.clamp(0.0, 1.0),
            light,
            signal: state_color_with_custom(
                profile,
                temp.clamp(0, 999) as u32,
                light,
                custom_color,
            ),
            shadow: glyph_shadow_color_with_custom(light, custom_color),
            shadow_offset: glyph_shadow_offset(size),
        }
    }

    fn stroke(self) -> f32 {
        (self.s * 0.055).round().max(1.0)
    }

    fn track(self) -> Color {
        if self.light {
            rgba(0x17, 0x1D, 0x27, 82)
        } else {
            rgba(0xF2, 0xF4, 0xF7, 78)
        }
    }
}

pub(crate) fn render_pixmap_with_custom(
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
    custom_color: Option<[u8; 3]>,
) -> Pixmap {
    overheated_tux(TuxState::new(
        size,
        temp,
        fan_frac,
        profile,
        light_scheme,
        custom_color,
    ))
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(r, g, b, a)
}

fn mix_color(from: Color, to: Color, amount: f32) -> Color {
    let amount = amount.clamp(0.0, 1.0);
    let mix = |a: f32, b: f32| a + (b - a) * amount;
    Color::from_rgba(
        mix(from.red(), to.red()),
        mix(from.green(), to.green()),
        mix(from.blue(), to.blue()),
        mix(from.alpha(), to.alpha()),
    )
    .expect("mixed Tux colour")
}

fn paint(color: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    paint
}

fn polygon(points: &[(f32, f32)]) -> Path {
    let mut path = PathBuilder::new();
    path.move_to(points[0].0, points[0].1);
    for &(x, y) in &points[1..] {
        path.line_to(x, y);
    }
    path.close();
    path.finish().expect("Tux polygon")
}

fn polyline(points: &[(f32, f32)]) -> Path {
    let mut path = PathBuilder::new();
    path.move_to(points[0].0, points[0].1);
    for &(x, y) in &points[1..] {
        path.line_to(x, y);
    }
    path.finish().expect("Tux polyline")
}

fn fill_path(pixmap: &mut PixmapMut, path: &Path, color: Color) {
    pixmap.fill_path(
        path,
        &paint(color),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

fn stroke_path(pixmap: &mut PixmapMut, path: &Path, color: Color, width: f32) {
    pixmap.stroke_path(
        path,
        &paint(color),
        &Stroke {
            width: width.round().max(1.0),
            line_cap: LineCap::Butt,
            line_join: LineJoin::Bevel,
            ..Stroke::default()
        },
        Transform::identity(),
        None,
    );
}

fn fill_circle(pixmap: &mut PixmapMut, x: f32, y: f32, radius: f32, color: Color) {
    let mut builder = PathBuilder::new();
    builder.push_circle(x, y, radius.max(0.5));
    fill_path(pixmap, &builder.finish().expect("Tux circle"), color);
}

fn fill_oval(pixmap: &mut PixmapMut, x: f32, y: f32, w: f32, h: f32, color: Color) {
    let Some(rect) = Rect::from_xywh(x, y, w.max(1.0), h.max(1.0)) else {
        return;
    };
    let mut builder = PathBuilder::new();
    builder.push_oval(rect);
    fill_path(pixmap, &builder.finish().expect("Tux oval"), color);
}

fn stroke_oval(pixmap: &mut PixmapMut, x: f32, y: f32, w: f32, h: f32, color: Color, width: f32) {
    let Some(rect) = Rect::from_xywh(x, y, w.max(1.0), h.max(1.0)) else {
        return;
    };
    let mut builder = PathBuilder::new();
    builder.push_oval(rect);
    stroke_path(pixmap, &builder.finish().expect("Tux oval"), color, width);
}

fn active_cells(fan: f32, count: usize) -> usize {
    if fan <= 0.0 {
        0
    } else {
        (fan * count as f32).ceil() as usize
    }
}

fn draw_number(pixmap: &mut PixmapMut, state: TuxState) {
    let count = state.temp.to_string().len() as f32;
    let cells_w = count * 3.0 + count - 1.0;
    let pixel = (state.s * 0.32 / cells_w)
        .min(state.s * 0.23 / 5.0)
        .floor()
        .max(1.0);
    segdigits::draw_pixel_number(
        pixmap,
        state.temp,
        state.s * 0.50 + state.shadow_offset,
        state.s * 0.63 + state.shadow_offset,
        pixel,
        state.shadow,
    );
    segdigits::draw_pixel_number(
        pixmap,
        state.temp,
        state.s * 0.50,
        state.s * 0.63,
        pixel,
        state.signal,
    );
}

fn overheated_tux(state: TuxState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("overheated Tux pixmap");
    let s = state.s;
    let heat = ((state.temp as f32 - 70.0) / 25.0).clamp(0.0, 1.0);
    let body = mix_color(
        if state.light {
            rgba(0x30, 0x35, 0x3A, 255)
        } else {
            rgba(0x1D, 0x22, 0x28, 255)
        },
        rgba(0x70, 0x25, 0x2B, 255),
        heat,
    );
    let belly = mix_color(
        if state.light {
            rgba(0xF1, 0xF0, 0xE9, 248)
        } else {
            rgba(0xD7, 0xDB, 0xDC, 248)
        },
        rgba(0xF2, 0xA0, 0x85, 248),
        heat,
    );
    let beak = mix_color(
        rgba(0xD8, 0x8A, 0x3E, 255),
        rgba(0xE5, 0x4D, 0x39, 255),
        heat,
    );
    let outline = if state.light {
        rgba(0x19, 0x20, 0x27, 255)
    } else {
        rgba(0xA7, 0xB0, 0xB8, 255)
    };

    for flipper in [
        polygon(&[
            (s * 0.30, s * 0.42),
            (s * 0.08, s * 0.57),
            (s * 0.19, s * 0.76),
            (s * 0.36, s * 0.63),
        ]),
        polygon(&[
            (s * 0.70, s * 0.42),
            (s * 0.92, s * 0.57),
            (s * 0.81, s * 0.76),
            (s * 0.64, s * 0.63),
        ]),
    ] {
        fill_path(&mut pixmap.as_mut(), &flipper, body);
    }
    fill_oval(
        &mut pixmap.as_mut(),
        s * 0.22,
        s * 0.25,
        s * 0.56,
        s * 0.65,
        body,
    );
    stroke_oval(
        &mut pixmap.as_mut(),
        s * 0.22,
        s * 0.25,
        s * 0.56,
        s * 0.65,
        outline,
        state.stroke(),
    );
    fill_circle(&mut pixmap.as_mut(), s * 0.50, s * 0.29, s * 0.23, body);
    fill_oval(
        &mut pixmap.as_mut(),
        s * 0.31,
        s * 0.45,
        s * 0.38,
        s * 0.38,
        belly,
    );

    for x in [0.42_f32, 0.58] {
        fill_circle(
            &mut pixmap.as_mut(),
            s * x,
            s * 0.25,
            (s * 0.045).max(0.65),
            rgba(0xF4, 0xF5, 0xF2, 255),
        );
        fill_circle(
            &mut pixmap.as_mut(),
            s * x,
            s * 0.25,
            (s * 0.018).max(0.45),
            rgba(0x0A, 0x0D, 0x10, 255),
        );
    }
    fill_path(
        &mut pixmap.as_mut(),
        &polygon(&[
            (s * 0.39, s * 0.34),
            (s * 0.61, s * 0.34),
            (s * 0.50, s * 0.43),
        ]),
        beak,
    );
    for x in [0.20_f32, 0.52] {
        fill_oval(
            &mut pixmap.as_mut(),
            s * x,
            s * 0.82,
            s * 0.28,
            s * 0.11,
            beak,
        );
    }

    draw_number(&mut pixmap.as_mut(), state);

    let active = active_cells(state.fan, 5);
    for index in 0..5 {
        fill_path(
            &mut pixmap.as_mut(),
            &polygon(&[
                (s * (0.19 + index as f32 * 0.13), s * 0.92),
                (s * (0.27 + index as f32 * 0.13), s * 0.89),
                (s * (0.33 + index as f32 * 0.13), s * 0.97),
                (s * (0.22 + index as f32 * 0.13), s * 0.99),
            ]),
            if index < active {
                state.signal
            } else {
                state.track()
            },
        );
    }

    let steam_count = if state.temp >= 92 {
        3
    } else if state.temp >= 84 {
        2
    } else if state.temp >= 75 {
        1
    } else {
        0
    };
    let steam = if state.light {
        rgba(0x5B, 0x68, 0x73, 210)
    } else {
        rgba(0xD6, 0xE1, 0xE8, 220)
    };
    for index in 0..steam_count {
        let x = s * (0.34 + index as f32 * 0.16);
        stroke_path(
            &mut pixmap.as_mut(),
            &polyline(&[
                (x, s * 0.18),
                (x - s * 0.04, s * 0.13),
                (x + s * 0.04, s * 0.08),
                (x, s * 0.02),
            ]),
            steam,
            state.stroke(),
        );
    }
    pixmap
}
