//! Scene composition: a spinning particle torus on a solid field.
//!
//! Draw order is back to front:
//!
//!     clear → aura → depth → particles → bloom
//!
//! The torus is rasterised into the depth buffer only; the donut's colour is
//! entirely the 28k surface particles (plus the orbiting dust and sparks). The
//! depth pass hides the far half of the tube, and the depth-masked region is
//! darkened to the solid background before the particles land on it. The hole
//! has no depth, so the field stays visible through it.

use std::sync::Arc;

use gpui::{Bounds, Corners, Pixels, RenderImage, Window};
use image::{Frame, RgbaImage};

use crate::math::{Camera, Mat3, Vec3};
use crate::palette::{HOT_PINK, NIGHT, PURPLE};
use crate::particles::Particles;
use crate::raster::Framebuffer;
use crate::torus::{Torus, TORUS_RADIUS, TUBE_RADIUS};

/// The internal buffer is allowed to grow to this many pixels. Above it the
/// scene renders below device resolution and the blit upscales; a 4K panel then
/// costs the same CPU as a 1280x800 one, which is the difference between an
/// interactive neon donut and a slideshow.
const PIXEL_BUDGET: usize = 700_000;

const WINDOW_W: f32 = 1280.0;
const WINDOW_H: f32 = 800.0;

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
    /// CPU time to compose the clear, torus, dust, bloom and post, in ms.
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
}

impl Scene {
    pub fn new() -> Self {
        Self {
            torus: Torus::new(),
            particles: Particles::new(0xD0_17_1986),
            fb: Framebuffer::new(64, 64),
            blit: None,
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
        let mut mark = std::time::Instant::now();
        self.fb.begin_frame(NIGHT);
        let clear_ms = mark.elapsed().as_secs_f32() * 1000.0;
        mark = std::time::Instant::now();

        let width = buffer_w as f32;
        let height = buffer_h as f32;

        // With no painted backdrop there is no reason to push the torus into
        // the upper half of the frame, so look at its centre.
        let target = Vec3::new(0.0, 0.0, 0.0);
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
        // Give the particles a dark backing. The hole has no depth, so the
        // solid field still shows through it.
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
            phases: [clear_ms, aura_ms, depth_ms, particles_ms, bloom_ms],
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
}
