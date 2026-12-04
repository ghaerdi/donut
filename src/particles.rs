//! A donut made of particles.
//!
//! The ASCII donut is a torus sampled densely enough that the sampled points
//! read as a surface. This is the same idea in colour: ~24k points are
//! distributed over the torus surface, lit per point, and drawn as tiny opaque
//! dots. The torus itself is rasterised into the depth buffer only, so points on
//! the far side are hidden without any solid surface being painted.
//!
//! Everything here is an analytic function of scene time. Nothing integrates
//! state, so `--t 12.5` is the same frame on every machine.

use crate::math::{Camera, Mat3, Vec3, TAU};
use crate::palette::{gradient, Color, CYAN, DUST_STOPS, HOT_PINK, ORANGE, TORUS_STOPS, WHITE};
use crate::raster::{smoothstep01, Framebuffer};
use crate::rng::Rng;
use crate::torus::{Pose, Torus, TORUS_RADIUS, TUBE_RADIUS};
use rayon::prelude::*;

const SURFACE_COUNT: usize = 28_000;
const DUST_COUNT: usize = 380;
const SPARK_COUNT: usize = 180;

struct SurfaceParticle {
    u: f32,
    v: f32,
    offset: f32,
    drift_u: f32,
    drift_v: f32,
    wobble: f32,
    phase: f32,
    twinkle: f32,
    size: f32,
    hue: f32,
    hero: bool,
}

struct Dust {
    angle: f32,
    radius: f32,
    height: f32,
    speed: f32,
    wobble: f32,
    phase: f32,
    size: f32,
    intensity: f32,
    hue: f32,
    trail: f32,
    hero: bool,
}

struct Spark {
    u: f32,
    v: f32,
    period: f32,
    phase: f32,
    speed: f32,
    size: f32,
    hue: f32,
    fall: bool,
}

struct DrawParticle {
    x: f32,
    y: f32,
    depth: f32,
    color: Color,
    alpha: f32,
    size: f32,
    hero: bool,
    glow: f32,
}

pub struct Particles {
    surface: Vec<SurfaceParticle>,
    dust: Vec<Dust>,
    sparks: Vec<Spark>,
}

impl Particles {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng::new(seed);

        let mut surface = Vec::with_capacity(SURFACE_COUNT);
        // The tube's outer equator has more area than its inner equator, so a
        // uniform (u, v) sample is denser on the inside. Rejecting by the local
        // circumference produces an even shell instead.
        while surface.len() < SURFACE_COUNT {
            let u = rng.range(0.0, TAU);
            let v = rng.range(0.0, TAU);
            let weight = (TORUS_RADIUS + TUBE_RADIUS * v.cos()) / (TORUS_RADIUS + TUBE_RADIUS);
            if rng.f32() > weight {
                continue;
            }
            let roll = rng.f32();
            // Keep the shell tight: large offsets blur the silhouette and,
            // with a thin tube, fill the hole the eye needs to see.
            let offset = if roll < 0.90 {
                rng.range(0.002, 0.030)
            } else if roll < 0.99 {
                rng.range(0.030, 0.070)
            } else {
                rng.range(0.070, 0.120)
            };
            surface.push(SurfaceParticle {
                u,
                v,
                offset,
                drift_u: rng.range(-0.035, 0.035),
                drift_v: rng.range(-0.025, 0.025),
                wobble: rng.range(0.0, 0.06),
                phase: rng.range(0.0, TAU),
                twinkle: rng.range(0.6, 4.2),
                size: rng.range(0.62, 1.55),
                hue: rng.range(0.0, 0.36),
                hero: rng.f32() < 0.045,
            });
        }

        let mut dust = Vec::with_capacity(DUST_COUNT);
        for _ in 0..DUST_COUNT {
            let through_hole = rng.f32() < 0.045;
            let radius = if through_hole {
                rng.range(0.20, 0.68)
            } else {
                1.22 + 1.15 * rng.f32().powf(1.4)
            };
            dust.push(Dust {
                angle: rng.range(0.0, TAU),
                radius,
                height: if through_hole {
                    rng.range(-0.18, 0.18)
                } else {
                    rng.range(-0.62, 0.82)
                },
                speed: rng.range(0.12, 0.62) * if rng.f32() < 0.5 { -1.0 } else { 1.0 },
                wobble: rng.range(0.03, 0.16),
                phase: rng.range(0.0, TAU),
                size: rng.range(0.8, 2.8),
                intensity: rng.range(0.35, 1.0),
                hue: rng.f32(),
                trail: rng.range(0.04, 0.12),
                hero: rng.f32() < 0.07,
            });
        }

        let mut sparks = Vec::with_capacity(SPARK_COUNT);
        for _ in 0..SPARK_COUNT {
            sparks.push(Spark {
                u: rng.range(0.0, TAU),
                v: rng.range(0.0, TAU),
                period: rng.range(1.1, 2.8),
                phase: rng.f32(),
                speed: rng.range(0.35, 1.15),
                size: rng.range(0.7, 2.0),
                hue: rng.f32(),
                fall: rng.f32() < 0.45,
            });
        }

        Self {
            surface,
            dust,
            sparks,
        }
    }

    pub const fn count() -> usize {
        SURFACE_COUNT + DUST_COUNT + SPARK_COUNT
    }

    pub fn draw(
        &self,
        fb: &mut Framebuffer,
        cam: &Camera,
        pose: &Pose,
        t: f32,
        view_rotation: Option<Mat3>,
    ) -> usize {
        let mut drawn = self.draw_surface(fb, cam, pose, t);
        drawn += self.draw_dust(fb, cam, t);
        drawn += self.draw_sparks(fb, cam, t, view_rotation);
        drawn
    }

    fn draw_surface(&self, fb: &mut Framebuffer, cam: &Camera, pose: &Pose, t: f32) -> usize {
        // The classic donut's single light, plus the blue rim that makes the
        // neon palette read as light rather than paint.
        let key = Vec3::new(-0.55, 0.72, 0.44).normalize();
        let rim = Vec3::new(0.68, 0.05, -0.73).normalize();
        let fill = Vec3::new(0.0, -0.82, 0.57).normalize();

        // Surface point, normal, projection, palette and lighting are all
        // independent per particle; only the framebuffer write is shared. On a
        // 24k field that split turns ~10 ms of serial math into a few
        // milliseconds on the six-worker pool, while the dot splats stay in a
        // deterministic order.
        let points: Vec<DrawParticle> = self
            .surface
            .par_iter()
            .filter_map(|p| {
                let u = p.u + p.drift_u * t;
                let v = p.v + p.drift_v * t + p.wobble * (t * 0.7 + p.phase).sin();
                let (object, normal) = Torus::surface(u, v, TUBE_RADIUS + p.offset);
                let world = pose.world(object);
                let (x, y, depth) = cam.project(world)?;
                let normal = pose.direction(normal);
                let key_light = normal.dot(key).max(0.0);
                let rim_light = normal.dot(rim).max(0.0);
                let fill_light = normal.dot(fill).max(0.0);
                let view = (cam.pos - world).normalize();
                let facing = (1.0 - normal.dot(view).abs()).clamp(0.0, 1.0);
                let edge = facing * facing;

                // Hue travels around the major circle and the tube, so the
                // bands themselves spin with the donut.
                let hue = (p.hue + u / TAU * 0.68 + v / TAU * 0.22 + 0.04).rem_euclid(1.0);
                let base = gradient(TORUS_STOPS, hue);
                let lit = 0.16 + 0.84 * key_light;
                let mut color = base.scale(0.34 + 0.66 * lit);
                color = color.lerp(WHITE, 0.18 * key_light * key_light);
                color = color.lerp(HOT_PINK, 0.30 * rim_light);
                color = color.lerp(CYAN, 0.28 * rim_light + 0.16 * edge);
                color = color.lerp(ORANGE, 0.22 * fill_light);
                color = color.lerp(WHITE, 0.10 * edge);

                let twinkle = 0.72 + 0.28 * (t * p.twinkle + p.phase).sin();
                Some(DrawParticle {
                    x,
                    y,
                    depth: depth - 0.018,
                    color,
                    alpha: ((0.50 + 0.50 * lit) * twinkle).clamp(0.12, 1.0),
                    size: p.size * (0.82 + 0.46 * key_light),
                    hero: p.hero,
                    glow: 0.055 * lit * twinkle,
                })
            })
            .collect();

        for p in &points {
            fb.blend_disc(p.x, p.y, p.size, p.color, p.alpha, Some(p.depth));
            if p.hero {
                fb.add_disc(p.x, p.y, p.size * 3.4, p.color, p.glow, Some(p.depth));
            }
        }
        points.len()
    }

    fn draw_dust(&self, fb: &mut Framebuffer, cam: &Camera, t: f32) -> usize {
        let mut drawn = 0;
        for d in &self.dust {
            let angle = d.angle + d.speed * t;
            let y = d.height + d.wobble * (t * 0.8 + d.phase).sin();
            let current = Vec3::new(d.radius * angle.cos(), y, d.radius * angle.sin());
            let Some((x, cy, depth)) = cam.project(current) else {
                continue;
            };
            let previous_angle = angle - d.speed * d.trail;
            let previous_y = d.height + d.wobble * ((t - d.trail) * 0.8 + d.phase).sin();
            let previous = Vec3::new(
                d.radius * previous_angle.cos(),
                previous_y,
                d.radius * previous_angle.sin(),
            );
            let color = gradient(DUST_STOPS, d.hue + t * 0.012);
            if let Some((px, py, _)) = cam.project(previous) {
                fb.add_trail(
                    (px, py),
                    (x, cy),
                    d.size * 0.45,
                    d.size,
                    color,
                    d.intensity * 0.75,
                    Some(depth),
                );
            }
            if d.hero {
                fb.add_disc(x, cy, d.size * 5.0, color, d.intensity * 0.11, Some(depth));
            }
            fb.add_disc(x, cy, d.size, color, d.intensity, Some(depth));
            drawn += 1;
        }
        drawn
    }

    fn draw_sparks(
        &self,
        fb: &mut Framebuffer,
        cam: &Camera,
        t: f32,
        view_rotation: Option<Mat3>,
    ) -> usize {
        let mut drawn = 0;
        for s in &self.sparks {
            let cycle = ((t / s.period) + s.phase).fract();
            let birth = t - cycle * s.period;
            let mut birth_pose = Torus::pose(birth);
            if let Some(rotation) = view_rotation {
                birth_pose.rotation = rotation.mul_mat3(birth_pose.rotation);
            }
            let (start, normal) = Torus::surface(s.u, s.v, TUBE_RADIUS + 0.015);
            let start = birth_pose.world(start);
            let tangent = birth_pose.direction(Vec3::new(-start.z, 0.0, start.x).normalize());
            let direction = if s.fall {
                (birth_pose.direction(normal) * 0.25 + tangent * 0.70 + Vec3::new(0.0, -0.90, 0.0))
                    .normalize()
            } else {
                (birth_pose.direction(normal) * 0.85 + tangent * 0.55 + Vec3::new(0.0, 0.35, 0.0))
                    .normalize()
            };
            let gravity = if s.fall { -0.38 } else { -0.24 };
            let point = |age: f32| {
                start + direction * (age * s.speed) + Vec3::new(0.0, gravity * age * age, 0.0)
            };
            let head = point(cycle);
            let Some((x, y, depth)) = cam.project(head) else {
                continue;
            };
            let fade = smoothstep01(cycle / 0.06) * (1.0 - cycle).powf(1.4);
            if fade <= 0.01 {
                continue;
            }
            let color = if s.fall {
                gradient(DUST_STOPS, 0.62 + s.hue * 0.30 + cycle * 0.25).lerp(WHITE, 0.30)
            } else {
                gradient(DUST_STOPS, s.hue + cycle * 0.55).lerp(WHITE, 0.45)
            };
            let tail_age = (cycle - if s.fall { 0.085 } else { 0.06 }).max(0.0);
            let tail = point(tail_age);
            if let Some((tx, ty, _)) = cam.project(tail) {
                fb.add_trail(
                    (tx, ty),
                    (x, y),
                    s.size * 0.35,
                    s.size * 1.2,
                    color,
                    fade * 0.55,
                    Some(depth),
                );
            }
            fb.add_disc(x, y, s.size * 1.4, color, fade, Some(depth));
            fb.add_disc(x, y, s.size * 3.2, color, fade * 0.14, Some(depth));
            drawn += 1;
        }
        drawn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_is_deterministic() {
        let a = Particles::new(42);
        let b = Particles::new(42);
        assert_eq!(a.surface.len(), b.surface.len());
        assert_eq!(a.dust.len(), b.dust.len());
        assert_eq!(a.sparks.len(), b.sparks.len());
        assert_eq!(a.surface[0].u, b.surface[0].u);
        assert_eq!(a.dust[7].radius, b.dust[7].radius);
        assert_eq!(a.sparks[3].period, b.sparks[3].period);
    }

    #[test]
    fn surface_is_dense_enough_to_read_as_a_torus() {
        let p = Particles::new(7);
        assert_eq!(p.surface.len(), SURFACE_COUNT);
        assert!(p.surface.iter().all(|s| s.offset >= 0.0 && s.size > 0.0));
    }

    #[test]
    fn particle_parameters_are_finite_and_positive() {
        let p = Particles::new(7);
        assert!(p.dust.iter().all(|d| d.radius > 0.0 && d.size > 0.0));
        assert!(p.sparks.iter().all(|s| s.period > 0.0 && s.speed > 0.0));
    }
}
