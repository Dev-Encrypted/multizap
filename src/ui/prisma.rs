//! Prisma's artwork: a card of smoked glass behind the welcome shown while no
//! chat is open. Pale light comes in from the left, passes behind the logo
//! and leaves it parted into fine rays of blue, cyan, lavender, pink and
//! peach, as through a prism; the same five colours make a short band under
//! the words. Only a palette painting exactly Prisma's colours draws it
//! ([`crate::theme::Signature::Prisma`]); every other palette keeps the plain
//! welcome. It is static geometry, a couple of thousand coloured vertices
//! made with the frame: no texture, file, timer or repaint of its own.

use egui::{Color32, Mesh, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, pos2, vec2};

use crate::theme::Palette;

/// The rays' colours, in the order a prism parts light. Pale, so they read
/// as light on glass rather than as colours of their own.
const SPECTRUM: [Color32; 5] = [
    Color32::from_rgb(0x7c, 0x8c, 0xff),
    Color32::from_rgb(0x82, 0xdc, 0xf0),
    Color32::from_rgb(0xb8, 0xa8, 0xff),
    Color32::from_rgb(0xf4, 0xa8, 0xd4),
    Color32::from_rgb(0xff, 0xb6, 0x8e),
];

/// The card's widest width and its height, in points.
const CARD_WIDTH: f32 = 560.0;
const CARD_HEIGHT: f32 = 236.0;
/// The least room the card leaves beside it in a narrow pane.
const CARD_MARGIN: f32 = 24.0;
/// How round the card is.
const CARD_RADIUS: f32 = 24.0;
/// How much of the card's colour the glass takes from the palette's surface.
const GLASS: f32 = 0.55;

/// The rays keep to the card's upper part, where the logo stands; the words
/// below it sit on clear glass. A share of the card's height.
const RAYS_END: f32 = 0.5;
/// Where the rays end at the card's right edge, as shares of its height:
/// one for each colour of the spectrum, fanning out from the logo.
const FAN: [f32; 5] = [0.05, 0.15, 0.25, 0.35, 0.44];
/// Where the pale light comes in at the card's left edge.
const BEAM: [f32; 2] = [0.24, 0.38];
/// The light coming in: a pale white with a breath of lavender.
const BEAM_COLOR: Color32 = Color32::from_rgb(0xec, 0xea, 0xf6);
/// How far from the card's sides the rays start and end, in points.
const RAY_INSET: f32 = 6.0;
/// How much of a ray's colour its soft body lays on the glass at its
/// strongest, for the light coming in and for the colours going out.
const BEAM_BODY: f32 = 0.12;
const FAN_BODY: f32 = 0.24;
/// The fine bright line along each ray.
const BEAM_CORE: f32 = 0.4;
const FAN_CORE: f32 = 0.65;
/// A ray's core line, half its width in points.
const CORE_HALF_WIDTH: f32 = 0.75;
/// A ray's body, half its width at the logo and at the card's edge: the
/// light coming in is a narrow beam, the colours widen as they part.
const BEAM_HALF_WIDTH: f32 = 5.0;
const FAN_HALF_WIDTH: (f32, f32) = (1.5, 11.0);
/// Steps along each ray: smooth at any zoom.
const STEPS: usize = 40;

/// The spectrum band's bars: their size and the gap between them.
const BAR: Vec2 = vec2(22.0, 4.0);
const BAR_GAP: f32 = 6.0;
/// How far above the card's bottom edge the band sits.
const BAND_LIFT: f32 = 22.0;

/// The card for a welcome whose block of logo and words is centred on
/// `center`, within `area`.
pub fn card(area: Rect, center: Pos2) -> Rect {
    let width = (area.width() - 2.0 * CARD_MARGIN).clamp(0.0, CARD_WIDTH);
    Rect::from_center_size(center, vec2(width, CARD_HEIGHT))
}

/// Paints the glass card and its rays, under the welcome: pale light comes in
/// from the left to `logo`, the logo's centre, and leaves it to the right
/// parted into the spectrum. The logo drawn over them hides where they meet.
pub fn paint_glass(painter: &Painter, palette: &Palette, card: Rect, logo: Pos2) {
    painter.rect_filled(card, CARD_RADIUS, palette.surface.gamma_multiply(GLASS));
    painter.rect_stroke(
        card,
        CARD_RADIUS,
        Stroke::new(1.0, palette.outline),
        StrokeKind::Inside,
    );
    painter.add(egui::Shape::mesh(sheen(card)));
    // Kept to the glass, above the words (they already are; the clip holds
    // it should a ray change).
    let above_words = Rect::from_min_max(
        card.min,
        pos2(card.right(), card.top() + RAYS_END * card.height()),
    );
    painter
        .with_clip_rect(above_words.shrink(1.0))
        .add(egui::Shape::mesh(rays(card, logo)));
}

/// Paints the spectrum's band of short bars near the card's foot.
pub fn paint_band(painter: &Painter, card: Rect) {
    let count = SPECTRUM.len() as f32;
    let width = count * BAR.x + (count - 1.0) * BAR_GAP;
    let mut left = card.center().x - width / 2.0;
    let y = card.bottom() - BAND_LIFT;
    for color in SPECTRUM {
        let bar = Rect::from_min_size(pos2(left, y - BAR.y / 2.0), BAR);
        painter.rect_filled(bar, BAR.y / 2.0, color.gamma_multiply(0.85));
        left += BAR.x + BAR_GAP;
    }
}

/// A ray: a cubic curve in points, from where it starts to where it ends.
type Curve = [Pos2; 4];

/// A point on `curve` at `t`, and the unit normal there.
fn along(curve: &Curve, t: f32) -> (Pos2, Vec2) {
    let [p0, p1, p2, p3] = curve.map(Pos2::to_vec2);
    let u = 1.0 - t;
    let point =
        p0 * (u * u * u) + p1 * (3.0 * u * u * t) + p2 * (3.0 * u * t * t) + p3 * (t * t * t);
    let tangent = (p1 - p0) * (3.0 * u * u) + (p2 - p1) * (6.0 * u * t) + (p3 - p2) * (3.0 * t * t);
    let normal = vec2(-tangent.y, tangent.x).normalized();
    (point.to_pos2(), normal)
}

/// 0 at or below `low`, 1 at or above `high`, easing between.
fn smoothstep(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Adds a strip along `curve` to `mesh`: across it, offsets in shares of the
/// half width with the share of the colour each carries.
fn strip(
    mesh: &mut Mesh,
    curve: &Curve,
    profile: &[(f32, f32)],
    half_width: impl Fn(f32) -> f32,
    color: impl Fn(f32) -> Color32,
) {
    let first = mesh.vertices.len() as u32;
    let across = profile.len() as u32;
    for step in 0..=STEPS {
        let t = step as f32 / STEPS as f32;
        let (point, normal) = along(curve, t);
        let half = half_width(t);
        let color = color(t);
        for &(offset, share) in profile {
            mesh.colored_vertex(point + normal * offset * half, color.gamma_multiply(share));
        }
    }
    for step in 0..STEPS as u32 {
        for side in 0..across - 1 {
            let a = first + step * across + side;
            let b = a + across;
            mesh.add_triangle(a, a + 1, b);
            mesh.add_triangle(a + 1, b + 1, b);
        }
    }
}

/// A ray's soft body and its fine core, fading to nothing as `strength`
/// does: the body glows and the core is the light's sharp edge.
fn ray(
    mesh: &mut Mesh,
    curve: &Curve,
    color: Color32,
    (body, core): (f32, f32),
    half_width: impl Fn(f32) -> f32,
    strength: impl Fn(f32) -> f32,
) {
    const BODY: [(f32, f32); 5] = [
        (-1.0, 0.0),
        (-0.45, 0.45),
        (0.0, 1.0),
        (0.45, 0.45),
        (1.0, 0.0),
    ];
    const CORE: [(f32, f32); 3] = [(-1.0, 0.0), (0.0, 1.0), (1.0, 0.0)];
    strip(mesh, curve, &BODY, &half_width, |t| {
        color.gamma_multiply(body * strength(t))
    });
    let bright = crate::theme::blend(color, Color32::WHITE, 0.3);
    strip(
        mesh,
        curve,
        &CORE,
        |_| CORE_HALF_WIDTH,
        |t| bright.gamma_multiply(core * strength(t)),
    );
}

/// The light coming in and the colours going out, as one mesh. Every ray
/// fades to nothing before the card's edge, so none reaches its round
/// corners.
fn rays(card: Rect, logo: Pos2) -> Mesh {
    let mut mesh = Mesh::default();
    let width = card.width();
    let at = |share: f32| card.top() + share * card.height();
    for start in BEAM {
        let from = pos2(card.left() + RAY_INSET, at(start));
        let curve = [
            from,
            from + vec2(0.22 * width, 0.0),
            logo - vec2(0.2 * width, (logo.y - from.y) * -0.15),
            logo,
        ];
        ray(
            &mut mesh,
            &curve,
            BEAM_COLOR,
            (BEAM_BODY, BEAM_CORE),
            |_| BEAM_HALF_WIDTH,
            |t| smoothstep(0.0, 0.55, t),
        );
    }
    for (end, color) in FAN.into_iter().zip(SPECTRUM) {
        let to = pos2(card.right() - RAY_INSET, at(end));
        let curve = [
            logo,
            logo + vec2(0.12 * width, 0.0),
            pos2(logo.x + 0.3 * width, to.y),
            to,
        ];
        ray(
            &mut mesh,
            &curve,
            color,
            (FAN_BODY, FAN_CORE),
            |t| egui::lerp(FAN_HALF_WIDTH.0..=FAN_HALF_WIDTH.1, t),
            |t| 1.0 - smoothstep(0.4, 1.0, t),
        );
    }
    mesh
}

/// The light along the card's top edge, between its round corners.
fn sheen(card: Rect) -> Mesh {
    let mut mesh = Mesh::default();
    let y = card.top() + 1.0;
    let left = card.left() + CARD_RADIUS;
    let right = card.right() - CARD_RADIUS;
    let light = Color32::from_white_alpha(40);
    let steps = 8;
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        let x = left + (right - left) * t;
        let color = light.gamma_multiply((std::f32::consts::PI * t).sin().max(0.0));
        mesh.colored_vertex(pos2(x, y - 0.5), color);
        mesh.colored_vertex(pos2(x, y + 0.5), color);
    }
    for step in 0..steps {
        let a = step * 2;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Signature, contrast};

    fn prisma() -> Palette {
        crate::theme::presets()
            .find(|theme| theme.filename == crate::theme::PRISMA)
            .expect("Prisma ships")
            .palette
            .with_signature()
    }

    /// The welcome's words sit on the glass, which keeps them as readable as
    /// the conversation's own background does.
    #[test]
    fn the_glass_keeps_every_word_of_the_welcome_readable() {
        let palette = prisma();
        assert_eq!(palette.signature, Signature::Prisma);
        let glass = crate::theme::blend(palette.chat, palette.surface, GLASS);
        for (name, ink) in [
            ("text", palette.text),
            ("secondary", palette.secondary),
            ("dim", palette.dim),
        ] {
            let ratio = contrast(ink, glass);
            assert!(ratio >= 4.5, "{name} on the glass: {ratio:.2}");
        }
    }

    #[test]
    fn the_rays_stay_above_the_words_and_inside_the_card() {
        for area in [
            Rect::from_min_size(Pos2::ZERO, vec2(930.0, 760.0)),
            Rect::from_min_size(pos2(352.0, 40.0), vec2(330.0, 760.0)),
        ] {
            let center = area.center();
            let card = card(area, center);
            assert!(card.width() <= CARD_WIDTH && card.width() > 0.0);
            // As the welcome places the logo: 44 points above the card's
            // middle.
            let logo = center - vec2(0.0, 44.0);
            let mesh = rays(card, logo);
            assert!(mesh.is_valid());
            // A couple of thousand vertices: cheap to make with the frame.
            assert!(mesh.vertices.len() < 2_500, "{}", mesh.vertices.len());
            let words = card.top() + RAYS_END * card.height();
            for vertex in mesh.vertices.iter().filter(|vertex| vertex.color.a() > 0) {
                assert!(vertex.pos.y < words, "{:?} reaches the words", vertex.pos);
                assert!(
                    card.shrink(RAY_INSET / 2.0).contains(vertex.pos),
                    "{:?} leaves the card",
                    vertex.pos
                );
            }
        }
    }

    /// The rays are pale light on glass, never neon.
    #[test]
    fn the_spectrum_is_pale() {
        for color in SPECTRUM.into_iter().chain([BEAM_COLOR]) {
            let [r, g, b, _] = color.to_array();
            let (high, low) = (r.max(g).max(b), r.min(g).min(b));
            assert!(high >= 0xd0 && low >= 0x70, "{color:?}");
        }
    }
}
