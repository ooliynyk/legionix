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
    Round,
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
        IconStyle::Brasswork => brasswork(state),
        IconStyle::WastelandTerminal => wasteland_terminal(state),
        IconStyle::ZoneDetector => zone_detector(state),
        IconStyle::NixieBank => nixie_bank(state),
        IconStyle::ReactorHex => reactor_hex(state),
        IconStyle::Cyberdeck => cyberdeck(state),
        IconStyle::Blueprint => blueprint(state),
        IconStyle::IndustrialStencil => industrial_stencil(state),
        IconStyle::Digits
        | IconStyle::Dial
        | IconStyle::ClockworkChronometer
        | IconStyle::CassetteCore
        | IconStyle::CrystalShard
        | IconStyle::OrbitalRelay
        | IconStyle::MechaCrest => {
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

fn fill_oval(pixmap: &mut PixmapMut, x: f32, y: f32, w: f32, h: f32, color: Color) {
    let Some(rect) = Rect::from_xywh(x, y, w.max(1.0), h.max(1.0)) else {
        return;
    };
    let mut builder = PathBuilder::new();
    builder.push_oval(rect);
    fill_path(pixmap, &builder.finish().expect("theme oval"), color);
}

fn stroke_oval(pixmap: &mut PixmapMut, x: f32, y: f32, w: f32, h: f32, color: Color, width: f32) {
    let Some(rect) = Rect::from_xywh(x, y, w.max(1.0), h.max(1.0)) else {
        return;
    };
    let mut builder = PathBuilder::new();
    builder.push_oval(rect);
    stroke_path(pixmap, &builder.finish().expect("theme oval"), color, width);
}

fn fill_circle(pixmap: &mut PixmapMut, x: f32, y: f32, radius: f32, color: Color) {
    let mut builder = PathBuilder::new();
    builder.push_circle(x, y, radius.max(0.5));
    fill_path(pixmap, &builder.finish().expect("theme circle"), color);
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
        DigitFace::Tech | DigitFace::Round => {
            let (width_ratio, gap_ratio, stroke_ratio) = match face {
                DigitFace::Tech => (0.50, 0.13, 0.32),
                DigitFace::Round => (0.46, 0.18, 0.28),
                DigitFace::Pixel => unreachable!(),
            };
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
                DigitFace::Round => segdigits::draw_number_styled(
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

fn horizontal_cells(
    pixmap: &mut PixmapMut,
    state: ThemeState,
    count: usize,
    x: f32,
    y: f32,
    total_width: f32,
    height: f32,
) {
    let gap = (state.s * 0.025).round().max(1.0);
    let cell_width = (total_width - gap * (count - 1) as f32) / count as f32;
    let active = active_cells(state.fan, count);
    for index in 0..count {
        let color = if index < active {
            state.signal
        } else {
            state.track()
        };
        fill_rect(
            pixmap,
            x + index as f32 * (cell_width + gap),
            y,
            cell_width,
            height,
            color,
        );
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

/// Brass/copper octagonal instrument with rivets and a geared fan rack.
fn brasswork(state: ThemeState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("brasswork pixmap");
    let s = state.s;
    let outer = polygon(&[
        (s * 0.18, s * 0.03),
        (s * 0.82, s * 0.03),
        (s * 0.97, s * 0.18),
        (s * 0.97, s * 0.82),
        (s * 0.82, s * 0.97),
        (s * 0.18, s * 0.97),
        (s * 0.03, s * 0.82),
        (s * 0.03, s * 0.18),
    ]);
    let chassis = if state.light {
        rgba(0x4B, 0x36, 0x29, 244)
    } else {
        rgba(0x2B, 0x21, 0x1D, 246)
    };
    let brass = if state.light {
        rgba(0x9B, 0x64, 0x2F, 255)
    } else {
        rgba(0xC0, 0x83, 0x43, 255)
    };
    fill_path(&mut pixmap.as_mut(), &outer, chassis);
    stroke_path(&mut pixmap.as_mut(), &outer, brass, state.stroke());
    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.13,
        s * 0.15,
        s * 0.74,
        s * 0.55,
        rgba(0x12, 0x16, 0x16, 238),
    );
    for &(x, y) in &[(0.16, 0.16), (0.84, 0.16), (0.16, 0.82), (0.84, 0.82)] {
        fill_circle(
            &mut pixmap.as_mut(),
            s * x,
            s * y,
            (s * 0.035).max(0.75),
            brass,
        );
    }
    draw_number(
        &mut pixmap.as_mut(),
        state,
        DigitFace::Tech,
        s * 0.50,
        s * 0.43,
        s * 0.68,
        s * 0.45,
    );
    horizontal_cells(
        &mut pixmap.as_mut(),
        state,
        5,
        s * 0.18,
        s * 0.78,
        s * 0.64,
        s * 0.12,
    );
    pixmap
}

/// Rugged, cut-corner phosphor terminal with a vertical cooling vent.
fn wasteland_terminal(state: ThemeState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("wasteland terminal pixmap");
    let s = state.s;
    let housing = polygon(&[
        (s * 0.05, s * 0.16),
        (s * 0.72, s * 0.05),
        (s * 0.95, s * 0.24),
        (s * 0.89, s * 0.91),
        (s * 0.22, s * 0.97),
        (s * 0.04, s * 0.76),
    ]);
    let olive = if state.light {
        rgba(0x55, 0x5A, 0x3B, 242)
    } else {
        rgba(0x32, 0x37, 0x27, 246)
    };
    let edge = if state.light {
        rgba(0x3F, 0x47, 0x2B, 255)
    } else {
        rgba(0x8F, 0x98, 0x5C, 255)
    };
    fill_path(&mut pixmap.as_mut(), &housing, olive);
    stroke_path(&mut pixmap.as_mut(), &housing, edge, state.stroke());
    let screen = polygon(&[
        (s * 0.12, s * 0.22),
        (s * 0.73, s * 0.16),
        (s * 0.78, s * 0.70),
        (s * 0.15, s * 0.75),
    ]);
    fill_path(&mut pixmap.as_mut(), &screen, rgba(0x0F, 0x18, 0x13, 245));
    stroke_path(
        &mut pixmap.as_mut(),
        &screen,
        rgba(0x8A, 0x92, 0x68, 180),
        state.stroke(),
    );
    draw_number(
        &mut pixmap.as_mut(),
        state,
        DigitFace::Tech,
        s * 0.45,
        s * 0.46,
        s * 0.57,
        s * 0.42,
    );
    vertical_cells(
        &mut pixmap.as_mut(),
        state,
        5,
        s * 0.82,
        s * 0.29,
        s * 0.08,
        s * 0.48,
    );
    fill_circle(
        &mut pixmap.as_mut(),
        s * 0.17,
        s * 0.86,
        (s * 0.028).max(0.6),
        edge,
    );
    pixmap
}

/// Asymmetric industrial dosimeter with antenna notch and detector bars.
fn zone_detector(state: ThemeState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("zone detector pixmap");
    let s = state.s;
    let body = polygon(&[
        (s * 0.16, s * 0.05),
        (s * 0.67, s * 0.05),
        (s * 0.67, s * 0.13),
        (s * 0.88, s * 0.13),
        (s * 0.96, s * 0.25),
        (s * 0.91, s * 0.94),
        (s * 0.11, s * 0.94),
        (s * 0.04, s * 0.21),
    ]);
    let body_color = if state.light {
        rgba(0x4C, 0x52, 0x50, 244)
    } else {
        rgba(0x26, 0x2B, 0x2A, 246)
    };
    let marking = if state.light {
        rgba(0x2D, 0x35, 0x33, 255)
    } else {
        rgba(0xA4, 0xAC, 0x9E, 255)
    };
    fill_path(&mut pixmap.as_mut(), &body, body_color);
    stroke_path(&mut pixmap.as_mut(), &body, marking, state.stroke());
    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.13,
        s * 0.20,
        s * 0.57,
        s * 0.59,
        rgba(0x10, 0x16, 0x15, 242),
    );
    draw_number(
        &mut pixmap.as_mut(),
        state,
        DigitFace::Pixel,
        s * 0.41,
        s * 0.49,
        s * 0.52,
        s * 0.48,
    );
    vertical_cells(
        &mut pixmap.as_mut(),
        state,
        6,
        s * 0.78,
        s * 0.28,
        s * 0.10,
        s * 0.50,
    );
    stroke_path(
        &mut pixmap.as_mut(),
        &polyline(&[(s * 0.74, s * 0.13), (s * 0.79, s * 0.02)]),
        marking,
        state.stroke(),
    );
    pixmap
}

/// Warm tube-bank chassis; tube cages vary with the temperature digit count.
fn nixie_bank(state: ThemeState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("nixie bank pixmap");
    let s = state.s;
    let chassis = polygon(&[
        (s * 0.10, s * 0.12),
        (s * 0.90, s * 0.12),
        (s * 0.97, s * 0.24),
        (s * 0.93, s * 0.91),
        (s * 0.07, s * 0.91),
        (s * 0.03, s * 0.24),
    ]);
    let metal = if state.light {
        rgba(0x3A, 0x2B, 0x27, 246)
    } else {
        rgba(0x1E, 0x18, 0x19, 248)
    };
    let warm = if state.light {
        rgba(0xA5, 0x57, 0x32, 255)
    } else {
        rgba(0xCF, 0x78, 0x46, 255)
    };
    fill_path(&mut pixmap.as_mut(), &chassis, metal);
    stroke_path(&mut pixmap.as_mut(), &chassis, warm, state.stroke());

    let count = state.temp.to_string().len();
    let gap = s * 0.025;
    let bank_width = s * 0.72;
    let tube_width = (bank_width - gap * (count - 1) as f32) / count as f32;
    let start_x = (s - bank_width) / 2.0;
    for index in 0..count {
        let x = start_x + index as f32 * (tube_width + gap);
        fill_oval(
            &mut pixmap.as_mut(),
            x,
            s * 0.18,
            tube_width,
            s * 0.52,
            rgba(0x0C, 0x0B, 0x0E, 230),
        );
        stroke_oval(
            &mut pixmap.as_mut(),
            x,
            s * 0.18,
            tube_width,
            s * 0.52,
            rgba(0xB2, 0x69, 0x42, 155),
            state.stroke(),
        );
    }
    draw_number(
        &mut pixmap.as_mut(),
        state,
        DigitFace::Round,
        s * 0.50,
        s * 0.44,
        s * 0.66,
        s * 0.42,
    );
    horizontal_cells(
        &mut pixmap.as_mut(),
        state,
        4,
        s * 0.25,
        s * 0.79,
        s * 0.50,
        s * 0.07,
    );
    pixmap
}

/// Angular hex core whose six cooling cells fill around the perimeter.
fn reactor_hex(state: ThemeState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("reactor hex pixmap");
    let s = state.s;
    let outer = polygon(&[
        (s * 0.26, s * 0.04),
        (s * 0.74, s * 0.04),
        (s * 0.97, s * 0.50),
        (s * 0.74, s * 0.96),
        (s * 0.26, s * 0.96),
        (s * 0.03, s * 0.50),
    ]);
    let inner = polygon(&[
        (s * 0.31, s * 0.18),
        (s * 0.69, s * 0.18),
        (s * 0.84, s * 0.50),
        (s * 0.69, s * 0.82),
        (s * 0.31, s * 0.82),
        (s * 0.16, s * 0.50),
    ]);
    let shell = if state.light {
        rgba(0x36, 0x3B, 0x40, 240)
    } else {
        rgba(0x20, 0x26, 0x2B, 246)
    };
    let rim = if state.light {
        rgba(0x4D, 0x5C, 0x61, 255)
    } else {
        rgba(0x8C, 0x9A, 0x9A, 255)
    };
    fill_path(&mut pixmap.as_mut(), &outer, shell);
    stroke_path(&mut pixmap.as_mut(), &outer, rim, state.stroke());
    fill_path(&mut pixmap.as_mut(), &inner, rgba(0x10, 0x15, 0x19, 238));
    let cells = [
        (0.39, 0.08),
        (0.61, 0.08),
        (0.84, 0.43),
        (0.61, 0.84),
        (0.39, 0.84),
        (0.08, 0.43),
    ];
    let active = active_cells(state.fan, cells.len());
    for (index, (x, y)) in cells.into_iter().enumerate() {
        fill_rect(
            &mut pixmap.as_mut(),
            s * x,
            s * y,
            s * 0.10,
            s * 0.09,
            if index < active {
                state.signal
            } else {
                state.track()
            },
        );
    }
    draw_number(
        &mut pixmap.as_mut(),
        state,
        DigitFace::Tech,
        s * 0.50,
        s * 0.50,
        s * 0.56,
        s * 0.38,
    );
    pixmap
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

/// Drafting-grid icon with dimension ticks instead of a conventional gauge.
fn blueprint(state: ThemeState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("blueprint pixmap");
    let s = state.s;
    let paper = if state.light {
        rgba(0xE6, 0xED, 0xE9, 205)
    } else {
        rgba(0x16, 0x2D, 0x39, 218)
    };
    let ink = if state.light {
        rgba(0x3B, 0x64, 0x72, 210)
    } else {
        rgba(0x8B, 0xAF, 0xB6, 210)
    };
    let border = polygon(&[
        (s * 0.04, s * 0.04),
        (s * 0.96, s * 0.04),
        (s * 0.96, s * 0.83),
        (s * 0.83, s * 0.96),
        (s * 0.04, s * 0.96),
    ]);
    fill_path(&mut pixmap.as_mut(), &border, paper);
    stroke_path(&mut pixmap.as_mut(), &border, ink, state.stroke());
    for fraction in [0.28_f32, 0.50, 0.72] {
        stroke_path(
            &mut pixmap.as_mut(),
            &polyline(&[(s * fraction, s * 0.10), (s * fraction, s * 0.78)]),
            rgba(
                if state.light { 0x46 } else { 0x81 },
                if state.light { 0x70 } else { 0xA5 },
                if state.light { 0x7C } else { 0xAE },
                82,
            ),
            state.stroke(),
        );
    }
    for fraction in [0.32_f32, 0.56] {
        stroke_path(
            &mut pixmap.as_mut(),
            &polyline(&[(s * 0.10, s * fraction), (s * 0.90, s * fraction)]),
            ink,
            state.stroke(),
        );
    }
    draw_number(
        &mut pixmap.as_mut(),
        state,
        DigitFace::Pixel,
        s * 0.50,
        s * 0.45,
        s * 0.82,
        s * 0.48,
    );
    horizontal_cells(
        &mut pixmap.as_mut(),
        state,
        7,
        s * 0.10,
        s * 0.84,
        s * 0.70,
        s * 0.07,
    );
    stroke_path(
        &mut pixmap.as_mut(),
        &polyline(&[(s * 0.84, s * 0.86), (s * 0.92, s * 0.78)]),
        state.signal,
        state.stroke(),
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
