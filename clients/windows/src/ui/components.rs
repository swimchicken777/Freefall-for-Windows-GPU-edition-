//! Reusable macOS-style interactive Direct2D controls: DropMark, Keycap,
//! ModeSegments, CanopySwitch, PrimaryButton, SecondaryButton, LinkButton,
//! StepGlyph, SectionHeader, and HitList hit-testing.
//!
//! 1:1 port of `app/Sources/FreefallApp/Components.swift`.

use freefall_protocol::Mode;

use super::d2d::{AlignH, AlignV, Canvas};
use super::state::StepStatus;
use super::theme::{Rgba, TypeStyle, palette, radius};
use super::view_state::mode_title;

#[derive(Debug, Clone)]
pub struct HitRegion<A> {
    pub rect: [f32; 4],
    pub action: A,
    pub cursor_hand: bool,
}

#[derive(Debug)]
pub struct HitList<A> {
    pub items: Vec<HitRegion<A>>,
}

impl<A> Default for HitList<A> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

impl<A: Clone> HitList<A> {
    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn push(&mut self, x: f32, y: f32, w: f32, h: f32, action: A) {
        self.items.push(HitRegion {
            rect: [x, y, w, h],
            action,
            cursor_hand: true,
        });
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<A> {
        self.items
            .iter()
            .rev()
            .find(|r| x >= r.rect[0] && x <= r.rect[0] + r.rect[2] && y >= r.rect[1] && y <= r.rect[1] + r.rect[3])
            .map(|r| r.action.clone())
    }
}

/// The product name the windows carry.
pub const APP_NAME: &str = "Freefall for Windows (GPU edition)";

/// This edition's mark, in the corner of every window: the orb and arc of
/// its logo (assets/windows-gpu-logo-*.svg, and packaging/freefall.ico).
pub fn paint_drop_mark(canvas: &Canvas, x: f32, y: f32, size: f32, _dark: bool) {
    let rgb = |r: u8, g: u8, b: u8| Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 };
    let (deep, mid, hi) = (rgb(0x0B, 0x7F, 0x76), rgb(0x22, 0xC7, 0xB0), rgb(0x7F, 0xF5, 0xE3));
    let (cx, cy) = (x + size / 2.0, y + size / 2.0);
    let r = size * 0.36;
    // The orb: dark rim, the body, a lighter side towards the light.
    canvas.fill_circle(cx, cy, r, deep);
    canvas.fill_circle(cx - r * 0.06, cy - r * 0.08, r * 0.90, mid);
    canvas.fill_circle(cx - r * 0.24, cy - r * 0.30, r * 0.46, hi.with_alpha(0.55));
    canvas.fill_circle(cx - r * 0.34, cy - r * 0.42, r * 0.20, Rgba::WHITE.with_alpha(0.60));
    // The arc: a quarter circle from the top round to the right.
    let ar = size * 0.48;
    let k = ar * 0.5523;
    if let Some(arc) = canvas.build_path(|p| {
        p.begin_hollow(cx, cy - ar);
        p.cubic_to(cx + k, cy - ar, cx + ar, cy - k, cx + ar, cy);
        p.end_open();
    }) {
        canvas.stroke_path(&arc, hi.with_alpha(0.9), (size * 0.07).max(1.25), false);
    }
}

pub fn paint_keycap(canvas: &Canvas, x: f32, y: f32, text: &str, lit: bool, dark: bool) -> f32 {
    let (tw, _) = canvas.ctx.measure_text(text, TypeStyle::Mono.size(), TypeStyle::Mono.weight(), true, 240.0);
    let w = (tw + 12.0).max(22.0);
    let h = 20.0;
    canvas.fill_round_rect(x, y, w, h, 5.0, palette::SURFACE.resolve(dark));
    let stroke = if lit {
        palette::CANOPY.resolve(dark)
    } else {
        palette::HAIRLINE_STRONG.resolve(dark)
    };
    canvas.stroke_round_rect(x, y, w, h, 5.0, stroke, if lit { 1.5 } else { 0.75 });
    canvas.draw_text(
        text,
        x,
        y,
        w,
        h,
        TypeStyle::Mono,
        palette::INK2.resolve(dark),
        AlignH::Center,
        AlignV::Center,
        false,
    );
    w
}

pub fn paint_mode_segments<A: Clone>(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    current: Mode,
    drive_allowed: bool,
    dark: bool,
    hits: &mut HitList<A>,
    make_action: impl Fn(Mode) -> A,
) {
    let h = 28.0;
    canvas.fill_round_rect(x, y, w, h, 9.0, palette::SURFACE_SUNKEN.resolve(dark));
    let modes = [Mode::DryRun, Mode::Background, Mode::Drive, Mode::Guide];
    let seg_w = (w - 4.0 - 6.0) / 4.0;
    for (idx, m) in modes.iter().enumerate() {
        let sx = x + 2.0 + idx as f32 * (seg_w + 2.0);
        let sy = y + 2.0;
        let sh = 24.0;
        let selected = *m == current;
        let disabled = *m == Mode::Drive && !drive_allowed;
        if selected {
            canvas.fill_round_rect(sx, sy + 1.0, seg_w, sh, radius::SEGMENT, Rgba::BLACK.with_alpha(0.08));
            canvas.fill_round_rect(sx, sy, seg_w, sh, radius::SEGMENT, palette::SURFACE.resolve(dark));
        }
        let col = if disabled {
            palette::INK3.resolve(dark)
        } else {
            palette::INK.resolve(dark)
        };
        canvas.draw_text_custom(
            mode_title(*m),
            sx,
            sy,
            seg_w,
            sh,
            12.0,
            if selected { 600 } else { 400 },
            false,
            col,
            AlignH::Center,
            AlignV::Center,
            false,
        );
        if !disabled {
            hits.push(sx, sy, seg_w, sh, make_action(*m));
        }
    }
}

pub fn paint_canopy_switch(canvas: &Canvas, x: f32, y: f32, on: bool, dark: bool) -> [f32; 4] {
    let w = 32.0;
    let h = 19.0;
    let bg = if on {
        palette::CANOPY.resolve(dark)
    } else {
        palette::INK.resolve(dark).with_alpha(0.14)
    };
    canvas.fill_round_rect(x, y, w, h, h / 2.0, bg);
    let kx = if on { x + w - 18.0 } else { x + 1.0 };
    canvas.fill_circle(kx + 8.5, y + 10.0, 8.5, Rgba::BLACK.with_alpha(0.18));
    canvas.fill_circle(kx + 8.5, y + 9.5, 8.5, Rgba::WHITE);
    [x, y, w, h]
}

pub fn paint_primary_button(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, label: &str, hovered: bool, dark: bool) {
    let top = palette::CANOPY_HI.resolve(dark);
    let bot = if hovered {
        palette::CANOPY_DEEP.resolve(dark)
    } else {
        palette::CANOPY.resolve(dark)
    };
    canvas.fill_round_rect(x, y + 2.0, w, h, radius::BUTTON, palette::CANOPY.resolve(dark).with_alpha(0.30));
    canvas.fill_linear_gradient_rect(x, y, w, h, radius::BUTTON, [x, y], [x, y + h], &[(0.0, top), (1.0, bot)]);
    canvas.draw_text_custom(label, x, y, w, h, 12.5, 600, false, Rgba::WHITE, AlignH::Center, AlignV::Center, false);
}

pub fn paint_secondary_button(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, label: &str, hovered: bool, dark: bool) {
    let bg = if hovered {
        palette::SURFACE_SUNKEN.resolve(dark)
    } else {
        palette::SURFACE.resolve(dark)
    };
    canvas.fill_round_rect(x, y, w, h, radius::BUTTON, bg);
    canvas.stroke_round_rect(x, y, w, h, radius::BUTTON, palette::HAIRLINE_STRONG.resolve(dark), 0.75);
    canvas.draw_text_custom(label, x, y, w, h, 12.5, 500, false, palette::INK.resolve(dark), AlignH::Center, AlignV::Center, false);
}

pub fn paint_link_button(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, label: &str, color: Rgba) {
    canvas.draw_text(label, x, y, w, h, TypeStyle::Callout, color, AlignH::Center, AlignV::Center, false);
}

pub fn paint_step_glyph(canvas: &Canvas, cx: f32, cy: f32, status: StepStatus, time_s: f64, dark: bool) {
    let r = 8.0;
    match status {
        StepStatus::Done => {
            canvas.fill_circle(cx, cy, r, palette::CANOPY_SOFT.resolve(dark));
            let c = palette::CANOPY.resolve(dark);
            canvas.draw_line([cx - 3.2, cy + 0.2], [cx - 0.8, cy + 2.6], c, 1.6, false);
            canvas.draw_line([cx - 0.8, cy + 2.6], [cx + 3.4, cy - 2.2], c, 1.6, false);
        }
        StepStatus::Active => {
            canvas.fill_circle(cx, cy, r, palette::CANOPY_SOFT.resolve(dark));
            let pulse = (0.5 + 0.5 * (time_s * 4.0).cos()) as f32;
            canvas.fill_circle(cx, cy, 3.0, palette::CANOPY.resolve(dark).with_alpha(pulse));
        }
        StepStatus::Waiting => {
            canvas.stroke_circle(cx, cy, 6.0, palette::HOLD.resolve(dark), 2.0);
        }
        StepStatus::Todo => {
            canvas.stroke_circle(cx, cy, 6.5, palette::INK3.resolve(dark), 1.0);
        }
        StepStatus::Failed => {
            canvas.fill_circle(cx, cy, r, palette::CUTAWAY.resolve(dark).with_alpha(0.14));
            let c = palette::CUTAWAY.resolve(dark);
            canvas.draw_line([cx - 2.8, cy - 2.8], [cx + 2.8, cy + 2.8], c, 1.6, false);
            canvas.draw_line([cx + 2.8, cy - 2.8], [cx - 2.8, cy + 2.8], c, 1.6, false);
        }
    }
}

pub fn paint_section_header(canvas: &Canvas, x: f32, y: f32, w: f32, title: &str, dark: bool) {
    canvas.draw_text(
        title,
        x,
        y,
        w,
        16.0,
        TypeStyle::Caption,
        palette::INK3.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
}
