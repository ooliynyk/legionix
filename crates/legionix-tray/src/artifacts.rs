//! Object-shaped tray artwork with silhouettes unlike the instrument panels
//! in `collection`.
//!
//! The five themes deliberately use different visual nouns: a skeleton
//! chronometer, compact cassette, faceted crystal, orbital relay and winged
//! mecha crest. Temperature remains the primary state-coloured signal; fan
//! speed animates each object's own moving/energised parts.

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapMut, Rect, Stroke,
    Transform,
};

use crate::render::{
    IconStyle, glyph_shadow_color_with_custom, glyph_shadow_offset, state_color_with_custom,
};
use crate::segdigits;

#[derive(Clone, Copy)]
struct ArtifactState {
    size: u32,
    s: f32,
    temp: u32,
    fan: f32,
    light: bool,
    signal: Color,
    shadow: Color,
    shadow_offset: f32,
}

impl ArtifactState {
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
            rgba(0x18, 0x20, 0x28, 82)
        } else {
            rgba(0xF1, 0xF3, 0xF5, 78)
        }
    }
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
    let state = ArtifactState::new(size, temp, fan_frac, profile, light_scheme, custom_color);
    match style {
        IconStyle::ClockworkChronometer => clockwork_chronometer(state),
        IconStyle::CassetteCore => cassette_core(state),
        IconStyle::CrystalShard => crystal_shard(state),
        IconStyle::OrbitalRelay => orbital_relay(state),
        IconStyle::MechaCrest => mecha_crest(state),
        _ => unreachable!("non-artifact style routed to artifact renderer"),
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
    path.finish().expect("artifact polygon")
}

fn polyline(points: &[(f32, f32)]) -> Path {
    let mut path = PathBuilder::new();
    path.move_to(points[0].0, points[0].1);
    for &(x, y) in &points[1..] {
        path.line_to(x, y);
    }
    path.finish().expect("artifact polyline")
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
    pixmap.stroke_path(
        path,
        &paint(color, true),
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

fn fill_rect(pixmap: &mut PixmapMut, x: f32, y: f32, w: f32, h: f32, color: Color) {
    let Some(rect) = Rect::from_xywh(x.round(), y.round(), w.round().max(1.0), h.round().max(1.0))
    else {
        return;
    };
    pixmap.fill_rect(rect, &paint(color, false), Transform::identity(), None);
}

fn fill_circle(pixmap: &mut PixmapMut, x: f32, y: f32, radius: f32, color: Color) {
    let mut builder = PathBuilder::new();
    builder.push_circle(x, y, radius.max(0.5));
    fill_path(pixmap, &builder.finish().expect("artifact circle"), color);
}

fn stroke_circle(pixmap: &mut PixmapMut, x: f32, y: f32, radius: f32, color: Color, width: f32) {
    let mut builder = PathBuilder::new();
    builder.push_circle(x, y, radius.max(0.5));
    stroke_path(
        pixmap,
        &builder.finish().expect("artifact circle"),
        color,
        width,
    );
}

fn active_cells(fan: f32, count: usize) -> usize {
    if fan <= 0.0 {
        0
    } else {
        (fan * count as f32).ceil() as usize
    }
}

fn draw_number(
    pixmap: &mut PixmapMut,
    state: ArtifactState,
    cx: f32,
    cy: f32,
    available_width: f32,
    maximum_height: f32,
    pixel_face: bool,
) {
    if pixel_face {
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
        return;
    }

    let count = state.temp.to_string().len() as f32;
    let width_ratio = 0.49;
    let gap_ratio = 0.13;
    let width_per_h = count * width_ratio + (count - 1.0) * width_ratio * gap_ratio;
    let height = maximum_height.min(available_width / width_per_h);
    segdigits::draw_number_tech(
        pixmap,
        state.temp,
        cx + state.shadow_offset,
        cy + state.shadow_offset,
        height,
        state.shadow,
        width_ratio,
        gap_ratio,
        0.31,
    );
    segdigits::draw_number_tech(
        pixmap,
        state.temp,
        cx,
        cy,
        height,
        state.signal,
        width_ratio,
        gap_ratio,
        0.31,
    );
}

/// Skeleton pocket chronometer with a winding crown and exposed gear train.
///
/// The six lower escapement jewels fill with fan speed. Unlike the flat dial
/// theme, the readout sits inside a watch object with visible clockwork.
fn clockwork_chronometer(state: ArtifactState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("clockwork chronometer pixmap");
    let s = state.s;
    let brass = if state.light {
        rgba(0x8E, 0x58, 0x27, 255)
    } else {
        rgba(0xD0, 0x91, 0x4E, 255)
    };
    let steel = if state.light {
        rgba(0x43, 0x3A, 0x32, 245)
    } else {
        rgba(0x22, 0x1D, 0x1C, 248)
    };
    let face = rgba(0x0D, 0x11, 0x12, 238);

    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.75,
        s * 0.05,
        s * 0.15,
        s * 0.13,
        brass,
    );
    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.80,
        s * 0.01,
        s * 0.05,
        s * 0.07,
        steel,
    );
    fill_circle(&mut pixmap.as_mut(), s * 0.48, s * 0.53, s * 0.45, steel);
    stroke_circle(
        &mut pixmap.as_mut(),
        s * 0.48,
        s * 0.53,
        s * 0.43,
        brass,
        state.stroke(),
    );
    fill_circle(&mut pixmap.as_mut(), s * 0.48, s * 0.53, s * 0.34, face);

    for &(x, y, r) in &[
        (0.25, 0.31, 0.085),
        (0.71, 0.31, 0.065),
        (0.25, 0.70, 0.060),
    ] {
        stroke_circle(
            &mut pixmap.as_mut(),
            s * x,
            s * y,
            s * r,
            brass,
            state.stroke(),
        );
        fill_circle(
            &mut pixmap.as_mut(),
            s * x,
            s * y,
            (s * 0.018).max(0.5),
            brass,
        );
    }

    let jewels = [
        (0.33, 0.85),
        (0.40, 0.89),
        (0.47, 0.91),
        (0.54, 0.90),
        (0.61, 0.87),
        (0.68, 0.82),
    ];
    let active = active_cells(state.fan, jewels.len());
    for (index, (x, y)) in jewels.into_iter().enumerate() {
        fill_circle(
            &mut pixmap.as_mut(),
            s * x,
            s * y,
            (s * 0.026).max(0.55),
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
        s * 0.50,
        s * 0.54,
        s * 0.52,
        s * 0.35,
        false,
    );
    pixmap
}

/// Compact audio cassette: the temperature occupies its label window while
/// the two hubs and six tape perforations turn into the fan-speed language.
fn cassette_core(state: ArtifactState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("cassette core pixmap");
    let s = state.s;
    let shell = if state.light {
        rgba(0xD0, 0xC8, 0xB6, 244)
    } else {
        rgba(0x39, 0x3A, 0x3D, 246)
    };
    let edge = if state.light {
        rgba(0x50, 0x4A, 0x42, 255)
    } else {
        rgba(0xB8, 0xB1, 0x9F, 255)
    };
    let body = polygon(&[
        (s * 0.06, s * 0.18),
        (s * 0.16, s * 0.08),
        (s * 0.84, s * 0.08),
        (s * 0.94, s * 0.18),
        (s * 0.94, s * 0.86),
        (s * 0.84, s * 0.94),
        (s * 0.16, s * 0.94),
        (s * 0.06, s * 0.86),
    ]);
    fill_path(&mut pixmap.as_mut(), &body, shell);
    stroke_path(&mut pixmap.as_mut(), &body, edge, state.stroke());
    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.15,
        s * 0.18,
        s * 0.70,
        s * 0.42,
        rgba(0x11, 0x15, 0x17, 235),
    );
    draw_number(
        &mut pixmap.as_mut(),
        state,
        s * 0.50,
        s * 0.39,
        s * 0.62,
        s * 0.34,
        true,
    );

    for x in [0.30_f32, 0.70] {
        stroke_circle(
            &mut pixmap.as_mut(),
            s * x,
            s * 0.73,
            s * 0.105,
            edge,
            state.stroke(),
        );
        fill_circle(
            &mut pixmap.as_mut(),
            s * x,
            s * 0.73,
            s * 0.035,
            state.signal,
        );
    }
    stroke_path(
        &mut pixmap.as_mut(),
        &polyline(&[(s * 0.40, s * 0.73), (s * 0.60, s * 0.73)]),
        edge,
        state.stroke(),
    );

    let active = active_cells(state.fan, 6);
    for index in 0..6 {
        fill_rect(
            &mut pixmap.as_mut(),
            s * (0.20 + index as f32 * 0.105),
            s * 0.86,
            s * 0.055,
            s * 0.045,
            if index < active {
                state.signal
            } else {
                state.track()
            },
        );
    }
    pixmap
}

/// Tall asymmetric fantasy crystal. Fan speed energises independent facets,
/// so it reads as a filling shard rather than a conventional gauge.
fn crystal_shard(state: ArtifactState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("crystal shard pixmap");
    let s = state.s;
    let edge = if state.light {
        rgba(0x3D, 0x55, 0x67, 255)
    } else {
        rgba(0x91, 0xB4, 0xC4, 255)
    };
    let crystal = polygon(&[
        (s * 0.47, s * 0.02),
        (s * 0.79, s * 0.20),
        (s * 0.93, s * 0.60),
        (s * 0.58, s * 0.98),
        (s * 0.18, s * 0.83),
        (s * 0.05, s * 0.39),
        (s * 0.26, s * 0.13),
    ]);
    fill_path(
        &mut pixmap.as_mut(),
        &crystal,
        if state.light {
            rgba(0xC4, 0xD8, 0xDC, 190)
        } else {
            rgba(0x18, 0x2A, 0x34, 225)
        },
    );
    stroke_path(&mut pixmap.as_mut(), &crystal, edge, state.stroke());

    let facets = [
        polygon(&[
            (s * 0.47, s * 0.05),
            (s * 0.47, s * 0.28),
            (s * 0.28, s * 0.15),
        ]),
        polygon(&[
            (s * 0.49, s * 0.05),
            (s * 0.76, s * 0.21),
            (s * 0.49, s * 0.28),
        ]),
        polygon(&[
            (s * 0.08, s * 0.40),
            (s * 0.26, s * 0.18),
            (s * 0.25, s * 0.52),
        ]),
        polygon(&[
            (s * 0.79, s * 0.23),
            (s * 0.90, s * 0.58),
            (s * 0.73, s * 0.50),
        ]),
        polygon(&[
            (s * 0.20, s * 0.80),
            (s * 0.46, s * 0.70),
            (s * 0.56, s * 0.95),
        ]),
        polygon(&[
            (s * 0.49, s * 0.70),
            (s * 0.72, s * 0.53),
            (s * 0.58, s * 0.95),
        ]),
    ];
    let active = active_cells(state.fan, facets.len());
    for (index, facet) in facets.iter().enumerate() {
        fill_path(
            &mut pixmap.as_mut(),
            facet,
            if index < active {
                Color::from_rgba(
                    state.signal.red(),
                    state.signal.green(),
                    state.signal.blue(),
                    0.48,
                )
                .expect("crystal facet colour")
            } else {
                state.track()
            },
        );
    }
    stroke_path(
        &mut pixmap.as_mut(),
        &polyline(&[
            (s * 0.47, s * 0.04),
            (s * 0.47, s * 0.29),
            (s * 0.25, s * 0.53),
            (s * 0.47, s * 0.70),
            (s * 0.58, s * 0.95),
        ]),
        edge,
        state.stroke(),
    );
    draw_number(
        &mut pixmap.as_mut(),
        state,
        s * 0.49,
        s * 0.51,
        s * 0.55,
        s * 0.34,
        false,
    );
    pixmap
}

/// Space relay with two solar wings and a compact central telemetry module.
/// Fan speed charges the panel cells from the body outwards.
fn orbital_relay(state: ArtifactState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("orbital relay pixmap");
    let s = state.s;
    let frame = if state.light {
        rgba(0x3D, 0x4C, 0x58, 255)
    } else {
        rgba(0x9D, 0xAC, 0xB8, 255)
    };
    let array = if state.light {
        rgba(0x2C, 0x55, 0x6F, 220)
    } else {
        rgba(0x1C, 0x35, 0x52, 235)
    };
    let body = polygon(&[
        (s * 0.37, s * 0.18),
        (s * 0.63, s * 0.18),
        (s * 0.78, s * 0.35),
        (s * 0.78, s * 0.67),
        (s * 0.62, s * 0.84),
        (s * 0.38, s * 0.84),
        (s * 0.22, s * 0.67),
        (s * 0.22, s * 0.35),
    ]);
    fill_path(
        &mut pixmap.as_mut(),
        &body,
        if state.light {
            rgba(0xD2, 0xD7, 0xD8, 245)
        } else {
            rgba(0x2D, 0x34, 0x3B, 248)
        },
    );
    stroke_path(&mut pixmap.as_mut(), &body, frame, state.stroke());

    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.01,
        s * 0.31,
        s * 0.21,
        s * 0.42,
        array,
    );
    fill_rect(
        &mut pixmap.as_mut(),
        s * 0.78,
        s * 0.31,
        s * 0.21,
        s * 0.42,
        array,
    );
    stroke_path(
        &mut pixmap.as_mut(),
        &polyline(&[(s * 0.50, s * 0.18), (s * 0.58, s * 0.04)]),
        frame,
        state.stroke(),
    );
    fill_circle(
        &mut pixmap.as_mut(),
        s * 0.59,
        s * 0.035,
        (s * 0.028).max(0.6),
        state.signal,
    );

    let cells = [
        (0.02, 0.33),
        (0.02, 0.48),
        (0.02, 0.63),
        (0.84, 0.33),
        (0.84, 0.48),
        (0.84, 0.63),
    ];
    let active = active_cells(state.fan, cells.len());
    for (index, (x, y)) in cells.into_iter().enumerate() {
        fill_rect(
            &mut pixmap.as_mut(),
            s * x,
            s * y,
            s * 0.14,
            s * 0.08,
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
        s * 0.50,
        s * 0.53,
        s * 0.48,
        s * 0.34,
        false,
    );
    pixmap
}

/// Winged mecha insignia. Cooling load lights six armour feathers while the
/// central shield keeps the temperature readable.
fn mecha_crest(state: ArtifactState) -> Pixmap {
    let mut pixmap = Pixmap::new(state.size, state.size).expect("mecha crest pixmap");
    let s = state.s;
    let armour = if state.light {
        rgba(0xC8, 0xCC, 0xCE, 238)
    } else {
        rgba(0x36, 0x3C, 0x43, 244)
    };
    let edge = if state.light {
        rgba(0x3E, 0x47, 0x50, 255)
    } else {
        rgba(0xA7, 0xB1, 0xBA, 255)
    };
    let left_wing = polygon(&[
        (s * 0.05, s * 0.20),
        (s * 0.43, s * 0.36),
        (s * 0.38, s * 0.76),
        (s * 0.05, s * 0.92),
        (s * 0.17, s * 0.64),
        (s * 0.02, s * 0.53),
    ]);
    let right_wing = polygon(&[
        (s * 0.95, s * 0.20),
        (s * 0.57, s * 0.36),
        (s * 0.62, s * 0.76),
        (s * 0.95, s * 0.92),
        (s * 0.83, s * 0.64),
        (s * 0.98, s * 0.53),
    ]);
    fill_path(&mut pixmap.as_mut(), &left_wing, armour);
    fill_path(&mut pixmap.as_mut(), &right_wing, armour);
    stroke_path(&mut pixmap.as_mut(), &left_wing, edge, state.stroke());
    stroke_path(&mut pixmap.as_mut(), &right_wing, edge, state.stroke());

    let feathers = [
        polygon(&[
            (s * 0.06, s * 0.27),
            (s * 0.35, s * 0.39),
            (s * 0.16, s * 0.46),
        ]),
        polygon(&[
            (s * 0.04, s * 0.52),
            (s * 0.34, s * 0.50),
            (s * 0.16, s * 0.63),
        ]),
        polygon(&[
            (s * 0.11, s * 0.82),
            (s * 0.35, s * 0.62),
            (s * 0.27, s * 0.80),
        ]),
        polygon(&[
            (s * 0.94, s * 0.27),
            (s * 0.65, s * 0.39),
            (s * 0.84, s * 0.46),
        ]),
        polygon(&[
            (s * 0.96, s * 0.52),
            (s * 0.66, s * 0.50),
            (s * 0.84, s * 0.63),
        ]),
        polygon(&[
            (s * 0.89, s * 0.82),
            (s * 0.65, s * 0.62),
            (s * 0.73, s * 0.80),
        ]),
    ];
    let active = active_cells(state.fan, feathers.len());
    for (index, feather) in feathers.iter().enumerate() {
        fill_path(
            &mut pixmap.as_mut(),
            feather,
            if index < active {
                state.signal
            } else {
                state.track()
            },
        );
    }

    let shield = polygon(&[
        (s * 0.36, s * 0.11),
        (s * 0.64, s * 0.11),
        (s * 0.76, s * 0.34),
        (s * 0.67, s * 0.78),
        (s * 0.50, s * 0.96),
        (s * 0.33, s * 0.78),
        (s * 0.24, s * 0.34),
    ]);
    fill_path(&mut pixmap.as_mut(), &shield, rgba(0x10, 0x15, 0x1A, 244));
    stroke_path(&mut pixmap.as_mut(), &shield, edge, state.stroke());
    fill_path(
        &mut pixmap.as_mut(),
        &polygon(&[
            (s * 0.42, s * 0.13),
            (s * 0.58, s * 0.13),
            (s * 0.50, s * 0.27),
        ]),
        state.signal,
    );
    draw_number(
        &mut pixmap.as_mut(),
        state,
        s * 0.50,
        s * 0.55,
        s * 0.48,
        s * 0.33,
        false,
    );
    pixmap
}
