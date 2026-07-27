//! Original tray artwork collection beyond the flat digits and dial styles.
//!
//! Every renderer works at the requested final size, uses flat theme-specific
//! shades, and keeps temperature in the shared state colour. Fan speed uses a
//! deliberately different mechanical vocabulary per theme: teeth, vents,
//! dosimeter bars, cathode pips, reactor cells, HUD ticks, ruler marks, or
//! chevrons.

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapMut, Rect, Stroke,
    Transform,
};

use crate::render::{
    IconStyle, glyph_shadow_color_with_custom, glyph_shadow_offset, state_color_with_custom,
};
use crate::segdigits;

#[derive(Clone, Copy)]
struct ThemeState {
    size: u32,
    s: f32,
    temp: u32,
    fan: f32,
    light: bool,
    signal: Color,
    shadow: Color,
    shadow_offset: f32,
}

impl ThemeState {
    fn new(
        size: u32,
        temp: i64,
        fan_frac: f32,
        profile: &str,
        light: bool,
        custom_color: Option<[u8; 3]>,
    ) -> Self {
        let temp = temp.clamp(0, 999) as u32;
        Self {
            size,
            s: size as f32,
            temp,
            fan: fan_frac.clamp(0.0, 1.0),
            light,
            signal: state_color_with_custom(profile, temp, light, custom_color),
            shadow: glyph_shadow_color_with_custom(light, custom_color),
            shadow_offset: glyph_shadow_offset(size),
        }
    }

    fn stroke(self) -> f32 {
        (self.s * 0.055).round().max(1.0)
    }

    fn track(self) -> Color {
        if self.light {
            rgba(0x18, 0x20, 0x28, 80)
        } else {
            rgba(0xF1, 0xF3, 0xF5, 76)
        }
    }
}

#[derive(Clone, Copy)]
enum DigitFace {
    Tech,
    Pixel,
}

pub(crate) fn render_pixmap_with_custom(
    style: IconStyle,
    size: u32,
    temp: i64,
    fan_frac: f32,
    profile: &str,
    light_scheme: bool,
    custom_color: Option<[u8; 3]>,
) -> Pixmap {
    let state = ThemeState::new(size, temp, fan_frac, profile, light_scheme, custom_color);
    match style {
        IconStyle::Cyberdeck => cyberdeck(state),
        IconStyle::IndustrialStencil => industrial_stencil(state),
        IconStyle::Digits | IconStyle::Dial => {
            unreachable!("legacy styles are rendered by their owning modules")
        }
    }
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(r, g, b, a)
}

fn paint(color: Color, anti_alias: bool) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = anti_alias;
    paint
}

fn polygon(points: &[(f32, f32)]) -> Path {
    let mut path = PathBuilder::new();
    path.move_to(points[0].0, points[0].1);
    for &(x, y) in &points[1..] {
        path.line_to(x, y);
    }
    path.close();
    path.finish().expect("theme polygon")
}

fn polyline(points: &[(f32, f32)]) -> Path {
    let mut path = PathBuilder::new();
    path.move_to(points[0].0, points[0].1);
    for &(x, y) in &points[1..] {
        path.line_to(x, y);
    }
    path.finish().expect("theme polyline")
}

fn fill_path(pixmap: &mut PixmapMut, path: &Path, color: Color) {
    pixmap.fill_path(
        path,
        &paint(color, true),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

fn stroke_path(pixmap: &mut PixmapMut, path: &Path, color: Color, width: f32) {
    let stroke = Stroke {
        width: width.round().max(1.0),
        line_cap: LineCap::Butt,
        line_join: LineJoin::Bevel,
        ..Stroke::default()
    };
    pixmap.stroke_path(
        path,
        &paint(color, true),
        &stroke,
        Transform::identity(),
        None,
    );
}

fn fill_rect(pixmap: &mut PixmapMut, x: f32, y: f32, w: f32, h: f32, color: Color) {
    let x = x.round();
    let y = y.round();
    let w = w.round().max(1.0);
    let h = h.round().max(1.0);
    let Some(rect) = Rect::from_xywh(x, y, w, h) else {
        return;
    };
    pixmap.fill_rect(rect, &paint(color, false), Transform::identity(), None);
}

fn draw_number(
    pixmap: &mut PixmapMut,
    state: ThemeState,
    face: DigitFace,
    cx: f32,
    cy: f32,
    available_width: f32,
    maximum_height: f32,
) {
    match face {
        DigitFace::Pixel => {
            let count = state.temp.to_string().len() as f32;
            let cells_w = count * 3.0 + count - 1.0;
            let pixel = (available_width / cells_w)
                .min(maximum_height / 5.0)
                .floor()
                .max(1.0);
            segdigits::draw_pixel_number(
                pixmap,
                state.temp,
                cx + state.shadow_offset,
                cy + state.shadow_offset,
                pixel,
                state.shadow,
            );
            segdigits::draw_pixel_number(pixmap, state.temp, cx, cy, pixel, state.signal);
        }
        DigitFace::Tech => {
            let (width_ratio, gap_ratio, stroke_ratio) = (0.50, 0.13, 0.32);
            let count = state.temp.to_string().len() as f32;
            let width_per_h = count * width_ratio + (count - 1.0) * width_ratio * gap_ratio;
            let height = maximum_height.min(available_width / width_per_h);
            let draw = |pixmap: &mut PixmapMut, x, y, color| match face {
                DigitFace::Tech => segdigits::draw_number_tech(
                    pixmap,
                    state.temp,
                    x,
                    y,
                    height,
                    color,
                    width_ratio,
                    gap_ratio,
                    stroke_ratio,
                ),
                DigitFace::Pixel => unreachable!(),
            };
            draw(
                pixmap,
                cx + state.shadow_offset,
                cy + state.shadow_offset,
                state.shadow,
            );
            draw(pixmap, cx, cy, state.signal);
        }
    }
}

fn active_cells(fan: f32, count: usize) -> usize {
    if fan <= 0.0 {
        0
    } else {
        (fan * count as f32).ceil() as usize
    }
}

fn vertical_cells(
    pixmap: &mut PixmapMut,
    state: ThemeState,
    count: usize,
    x: f32,
    y: f32,
    width: f32,
    total_height: f32,
) {
    let gap = (state.s * 0.025).round().max(1.0);
    let cell_height = (total_height - gap * (count - 1) as f32) / count as f32;
    let active = active_cells(state.fan, count);
    for index in 0..count {
        let from_bottom = count - 1 - index;
        let color = if index < active {
            state.signal
        } else {
            state.track()
        };
        fill_rect(
            pixmap,
            x,
            y + from_bottom as f32 * (cell_height + gap),
            width,
            cell_height,
            color,
        );
    }
}

/// Open asymmetric HUD: large left readout and a right-hand telemetry rail.
fn cyberdeck(state: ThemeState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("cyberdeck pixmap");
    let s = state.s;
    let frame = if state.light {
        rgba(0x2D, 0x3C, 0x43, 255)
    } else {
        rgba(0x8A, 0x9A, 0xA0, 255)
    };
    let stroke = state.stroke();
    stroke_path(
        &mut pixmap.as_mut(),
        &polyline(&[
            (s * 0.04, s * 0.32),
            (s * 0.04, s * 0.06),
            (s * 0.38, s * 0.06),
        ]),
        frame,
        stroke,
    );
    stroke_path(
        &mut pixmap.as_mut(),
        &polyline(&[
            (s * 0.62, s * 0.94),
            (s * 0.96, s * 0.94),
            (s * 0.96, s * 0.66),
        ]),
        frame,
        stroke,
    );
    stroke_path(
        &mut pixmap.as_mut(),
        &polyline(&[(s * 0.52, s * 0.13), (s * 0.82, s * 0.13)]),
        frame,
        stroke,
    );
    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.08,
        s * 0.23,
        s * 0.67,
        s * 0.55,
        if state.light {
            rgba(0xEA, 0xEE, 0xEC, 154)
        } else {
            rgba(0x12, 0x18, 0x1C, 190)
        },
    );
    draw_number(
        &mut pixmap.as_mut(),
        state,
        DigitFace::Tech,
        s * 0.40,
        s * 0.50,
        s * 0.58,
        s * 0.48,
    );
    vertical_cells(
        &mut pixmap.as_mut(),
        state,
        6,
        s * 0.82,
        s * 0.24,
        s * 0.10,
        s * 0.50,
    );
    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.67,
        s * 0.82,
        s * 0.13,
        s * 0.06,
        state.signal,
    );
    pixmap
}

/// Cut-corner rugged plate with a true pixel-stencil face and fan chevrons.
fn industrial_stencil(state: ThemeState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("industrial stencil pixmap");
    let s = state.s;
    let plate = polygon(&[
        (s * 0.15, s * 0.03),
        (s * 0.96, s * 0.03),
        (s * 0.96, s * 0.75),
        (s * 0.76, s * 0.96),
        (s * 0.04, s * 0.96),
        (s * 0.04, s * 0.18),
    ]);
    let steel = if state.light {
        rgba(0xD0, 0xCF, 0xC4, 238)
    } else {
        rgba(0x35, 0x37, 0x35, 244)
    };
    let edge = if state.light {
        rgba(0x42, 0x43, 0x3E, 255)
    } else {
        rgba(0xA7, 0xA7, 0x98, 255)
    };
    fill_path(&mut pixmap.as_mut(), &plate, steel);
    stroke_path(&mut pixmap.as_mut(), &plate, edge, state.stroke());
    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.11,
        s * 0.15,
        s * 0.78,
        s * 0.55,
        if state.light {
            rgba(0xF0, 0xEF, 0xE7, 180)
        } else {
            rgba(0x18, 0x1A, 0x19, 205)
        },
    );
    draw_number(
        &mut pixmap.as_mut(),
        state,
        DigitFace::Pixel,
        s * 0.50,
        s * 0.43,
        s * 0.74,
        s * 0.46,
    );

    let active = active_cells(state.fan, 4);
    for index in 0..4 {
        let x = s * (0.13 + index as f32 * 0.19);
        let chevron = polygon(&[
            (x, s * 0.77),
            (x + s * 0.10, s * 0.77),
            (x + s * 0.16, s * 0.86),
            (x + s * 0.10, s * 0.94),
            (x, s * 0.94),
            (x + s * 0.06, s * 0.86),
        ]);
        fill_path(
            &mut pixmap.as_mut(),
            &chevron,
            if index < active {
                state.signal
            } else {
                state.track()
            },
        );
    }
    pixmap
}
