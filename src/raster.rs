//! A small CPU framebuffer and the compositing operations the scene needs.
//!
//! GPUI at this rev can upload one `RenderImage` per frame, but its quad path
//! costs on the order of microseconds *per primitive*, independent of area. A
//! torus mesh drawn as quads would spend the frame in the display list, so the
//! scene is composited here and handed to GPUI as a single image. The depth
//! buffer is what keeps the dust behind the torus from shining through it, and
//! the bloom pass is what makes the neon read as light instead of paint.
//!
//! Pixels are stored BGRA8, the byte order `RenderImage` expects.

use crate::palette::Color;
use rayon::prelude::*;

pub type Rgb = [f32; 3];

pub struct Framebuffer {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
    /// View-space depth per pixel. `f32::INFINITY` means "nothing here".
    pub depth: Vec<f32>,
    /// Vignette × scanline, precomputed at the buffer size.
    post: Vec<f32>,
    bloom_a: Vec<Rgb>,
    bloom_b: Vec<Rgb>,
    bloom_row_a: Vec<Rgb>,
    bloom_row_b: Vec<Rgb>,
    /// Bloom upsampled horizontally, one row per 1/8-resolution source row.
    /// Precomputing this removes a per-output-pixel horizontal interpolation.
    hbloom: Vec<Rgb>,
    bloom_x0: Vec<u32>,
    bloom_x1: Vec<u32>,
    bloom_tx: Vec<f32>,
    bloom_y0: Vec<u32>,
    bloom_y1: Vec<u32>,
    bloom_ty: Vec<f32>,
    bloom_w: usize,
    bloom_h: usize,
}

impl Framebuffer {
    pub fn new(width: usize, height: usize) -> Self {
        let mut fb = Self {
            width: width.max(1),
            height: height.max(1),
            pixels: Vec::new(),
            depth: Vec::new(),
            post: Vec::new(),
            bloom_a: Vec::new(),
            bloom_b: Vec::new(),
            bloom_row_a: Vec::new(),
            bloom_row_b: Vec::new(),
            hbloom: Vec::new(),
            bloom_x0: Vec::new(),
            bloom_x1: Vec::new(),
            bloom_tx: Vec::new(),
            bloom_y0: Vec::new(),
            bloom_y1: Vec::new(),
            bloom_ty: Vec::new(),
            bloom_w: 0,
            bloom_h: 0,
        };
        fb.rebuild();
        fb
    }

    fn rebuild(&mut self) {
        let len = self.width * self.height;
        self.pixels = vec![0; len * 4];
        for pixel in self.pixels.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        self.depth = vec![f32::INFINITY; len];
        self.post = vec![1.0; len];

        // A soft, wide vignette plus a two-line scanline. The scene is meant to
        // read like a CRT, not like a flat PNG.
        let cx = self.width as f32 * 0.5;
        let cy = self.height as f32 * 0.5;
        let max_r2 = cx * cx + cy * cy;
        for y in 0..self.height {
            let dy = y as f32 + 0.5 - cy;
            for x in 0..self.width {
                let dx = x as f32 + 0.5 - cx;
                let r2 = (dx * dx + dy * dy) / max_r2;
                let vignette = (1.0 - 0.42 * r2 * r2).clamp(0.0, 1.0);
                let scanline = if y & 1 == 0 { 1.0 } else { 0.955 };
                self.post[y * self.width + x] = vignette * scanline;
            }
        }

        self.bloom_w = (self.width + 7) / 8;
        self.bloom_h = (self.height + 7) / 8;
        self.bloom_a = vec![[0.0; 3]; self.bloom_w * self.bloom_h];
        self.bloom_b = vec![[0.0; 3]; self.bloom_w * self.bloom_h];
        self.bloom_row_a = vec![[0.0; 3]; self.width];
        self.bloom_row_b = vec![[0.0; 3]; self.width];
        self.hbloom = vec![[0.0; 3]; self.width * self.bloom_h];
        self.bloom_x0 = vec![0; self.width];
        self.bloom_x1 = vec![0; self.width];
        self.bloom_tx = vec![0.0; self.width];
        self.bloom_y0 = vec![0; self.height];
        self.bloom_y1 = vec![0; self.height];
        self.bloom_ty = vec![0.0; self.height];
        for x in 0..self.width {
            let fx = ((x as f32 + 0.5) / 8.0 - 0.5).max(0.0);
            let x0 = (fx.floor() as usize).min(self.bloom_w - 1);
            self.bloom_x0[x] = x0 as u32;
            self.bloom_x1[x] = (x0 + 1).min(self.bloom_w - 1) as u32;
            self.bloom_tx[x] = fx - x0 as f32;
        }
        for y in 0..self.height {
            let fy = ((y as f32 + 0.5) / 8.0 - 0.5).max(0.0);
            let y0 = (fy.floor() as usize).min(self.bloom_h - 1);
            self.bloom_y0[y] = y0 as u32;
            self.bloom_y1[y] = (y0 + 1).min(self.bloom_h - 1) as u32;
            self.bloom_ty[y] = fy - y0 as f32;
        }
    }

    /// Resize if needed. Returns `true` when the buffers were reallocated.
    pub fn ensure_size(&mut self, width: usize, height: usize) -> bool {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height {
            return false;
        }
        self.width = width;
        self.height = height;
        self.rebuild();
        true
    }

    /// Hand the painted bytes to the image uploader and start a fresh buffer.
    /// The allocation is replaced, not cleared: `begin_frame` would overwrite
    /// every byte anyway, and this keeps a 2 MB memcpy off the frame path.
    pub fn take_pixels(&mut self) -> Vec<u8> {
        let len = self.width * self.height * 4;
        std::mem::replace(&mut self.pixels, vec![0; len])
    }

    /// Start a frame: opaque night sky everywhere, no geometry in the depth
    /// buffer.
    pub fn begin_frame(&mut self, clear: Color) {
        let [b, g, r, _] = clear.to_bgra();
        for pixel in self.pixels.chunks_exact_mut(4) {
            pixel[0] = b;
            pixel[1] = g;
            pixel[2] = r;
            pixel[3] = 255;
        }
        self.depth.fill(f32::INFINITY);
    }

    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, color: Color, alpha: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let alpha = alpha.clamp(0.0, 1.0);
        if alpha <= 0.0 {
            return;
        }
        let i = (y as usize * self.width + x as usize) * 4;
        if alpha >= 1.0 {
            let [b, g, r, _] = color.to_bgra();
            self.pixels[i] = b;
            self.pixels[i + 1] = g;
            self.pixels[i + 2] = r;
            return;
        }
        let inv = 1.0 - alpha;
        let dst_b = self.pixels[i] as f32;
        let dst_g = self.pixels[i + 1] as f32;
        let dst_r = self.pixels[i + 2] as f32;
        self.pixels[i] = (color.b * 255.0 * alpha + dst_b * inv) as u8;
        self.pixels[i + 1] = (color.g * 255.0 * alpha + dst_g * inv) as u8;
        self.pixels[i + 2] = (color.r * 255.0 * alpha + dst_r * inv) as u8;
    }

    /// Additive write, optionally occluded by the depth buffer.
    ///
    /// `depth` is the view depth of the light being added. A particle behind the
    /// torus is skipped per pixel, so the torus can eclipse dust without
    /// clipping the part of its glow that spills outside the silhouette.
    #[inline]
    pub fn add(&mut self, x: i32, y: i32, color: Color, amount: f32, depth: Option<f32>) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || amount <= 0.0 {
            return;
        }
        let index = y as usize * self.width + x as usize;
        if let Some(z) = depth {
            if z >= self.depth[index] {
                return;
            }
        }
        let i = index * 4;
        let r = (color.r * amount * 255.0) as i32;
        let g = (color.g * amount * 255.0) as i32;
        let b = (color.b * amount * 255.0) as i32;
        self.pixels[i] = (self.pixels[i] as i32 + b).min(255) as u8;
        self.pixels[i + 1] = (self.pixels[i + 1] as i32 + g).min(255) as u8;
        self.pixels[i + 2] = (self.pixels[i + 2] as i32 + r).min(255) as u8;
    }

    /// A soft additive disc. `intensity` is the peak added light at the centre.
    pub fn add_disc(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        color: Color,
        intensity: f32,
        depth: Option<f32>,
    ) {
        if !(radius > 0.0 && intensity > 0.0 && cx.is_finite() && cy.is_finite()) {
            return;
        }
        // A one-pixel ramp at the rim keeps the smallest sparks from looking
        // like square blocks after the blit is upscaled.
        let r = radius + 0.5;
        let r2 = r * r;
        let x0 = (cx - r).floor() as i32;
        let x1 = (cx + r).ceil() as i32;
        let y0 = (cy - r).floor() as i32;
        let y1 = (cy + r).ceil() as i32;
        let x0 = x0.max(0);
        let y0 = y0.max(0);
        let x1 = x1.min(self.width as i32 - 1);
        let y1 = y1.min(self.height as i32 - 1);
        if x1 < x0 || y1 < y0 {
            return;
        }
        for y in y0..=y1 {
            let dy = y as f32 + 0.5 - cy;
            let dy2 = dy * dy;
            for x in x0..=x1 {
                let dx = x as f32 + 0.5 - cx;
                let d2 = dx * dx + dy2;
                if d2 > r2 {
                    continue;
                }
                let fallen = 1.0 - d2 / r2;
                // Squared falloff: a bright core with a long, soft tail.
                self.add(x, y, color, intensity * fallen * fallen, depth);
            }
        }
    }

    /// Knock the background down wherever the depth pass found the torus.
    ///
    /// The ASCII donut is drawn on a black terminal; the particle donut needs
    /// the equivalent. This is not a painted surface: it only removes the
    /// sunset that would otherwise shine through the gaps between the surface
    /// particles, and leaves the hole (where the depth buffer is empty) bright.
    pub fn darken_depth(&mut self, factor: f32, tint: Color) {
        let factor = factor.clamp(0.0, 1.0);
        let width = self.width;
        let depth = &self.depth;
        let [tb, tg, tr, _] = tint.to_bgra();
        let keep = 1.0 - factor;
        let pixels = &mut self.pixels;
        pixels
            .par_chunks_mut(width * 4)
            .enumerate()
            .for_each(|(y, row)| {
                for x in 0..width {
                    if !depth[y * width + x].is_finite() {
                        continue;
                    }
                    let i = x * 4;
                    row[i] = (row[i] as f32 * keep + tb as f32 * factor) as u8;
                    row[i + 1] = (row[i + 1] as f32 * keep + tg as f32 * factor) as u8;
                    row[i + 2] = (row[i + 2] as f32 * keep + tr as f32 * factor) as u8;
                }
            });
    }

    /// Alpha-blend a soft disc, respecting the depth buffer.
    ///
    /// This is the particle donut's brush: each surface particle is a tiny
    /// opaque-ish dot, so the donut reads as a textured object rather than an
    /// additive glow cloud. Depth testing keeps the far half of the torus from
    /// showing through the near half.
    pub fn blend_disc(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        color: Color,
        alpha: f32,
        depth: Option<f32>,
    ) {
        if !(radius > 0.0 && alpha > 0.0 && cx.is_finite() && cy.is_finite()) {
            return;
        }
        let r = radius + 0.5;
        let r2 = r * r;
        let x0 = ((cx - r).floor() as i32).max(0);
        let x1 = ((cx + r).ceil() as i32).min(self.width as i32 - 1);
        let y0 = ((cy - r).floor() as i32).max(0);
        let y1 = ((cy + r).ceil() as i32).min(self.height as i32 - 1);
        if x1 < x0 || y1 < y0 {
            return;
        }
        let [b8, g8, r8, _] = color.to_bgra();
        for y in y0..=y1 {
            let dy = y as f32 + 0.5 - cy;
            let dy2 = dy * dy;
            for x in x0..=x1 {
                let dx = x as f32 + 0.5 - cx;
                let d2 = dx * dx + dy2;
                if d2 > r2 {
                    continue;
                }
                let index = y as usize * self.width + x as usize;
                if let Some(z) = depth {
                    if z >= self.depth[index] {
                        continue;
                    }
                }
                let coverage = (1.0 - d2 / r2).clamp(0.0, 1.0);
                let a = alpha * coverage;
                if a <= 0.0 {
                    continue;
                }
                let i = index * 4;
                let inv = 1.0 - a;
                self.pixels[i] = (b8 as f32 * a + self.pixels[i] as f32 * inv) as u8;
                self.pixels[i + 1] = (g8 as f32 * a + self.pixels[i + 1] as f32 * inv) as u8;
                self.pixels[i + 2] = (r8 as f32 * a + self.pixels[i + 2] as f32 * inv) as u8;
            }
        }
    }

    /// An elliptical haze, used for the aura behind the torus.
    pub fn add_ellipse(
        &mut self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        color: Color,
        intensity: f32,
    ) {
        if !(rx > 0.0 && ry > 0.0 && intensity > 0.0) {
            return;
        }
        let x0 = ((cx - rx).floor() as i32).max(0);
        let x1 = ((cx + rx).ceil() as i32).min(self.width as i32 - 1);
        let y0 = ((cy - ry).floor() as i32).max(0);
        let y1 = ((cy + ry).ceil() as i32).min(self.height as i32 - 1);
        for y in y0..=y1 {
            let dy = (y as f32 + 0.5 - cy) / ry;
            let dy2 = dy * dy;
            if dy2 >= 1.0 {
                continue;
            }
            for x in x0..=x1 {
                let dx = (x as f32 + 0.5 - cx) / rx;
                let d2 = dx * dx + dy2;
                if d2 >= 1.0 {
                    continue;
                }
                let fallen = 1.0 - d2;
                self.add(x, y, color, intensity * fallen * fallen, None);
            }
        }
    }

    /// A short, tapered additive trail between two projected points.
    ///
    /// Sparkles are motion-blurred by walking a handful of samples and splatting
    /// a disc at each; a true line would need its own depth-tested raster path,
    /// and at these lengths the difference is invisible.
    pub fn add_trail(
        &mut self,
        from: (f32, f32),
        to: (f32, f32),
        radius_from: f32,
        radius_to: f32,
        color: Color,
        intensity: f32,
        depth: Option<f32>,
    ) {
        let dx = to.0 - from.0;
        let dy = to.1 - from.1;
        let len = (dx * dx + dy * dy).sqrt();
        if !len.is_finite() {
            return;
        }
        let steps = (len / 1.5).ceil().clamp(1.0, 6.0) as usize;
        let inv = 1.0 / steps as f32;
        for i in 0..steps {
            let t = (i as f32 + 1.0) * inv;
            let x = from.0 + dx * t;
            let y = from.1 + dy * t;
            let radius = radius_from + (radius_to - radius_from) * t;
            let fade = 1.0 - 0.65 * t;
            self.add_disc(x, y, radius, color, intensity * fade * inv, depth);
        }
    }

    /// Finish the frame: bloom the bright areas, then apply the vignette,
    /// scanlines and ordered dither in the same full-resolution pass.
    ///
    /// Merging the two passes matters: at 1131x707 they are 800k pixels each,
    /// and reading/writing the frame buffer twice was the single largest CPU
    /// cost after the torus. The bloom field itself is 1/8 resolution, blurred
    /// twice, and bilinearly sampled here.
    pub fn finish(&mut self) {
        let bw = self.bloom_w;
        let bh = self.bloom_h;
        if bw == 0 || bh == 0 {
            return;
        }

        // Threshold and downsample. Nine samples per 8x8 block rather than all
        // sixty-four: the field is low-frequency by construction and the blur
        // hides the rest.
        const SAMPLES: [(usize, usize); 9] = [
            (1, 1),
            (4, 1),
            (7, 1),
            (1, 4),
            (4, 4),
            (7, 4),
            (1, 7),
            (4, 7),
            (7, 7),
        ];
        for by in 0..bh {
            for bx in 0..bw {
                let mut sum = [0.0f32; 3];
                let mut count = 0.0f32;
                for (oy, ox) in SAMPLES {
                    let y = by * 8 + oy;
                    let x = bx * 8 + ox;
                    if y >= self.height || x >= self.width {
                        continue;
                    }
                    let i = (y * self.width + x) * 4;
                    let r = self.pixels[i + 2] as f32 / 255.0;
                    let g = self.pixels[i + 1] as f32 / 255.0;
                    let b = self.pixels[i] as f32 / 255.0;
                    let lum = r.max(g).max(b);
                    if lum <= 0.60 {
                        continue;
                    }
                    let weight = (lum - 0.60) / 0.40;
                    sum[0] += r * weight;
                    sum[1] += g * weight;
                    sum[2] += b * weight;
                    count += 1.0;
                }
                let denom = count.max(1.0);
                self.bloom_a[by * bw + bx] = [sum[0] / denom, sum[1] / denom, sum[2] / denom];
            }
        }

        blur_box(&self.bloom_a, &mut self.bloom_b, bw, bh, 4);
        blur_box(&self.bloom_b, &mut self.bloom_a, bw, bh, 7);

        // Upsample horizontally once per 1/8-resolution row (only 100k pixels),
        // then blend vertically and post-process in parallel by output row.
        let width = self.width;
        let height = self.height;
        for by in 0..bh {
            let src = &self.bloom_a[by * bw..(by + 1) * bw];
            let dst = &mut self.hbloom[by * width..(by + 1) * width];
            for x in 0..width {
                let x0 = self.bloom_x0[x] as usize;
                let x1 = self.bloom_x1[x] as usize;
                let tx = self.bloom_tx[x];
                let a = src[x0];
                let b = src[x1];
                dst[x] = [
                    a[0] + (b[0] - a[0]) * tx,
                    a[1] + (b[1] - a[1]) * tx,
                    a[2] + (b[2] - a[2]) * tx,
                ];
            }
        }

        const BAYER: [[i32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        let gain = 0.64;
        let hbloom = &self.hbloom;
        let post = &self.post;
        let y0s = &self.bloom_y0;
        let y1s = &self.bloom_y1;
        let tys = &self.bloom_ty;
        let pixels = &mut self.pixels;
        pixels
            .par_chunks_mut(width * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let y0 = y0s[y] as usize;
                let y1 = y1s[y] as usize;
                let ty = tys[y];
                let row0 = &hbloom[y0 * width..(y0 + 1) * width];
                let row1 = &hbloom[y1 * width..(y1 + 1) * width];
                let dither_row = y & 3;
                for x in 0..width {
                    let index = y * width + x;
                    let factor = post[index];
                    let a = row0[x];
                    let b = row1[x];
                    let br = (a[0] + (b[0] - a[0]) * ty) * gain;
                    let bg = (a[1] + (b[1] - a[1]) * ty) * gain;
                    let bb = (a[2] + (b[2] - a[2]) * ty) * gain;
                    let d = (BAYER[dither_row][x & 3] - 8) / 2;
                    let i = x * 4;
                    let r = ((row[i + 2] as f32 / 255.0 + br) * factor * 255.0) as i32 + d;
                    let g = ((row[i + 1] as f32 / 255.0 + bg) * factor * 255.0) as i32 + d;
                    let bl = ((row[i] as f32 / 255.0 + bb) * factor * 255.0) as i32 + d;
                    row[i] = bl.clamp(0, 255) as u8;
                    row[i + 1] = g.clamp(0, 255) as u8;
                    row[i + 2] = r.clamp(0, 255) as u8;
                }
            });
        let _ = height;
    }
}

fn blur_box(src: &[Rgb], dst: &mut [Rgb], width: usize, height: usize, radius: usize) {
    let radius = radius.min(width.saturating_sub(1)).max(1);
    let window = (radius * 2 + 1) as f32;
    // Horizontal.
    for y in 0..height {
        let mut sum = [0.0f32; 3];
        for x in 0..=radius.min(width - 1) {
            let p = src[y * width + x];
            sum[0] += p[0];
            sum[1] += p[1];
            sum[2] += p[2];
        }
        for x in 0..width {
            let out = y * width + x;
            dst[out] = [sum[0] / window, sum[1] / window, sum[2] / window];
            let add = x + radius + 1;
            if add < width {
                let p = src[y * width + add];
                sum[0] += p[0];
                sum[1] += p[1];
                sum[2] += p[2];
            }
            let sub = x as isize - radius as isize;
            if sub >= 0 {
                let p = src[y * width + sub as usize];
                sum[0] -= p[0];
                sum[1] -= p[1];
                sum[2] -= p[2];
            }
        }
    }
    // Vertical, reading the horizontal pass from `dst` into a temporary row.
    // `dst` is also the source for the write here, so each column is copied
    // first; the buffer is small enough that this is a rounding error.
    let mut column = vec![[0.0f32; 3]; height];
    for x in 0..width {
        for (y, slot) in column.iter_mut().enumerate() {
            *slot = dst[y * width + x];
        }
        let mut sum = [0.0f32; 3];
        for y in 0..=radius.min(height - 1) {
            sum[0] += column[y][0];
            sum[1] += column[y][1];
            sum[2] += column[y][2];
        }
        for y in 0..height {
            let out = y * width + x;
            src_write(
                dst,
                out,
                [sum[0] / window, sum[1] / window, sum[2] / window],
            );
            let add = y + radius + 1;
            if add < height {
                sum[0] += column[add][0];
                sum[1] += column[add][1];
                sum[2] += column[add][2];
            }
            let sub = y as isize - radius as isize;
            if sub >= 0 {
                sum[0] -= column[sub as usize][0];
                sum[1] -= column[sub as usize][1];
                sum[2] -= column[sub as usize][2];
            }
        }
    }
}

#[inline]
fn src_write(dst: &mut [Rgb], index: usize, value: Rgb) {
    dst[index] = value;
}

#[inline]
pub fn smoothstep01(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn additive_write_respects_depth() {
        let mut fb = Framebuffer::new(4, 4);
        fb.begin_frame(Color::hex(0x000000));
        fb.depth[5] = 2.0;
        fb.add(1, 1, Color::hex(0xFFFFFF), 1.0, Some(3.0));
        assert_eq!(fb.pixels[(1 * 4 + 1) * 4], 0);
        fb.add(1, 1, Color::hex(0xFFFFFF), 1.0, Some(1.0));
        assert_eq!(fb.pixels[(1 * 4 + 1) * 4], 255);
    }

    #[test]
    fn disc_has_a_bright_center_and_zero_at_the_rim() {
        let mut fb = Framebuffer::new(16, 16);
        fb.begin_frame(Color::hex(0x000000));
        fb.add_disc(8.5, 8.5, 4.0, Color::hex(0xFFFFFF), 1.0, None);
        let center = 8 * 16 * 4 + 8 * 4;
        assert_eq!(fb.pixels[center], 255);
        let corner = 0;
        assert_eq!(fb.pixels[corner], 0);
    }

    #[test]
    fn size_change_reallocates_and_keeps_alpha_opaque() {
        let mut fb = Framebuffer::new(4, 4);
        assert!(fb.ensure_size(8, 6));
        assert!(!fb.ensure_size(8, 6));
        assert_eq!(fb.pixels.len(), 8 * 6 * 4);
        assert!(fb.pixels.chunks_exact(4).all(|p| p[3] == 255));
    }
}
