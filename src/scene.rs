//! Scene composition: a Vice City sunset behind a spinning neon torus.
//!
//! Draw order is back to front:
//!
//!     sky → stars → sun → ground → grid → aura → depth → particles → bloom
//!
//! The torus is rasterised into the depth buffer only; the donut's colour is
//! entirely the 28k surface particles (plus the orbiting dust and sparks). The
//! depth pass hides the far half of the tube, and the depth-masked region is
//! darkened to the ASCII donut's black terminal before the particles land on
//! it. The hole has no depth, so the grid and sunset stay visible through it.

use std::sync::Arc;

use rayon::prelude::*;

use gpui::{Bounds, Corners, Pixels, RenderImage, Window};
use image::{Frame, RgbaImage};

use crate::math::{Camera, Mat3, Vec3};
use crate::palette::{
    gradient, Color, CORAL, CYAN, DEEP_INDIGO, HOT_PINK, INDIGO, MAGENTA, NIGHT, ORANGE, PURPLE,
    WHITE,
};
use crate::particles::Particles;
use crate::raster::Framebuffer;
use crate::rng::Rng;
use crate::torus::{Torus, TORUS_RADIUS, TUBE_RADIUS};

/// The internal buffer is allowed to grow to this many pixels. Above it the
/// scene renders below device resolution and the blit upscales; a 4K panel then
/// costs the same CPU as a 1280x800 one, which is the difference between an
/// interactive neon donut and a slideshow.
const PIXEL_BUDGET: usize = 700_000;

const WINDOW_W: f32 = 1280.0;
const WINDOW_H: f32 = 800.0;

struct Star {
    x: f32,
    y: f32,
    size: f32,
    phase: f32,
    speed: f32,
    hue: f32,
}

/// User-controlled view offsets, applied on top of the automatic spin.
#[derive(Clone, Copy, Debug, Default)]
pub struct ViewControl {
    /// Rotation around the world Y axis, in radians.
    pub yaw: f32,
    /// Rotation around the world X axis, in radians.
    pub pitch: f32,
}

pub struct FrameStats {
    pub buffer_w: usize,
    pub buffer_h: usize,
    pub particles: usize,
    /// CPU time to compose sky, geometry, dust, bloom and post, in ms.
    pub compose_ms: f32,
    /// CPU time to hand the finished buffer to GPUI, in ms. The present that
    /// follows this callback is not included.
    pub blit_ms: f32,
    /// Per-phase CPU times, in ms, in draw order. Used by `VICE_PROFILE=1`.
    pub phases: [f32; 5],
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub window_scale: f32,
    pub render_scale: f32,
}

pub struct Scene {
    torus: Torus,
    particles: Particles,
    fb: Framebuffer,
    blit: Option<Arc<RenderImage>>,
    stars: Vec<Star>,
}

impl Scene {
    pub fn new() -> Self {
        let mut rng = Rng::new(0x5EED_1986);
        let mut stars = Vec::with_capacity(260);
        for _ in 0..260 {
            stars.push(Star {
                x: rng.f32(),
                y: rng.f32().powf(1.4) * 0.92,
                size: rng.range(0.55, 1.8),
                phase: rng.range(0.0, std::f32::consts::TAU),
                speed: rng.range(0.4, 2.2),
                hue: rng.f32(),
            });
        }
        Self {
            torus: Torus::new(),
            particles: Particles::new(0xD0_17_1986),
            fb: Framebuffer::new(64, 64),
            blit: None,
            stars,
        }
    }

    pub fn window_size() -> (f32, f32) {
        (WINDOW_W, WINDOW_H)
    }

    pub const fn particle_total() -> usize {
        Particles::count()
    }

    /// Internal pixels per device pixel. An explicit `VICE_RENDER_SCALE` wins;
    /// otherwise the pixel budget decides, so the same binary stays smooth on a
    /// 1280x800 window and a 4K panel.
    fn render_scale(device_w: f32, device_h: f32) -> f32 {
        if let Ok(raw) = std::env::var("VICE_RENDER_SCALE") {
            if let Ok(value) = raw.trim().parse::<f32>() {
                if value.is_finite() {
                    return value.clamp(0.25, 2.0);
                }
            }
            panic!("VICE_RENDER_SCALE={raw:?} is not a number");
        }
        let pixels = (device_w * device_h).max(1.0) as f32;
        (PIXEL_BUDGET as f32 / pixels).sqrt().clamp(0.28, 1.0)
    }

    pub fn draw(
        &mut self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        t: f32,
        view: ViewControl,
    ) -> FrameStats {
        let logical_w = bounds.size.width.as_f32().max(1.0);
        let logical_h = bounds.size.height.as_f32().max(1.0);
        let window_scale = window.scale_factor().max(0.0001);
        let device_w = logical_w * window_scale;
        let device_h = logical_h * window_scale;
        let render_scale = Self::render_scale(device_w, device_h);
        let buffer_w = ((device_w * render_scale).round() as usize).max(32);
        let buffer_h = ((device_h * render_scale).round() as usize).max(32);

        self.fb.ensure_size(buffer_w, buffer_h);
        let compose_start = std::time::Instant::now();
        self.fb.begin_frame(NIGHT);

        let width = buffer_w as f32;
        let height = buffer_h as f32;

        // The look-at point is below the donut, which puts the donut in the
        // upper half of the frame while the camera itself only looks a hair
        // downward. That is what leaves room for the sun and the floor without
        // tilting the whole composition.
        let target = Vec3::new(0.0, -0.35, 0.0);
        let yaw = 0.12 * (t * 0.13).sin() + 0.015;
        let pitch = 0.015 + 0.008 * (t * 0.09).sin();
        let distance = 5.7;
        let pos = target
            + Vec3::new(
                yaw.sin() * pitch.cos(),
                pitch.sin(),
                yaw.cos() * pitch.cos(),
            ) * distance;
        let cam = Camera::look_at(pos, target, Vec3::new(0.0, 1.0, 0.0), 46.0, width, height);

        let horizon = cam.horizon_y().clamp(height * 0.32, height * 0.68);
        // The sun is a small setting accent to the right, not a backdrop for
        // the donut. A disc behind the torus filled its hole with white and
        // made a ring of particles read as a ball.
        let sun_x = width * 0.745 + width * 0.005 * (t * 0.07).sin();
        let sun_y = horizon - height * 0.020;
        let sun_r = height * 0.085;
        let vanish_x = width * 0.5 + width * 0.010 * (t * 0.05).sin();

        let mut mark = std::time::Instant::now();
        paint_sky(&mut self.fb, horizon);
        paint_stars(&mut self.fb, &self.stars, t, horizon);
        paint_sun(&mut self.fb, sun_x, sun_y, sun_r, t);
        paint_ground(&mut self.fb, horizon, sun_x, t);
        paint_grid(&mut self.fb, horizon, vanish_x, t);
        // Neon light spilling from the donut onto the floor: a broad, soft
        // pool rather than a hard shadow, because the torus is a light source.
        if let Some((cx, _cy, depth)) = cam.project(Torus::pose(t).center) {
            let radius = cam.focal * (TORUS_RADIUS + TUBE_RADIUS) / depth;
            let floor_h = (height - horizon).max(1.0);
            self.fb.add_ellipse(
                cx,
                horizon + floor_h * 0.24,
                radius * 0.85,
                floor_h * 0.12,
                HOT_PINK,
                0.085,
            );
            self.fb.add_ellipse(
                cx,
                horizon + floor_h * 0.20,
                radius * 0.42,
                floor_h * 0.06,
                CYAN,
                0.05,
            );
        }
        let bg_ms = mark.elapsed().as_secs_f32() * 1000.0;
        mark = std::time::Instant::now();

        let mut pose = Torus::pose(t);
        // A non-zero view offset is a world-space rotation of the whole donut;
        // aerosol, dust and sparks follow the same pose, so the interaction
        // does not shear the particle field away from its own depth pass.
        // With the default zero offset the pose is untouched, which is what
        // keeps the deterministic capture byte-identical.
        let view_rotation = if view.yaw.abs() > 1e-6 || view.pitch.abs() > 1e-6 {
            Some(Mat3::rotation_y(view.yaw).mul_mat3(Mat3::rotation_x(view.pitch)))
        } else {
            None
        };
        if let Some(rotation) = view_rotation {
            pose.rotation = rotation.mul_mat3(pose.rotation);
        }
        let center = cam.project(pose.center);
        if let Some((cx, cy, depth)) = center {
            let screen_radius = cam.focal * (TORUS_RADIUS + TUBE_RADIUS) / depth;
            // Only a suggestion of a halo: the particles themselves, plus
            // bloom, are the light source. A solid aura here would flatten the
            // particle cloud back into the sticker this is meant not to be.
            self.fb.add_ellipse(
                cx,
                cy,
                screen_radius * 1.38,
                screen_radius * 1.14,
                PURPLE,
                0.09,
            );
            self.fb.add_ellipse(
                cx,
                cy,
                screen_radius * 0.42,
                screen_radius * 0.34,
                HOT_PINK,
                0.04,
            );
        }

        let aura_ms = mark.elapsed().as_secs_f32() * 1000.0;
        mark = std::time::Instant::now();
        // Depth only: the donut's colour comes from the particle field.
        self.torus.fill_depth(&mut self.fb, &cam, &pose);
        // Give the particles the black terminal the ASCII donut had. The hole
        // has no depth, so the sunset still shows through it.
        self.fb.darken_depth(0.0, NIGHT);
        let depth_ms = mark.elapsed().as_secs_f32() * 1000.0;
        mark = std::time::Instant::now();
        let particles = self
            .particles
            .draw(&mut self.fb, &cam, &pose, t, view_rotation);
        let particles_ms = mark.elapsed().as_secs_f32() * 1000.0;
        mark = std::time::Instant::now();
        self.fb.finish();
        let bloom_ms = mark.elapsed().as_secs_f32() * 1000.0;
        let compose_ms = compose_start.elapsed().as_secs_f32() * 1000.0;

        let bytes = self.fb.take_pixels();
        let blit_start = std::time::Instant::now();
        self.blit(window, bounds, buffer_w, buffer_h, bytes);
        let blit_ms = blit_start.elapsed().as_secs_f32() * 1000.0;

        FrameStats {
            buffer_w,
            buffer_h,
            particles,
            compose_ms,
            blit_ms,
            phases: [bg_ms, aura_ms, depth_ms, particles_ms, bloom_ms],
            canvas_w: logical_w,
            canvas_h: logical_h,
            window_scale,
            render_scale,
        }
    }

    fn blit(
        &mut self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        width: usize,
        height: usize,
        bytes: Vec<u8>,
    ) {
        let Some(buffer) = RgbaImage::from_raw(width as u32, height as u32, bytes) else {
            eprintln!("[vice-donut] frame buffer size mismatch: {width}x{height}");
            return;
        };
        let image = Arc::new(RenderImage::new(vec![Frame::new(buffer)]));
        // Free the previous atlas tile before adding the new one; otherwise the
        // atlas grows by a full frame every 16 ms.
        if let Some(previous) = self.blit.take() {
            let _ = window.drop_image(previous);
        }
        if let Err(error) =
            window.paint_image(bounds, bounds, Corners::default(), image.clone(), 0, false)
        {
            eprintln!("[vice-donut] frame blit rejected: {error:#}");
            return;
        }
        self.blit = Some(image);
    }
}

fn paint_sky(fb: &mut Framebuffer, horizon: f32) {
    let h = fb.height as f32;
    let stops: &[Color] = &[
        NIGHT,
        Color::hex(0x0C0326),
        DEEP_INDIGO,
        INDIGO,
        Color::hex(0x3A0F5E),
        MAGENTA,
    ];
    let top = 0.0;
    let span = horizon.max(1.0);
    for y in 0..fb.height {
        if y as f32 >= horizon {
            break;
        }
        let v = ((y as f32 + 0.5 - top) / span).clamp(0.0, 1.0);
        // A curve that keeps the upper sky dark longer and compresses the warm
        // ramp into the last third above the horizon.
        let curved = v.powf(1.65);
        let color = gradient(stops, curved);
        let i = y * fb.width * 4;
        let [b, g, r, _] = color.to_bgra();
        for x in 0..fb.width {
            let j = i + x * 4;
            fb.pixels[j] = b;
            fb.pixels[j + 1] = g;
            fb.pixels[j + 2] = r;
            fb.pixels[j + 3] = 255;
        }
    }
    let _ = h;
}

fn paint_stars(fb: &mut Framebuffer, stars: &[Star], t: f32, horizon: f32) {
    for star in stars {
        let x = (star.x * fb.width as f32) as i32;
        let y = (star.y * horizon) as i32;
        let twinkle = 0.35 + 0.65 * (0.5 + 0.5 * (t * star.speed + star.phase).sin());
        let color = if star.hue < 0.55 {
            WHITE.lerp(CYAN, 0.35)
        } else if star.hue < 0.85 {
            WHITE
        } else {
            WHITE.lerp(HOT_PINK, 0.45)
        };
        fb.add_disc(
            x as f32 + 0.5,
            y as f32 + 0.5,
            star.size,
            color,
            0.16 + 0.42 * twinkle,
            None,
        );
        if star.size > 1.55 {
            fb.add_disc(
                x as f32 + 0.5,
                y as f32 + 0.5,
                star.size * 3.2,
                color,
                0.035 * twinkle,
                None,
            );
        }
    }
}

fn paint_sun(fb: &mut Framebuffer, cx: f32, cy: f32, radius: f32, t: f32) {
    // The halo is drawn before the disc, so the disc stays a solid shape and the
    // additive rings only touch the sky around it.
    fb.add_disc(cx, cy, radius * 1.68, Color::hex(0x8A1F9E), 0.065, None);
    fb.add_disc(cx, cy, radius * 1.32, HOT_PINK, 0.070, None);
    fb.add_disc(cx, cy, radius * 1.08, ORANGE, 0.090, None);

    let top = cy - radius;
    let bottom = cy + radius;
    let y0 = top.floor().max(0.0) as i32;
    let y1 = bottom.ceil().min(fb.height as f32 - 1.0) as i32;
    let width = fb.width as f32;
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        let dy = (py - cy) / radius;
        if dy.abs() >= 1.0 {
            continue;
        }
        let half = (1.0 - dy * dy).sqrt() * radius;
        let v = (py - top) / (2.0 * radius);
        // The classic synthwave cut: horizontal bars that widen toward the
        // bottom. Above the halfway line the sun is solid.
        let stripe = if v > 0.24 {
            let band = (v - 0.24) * 13.0;
            let frac = band.fract();
            let gap = 0.10 + 0.62 * ((v - 0.24) / 0.76);
            smoothstep(gap - 0.025, gap + 0.025, frac)
        } else {
            1.0
        };
        if stripe <= 0.002 {
            continue;
        }
        let color = sun_color(v);
        let x0 = ((cx - half).floor() as i32).max(0);
        let x1 = ((cx + half).ceil() as i32).min(fb.width as i32 - 1);
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let edge = (half - (px - cx).abs() + 0.5).clamp(0.0, 1.0);
            let alpha = edge * stripe;
            if alpha > 0.0 {
                fb.blend(x, y, color, alpha);
            }
        }
        let _ = width;
    }
    // A hot horizon kiss below the disc, before the ground clips it.
    let kiss = 1.5 + 0.5 * (t * 0.8).sin();
    fb.add_disc(
        cx,
        cy,
        radius * 1.02,
        Color::hex(0xFFD166),
        0.05 * kiss,
        None,
    );
}

fn paint_ground(fb: &mut Framebuffer, horizon: f32, sun_x: f32, t: f32) {
    let width = fb.width;
    let height = fb.height;
    let y0 = horizon.max(0.0) as usize;
    let floor_h = (height as f32 - horizon).max(1.0);
    let stops: &[Color] = &[
        Color::hex(0x3A0F45),
        Color::hex(0x1A0629),
        Color::hex(0x09020F),
    ];

    // Sun reflection: a warm column on the floor, strongest at the horizon.
    // Precomputing the horizontal term keeps the per-pixel cost to one multiply.
    let sigma_x = width as f32 * 0.28;
    let warm_x: Vec<f32> = (0..width)
        .map(|x| {
            let dx = (x as f32 + 0.5 - sun_x) / sigma_x;
            (-dx * dx).exp()
        })
        .collect();
    let sigma_y = floor_h * 0.30;

    // Each row is independent, and this pass is the hottest part of the
    // background (a full-screen gradient plus reflection). Six workers turn
    // ~4 ms of rows into well under one.
    let pixels = &mut fb.pixels;
    pixels
        .par_chunks_mut(width * 4)
        .enumerate()
        .for_each(|(y, row)| {
            if y < y0 {
                return;
            }
            let v = ((y as f32 - horizon) / floor_h).clamp(0.0, 1.0);
            let color = gradient(stops, v.powf(0.55));
            let [b, g, r, _] = color.to_bgra();
            for x in 0..width {
                let i = x * 4;
                row[i] = b;
                row[i + 1] = g;
                row[i + 2] = r;
                row[i + 3] = 255;
            }

            let dy = (y as f32 + 0.5 - horizon) / sigma_y;
            let warm_y = (-dy * dy).exp() * 0.14;
            if warm_y < 0.001 {
                return;
            }
            for (x, wx) in warm_x.iter().enumerate() {
                let amount = warm_y * wx;
                if amount < 0.001 {
                    continue;
                }
                let i = x * 4;
                let rr = (row[i + 2] as f32 / 255.0 + CORAL.r * amount).min(1.0);
                let gg = (row[i + 1] as f32 / 255.0 + CORAL.g * amount * 0.55).min(1.0);
                let bb = (row[i] as f32 / 255.0 + CORAL.b * amount * 0.75).min(1.0);
                row[i] = (bb * 255.0) as u8;
                row[i + 1] = (gg * 255.0) as u8;
                row[i + 2] = (rr * 255.0) as u8;
            }
        });
    let _ = t;
}

fn paint_grid(fb: &mut Framebuffer, horizon: f32, sun_x: f32, t: f32) {
    let w = fb.width as f32;
    let h = fb.height as f32;
    let floor_h = (h - horizon).max(1.0);
    if floor_h < 4.0 {
        return;
    }

    // Horizontal rules: equal world spacing, projected as `y = horizon + f/z`.
    // The scroll runs toward the viewer.
    let scroll = (t * 2.2).rem_euclid(1.15);
    for i in 0..22 {
        let z = 1.10 + i as f32 * 1.15 - scroll;
        if z < 0.75 {
            continue;
        }
        let y = horizon + floor_h * 1.05 / z;
        if y < horizon + 1.0 || y >= h - 1.0 {
            continue;
        }
        let near = (1.0 / z).clamp(0.0, 1.0);
        let alpha = 0.16 + 0.40 * near.powf(0.7);
        let color = HOT_PINK.lerp(Color::hex(0x8D4DFF), near * 0.35);
        for x in 0..fb.width {
            let i = y as usize * fb.width * 4 + x * 4;
            fb.pixels[i] = (fb.pixels[i] as f32 + color.b * alpha * 255.0).min(255.0) as u8;
            fb.pixels[i + 1] = (fb.pixels[i + 1] as f32 + color.g * alpha * 255.0).min(255.0) as u8;
            fb.pixels[i + 2] = (fb.pixels[i + 2] as f32 + color.r * alpha * 255.0).min(255.0) as u8;
        }
        // A second, dimmer row gives the line a little glow without a blur.
        let glow_y = (y + 1.0) as usize;
        if glow_y < fb.height {
            let glow_alpha = alpha * 0.35;
            let i = glow_y * fb.width * 4;
            for x in 0..fb.width {
                let j = i + x * 4;
                fb.pixels[j] =
                    (fb.pixels[j] as f32 + color.b * glow_alpha * 255.0).min(255.0) as u8;
                fb.pixels[j + 1] =
                    (fb.pixels[j + 1] as f32 + color.g * glow_alpha * 255.0).min(255.0) as u8;
                fb.pixels[j + 2] =
                    (fb.pixels[j + 2] as f32 + color.r * glow_alpha * 255.0).min(255.0) as u8;
            }
        }
    }

    // Vertical rules: straight lines through the vanishing point. Drawn after
    // the horizontal rules so the intersections stay bright.
    let vanish_x = sun_x;
    let spacing = w / 11.0;
    for line in -10..=10 {
        let bottom_x = vanish_x + line as f32 * spacing;
        for y in (horizon as usize + 1)..fb.height {
            let v = (y as f32 - horizon) / floor_h;
            let x = vanish_x + (bottom_x - vanish_x) * v;
            if x < 1.0 || x >= w - 1.0 {
                continue;
            }
            let fade = v.powf(0.65);
            let alpha = 0.15 + 0.36 * fade;
            let color = CYAN.lerp(Color::hex(0x2B6DFF), 0.22);
            let floor = x.floor();
            let frac = x - floor;
            let x0 = floor as usize;
            let i = y * fb.width * 4;
            let add = |fb: &mut Framebuffer, x: usize, a: f32| {
                let j = i + x * 4;
                fb.pixels[j] = (fb.pixels[j] as f32 + color.b * a * 255.0).min(255.0) as u8;
                fb.pixels[j + 1] = (fb.pixels[j + 1] as f32 + color.g * a * 255.0).min(255.0) as u8;
                fb.pixels[j + 2] = (fb.pixels[j + 2] as f32 + color.r * a * 255.0).min(255.0) as u8;
            };
            if x0 + 1 < fb.width {
                add(fb, x0, alpha * (1.0 - frac));
                add(fb, x0 + 1, alpha * frac);
            }
        }
    }

    // Horizon line: a thin neon seam where the floor meets the sky.
    let y = horizon.max(0.0) as usize;
    if y < fb.height {
        for x in 0..fb.width {
            let dx = (x as f32 - vanish_x) / (w * 0.55);
            let a = (0.10 + 0.20 * (-dx * dx).exp()).clamp(0.0, 0.3);
            let i = y * fb.width * 4 + x * 4;
            fb.pixels[i] = (fb.pixels[i] as f32 + CYAN.b * a * 255.0).min(255.0) as u8;
            fb.pixels[i + 1] = (fb.pixels[i + 1] as f32 + CYAN.g * a * 255.0).min(255.0) as u8;
            fb.pixels[i + 2] = (fb.pixels[i + 2] as f32 + CYAN.r * a * 255.0).min(255.0) as u8;
        }
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Sunset ramp, re-exported here so the scene owns the only definition of the
/// sun's colours.
fn sun_color(v: f32) -> Color {
    crate::palette::sun_color(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_window_matches_the_documented_size() {
        assert_eq!(Scene::window_size(), (1280.0, 800.0));
    }

    #[test]
    fn render_scale_respects_the_pixel_budget() {
        let scale = Scene::render_scale(1920.0, 1080.0);
        assert!(scale > 0.5 && scale <= 1.0);
        let buffer_pixels = (1920.0 * scale * 1080.0 * scale) as usize;
        assert!(buffer_pixels <= PIXEL_BUDGET + 20_000);
    }

    #[test]
    fn render_scale_is_capped_at_one() {
        assert_eq!(Scene::render_scale(640.0, 400.0), 1.0);
    }

    #[test]
    fn sun_color_has_no_nans() {
        for i in 0..100 {
            let c = sun_color(i as f32 / 100.0);
            assert!(c.r.is_finite() && c.g.is_finite() && c.b.is_finite());
        }
    }
}
