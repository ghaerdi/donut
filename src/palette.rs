//! The colour language of the piece: a two-colour neon core (hot pink and
//! cyan), a sunset ramp, and a dark navy that everything sits on.
//!
//! Colours are stored as linear-ish sRGB components in `0..=1`. The framebuffer
//! is 8-bit sRGB and the painter is deliberately not gamma-correct: mixing in
//! sRGB is what makes neon tints stay saturated instead of turning grey.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Color {
    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    pub const fn hex(rgb: u32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
            g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
            b: (rgb & 0xFF) as f32 / 255.0,
        }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self::new(
            self.r + (other.r - self.r) * t,
            self.g + (other.g - self.g) * t,
            self.b + (other.b - self.b) * t,
        )
    }

    pub fn scale(self, s: f32) -> Self {
        Self::new(self.r * s, self.g * s, self.b * s)
    }

    pub fn to_bgra(self) -> [u8; 4] {
        [
            (self.b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (self.g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (self.r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            255,
        ]
    }
}

pub const NIGHT: Color = Color::hex(0x07021A);
pub const DEEP_INDIGO: Color = Color::hex(0x150634);
pub const INDIGO: Color = Color::hex(0x2A0B4C);
pub const PURPLE: Color = Color::hex(0x5A1A82);
pub const MAGENTA: Color = Color::hex(0xB01E8C);
pub const HOT_PINK: Color = Color::hex(0xFF2E97);
pub const CYAN: Color = Color::hex(0x1CE7FF);
pub const WHITE: Color = Color::hex(0xFFF6FF);
pub const ORANGE: Color = Color::hex(0xFF7A3D);
pub const CORAL: Color = Color::hex(0xFF4D6D);

pub const SUN_STOPS: &[Color] = &[
    Color::hex(0xFFF3A0),
    Color::hex(0xFFD166),
    Color::hex(0xFF8A3D),
    Color::hex(0xFF3F86),
    Color::hex(0xB01E8C),
];

pub const TORUS_STOPS: &[Color] = &[
    CYAN,
    Color::hex(0x8D4DFF),
    HOT_PINK,
    ORANGE,
    Color::hex(0x8D4DFF),
    CYAN,
];

/// Cyclic gradient sampler. `t` wraps around 1.0.
pub fn gradient(stops: &[Color], t: f32) -> Color {
    if stops.is_empty() {
        return Color::new(0.0, 0.0, 0.0);
    }
    if stops.len() == 1 {
        return stops[0];
    }
    let t = t.rem_euclid(1.0);
    let scaled = t * (stops.len() - 1) as f32;
    let index = scaled.floor() as usize;
    let frac = scaled - index as f32;
    if index >= stops.len() - 1 {
        return stops[stops.len() - 1];
    }
    stops[index].lerp(stops[index + 1], frac)
}

/// A hue-ish ramp used for the particles: cyan, violet, pink, orange, back to
/// cyan. Kept separate from [`TORUS_STOPS`] so the torus and its dust can be
/// tuned independently.
pub const DUST_STOPS: &[Color] = &[
    Color::hex(0x8BFFFF),
    Color::hex(0x2FB8FF),
    Color::hex(0x9C5CFF),
    Color::hex(0xFF6CCB),
    Color::hex(0xFFB36B),
];

pub fn sun_color(v: f32) -> Color {
    gradient(SUN_STOPS, v.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_hits_both_ends() {
        assert_eq!(gradient(TORUS_STOPS, 0.0), TORUS_STOPS[0]);
        assert_eq!(
            gradient(TORUS_STOPS, 1.0),
            TORUS_STOPS[TORUS_STOPS.len() - 1]
        );
    }

    #[test]
    fn gradient_wraps_negative_time() {
        assert_eq!(gradient(TORUS_STOPS, -0.25), gradient(TORUS_STOPS, 0.75));
    }

    #[test]
    fn bgra_conversion_puts_blue_first() {
        assert_eq!(Color::hex(0x112233).to_bgra(), [0x33, 0x22, 0x11, 0xFF]);
    }
}
