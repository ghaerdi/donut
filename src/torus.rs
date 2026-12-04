//! The donut's geometry, used two ways:
//!
//! * `fill_depth` rasterises the torus into the depth buffer only. It does not
//!   paint a solid surface; it exists so the particles on the far side of the
//!   tube are hidden by the particles on the near side.
//! * `surface` samples the same torus for the particle field, so the geometry
//!   the eye reads and the geometry the depth pass uses cannot drift apart.
//!
//! The mesh is fixed in object space and rotated per frame. Back faces are
//! culled against the geometric face normal rather than screen winding, which
//! makes the cull independent of index order.

use crate::math::{Camera, Mat3, Vec3, TAU};
use crate::raster::Framebuffer;

pub const TORUS_RADIUS: f32 = 1.05;
pub const TUBE_RADIUS: f32 = 0.34;
const MAJOR_SEGMENTS: usize = 160;
const MINOR_SEGMENTS: usize = 80;

#[derive(Clone, Copy)]
struct TorusVertex {
    pos: Vec3,
    normal: Vec3,
}

struct TorusTriangle {
    index: [u32; 3],
    /// True when `(b-a) x (c-a)` points along the outward vertex normals.
    outward: bool,
}

pub struct Torus {
    verts: Vec<TorusVertex>,
    tris: Vec<TorusTriangle>,
}

/// Where the torus is and how it is turned at a given scene time.
#[derive(Clone, Copy)]
pub struct Pose {
    pub rotation: Mat3,
    pub center: Vec3,
}

impl Pose {
    #[inline]
    pub fn world(&self, object: Vec3) -> Vec3 {
        self.center + self.rotation.mul_vec3(object)
    }

    #[inline]
    pub fn direction(&self, object: Vec3) -> Vec3 {
        self.rotation.mul_vec3(object)
    }
}

impl Torus {
    pub fn new() -> Self {
        let mut verts = Vec::with_capacity(MAJOR_SEGMENTS * MINOR_SEGMENTS);
        for i in 0..MAJOR_SEGMENTS {
            let u = i as f32 / MAJOR_SEGMENTS as f32 * TAU;
            let (su, cu) = u.sin_cos();
            for j in 0..MINOR_SEGMENTS {
                let v = j as f32 / MINOR_SEGMENTS as f32 * TAU;
                let (sv, cv) = v.sin_cos();
                let ring = TORUS_RADIUS + TUBE_RADIUS * cv;
                verts.push(TorusVertex {
                    pos: Vec3::new(ring * cu, TUBE_RADIUS * sv, ring * su),
                    normal: Vec3::new(cv * cu, sv, cv * su),
                });
            }
        }

        let mut tris = Vec::with_capacity(MAJOR_SEGMENTS * MINOR_SEGMENTS * 2);
        for i in 0..MAJOR_SEGMENTS {
            let next_i = (i + 1) % MAJOR_SEGMENTS;
            for j in 0..MINOR_SEGMENTS {
                let next_j = (j + 1) % MINOR_SEGMENTS;
                let a = (i * MINOR_SEGMENTS + j) as u32;
                let b = (next_i * MINOR_SEGMENTS + j) as u32;
                let c = (next_i * MINOR_SEGMENTS + next_j) as u32;
                let d = (i * MINOR_SEGMENTS + next_j) as u32;
                for index in [[a, b, c], [a, c, d]] {
                    let va = verts[index[0] as usize];
                    let vb = verts[index[1] as usize];
                    let vc = verts[index[2] as usize];
                    let face = (vb.pos - va.pos).cross(vc.pos - va.pos);
                    let normals = va.normal + vb.normal + vc.normal;
                    tris.push(TorusTriangle {
                        index,
                        outward: face.dot(normals) > 0.0,
                    });
                }
            }
        }

        Self { verts, tris }
    }

    /// Spin, tilt, wobble and bob as a function of scene time, so a frozen
    /// `--t` capture is exactly a live frame at that time.
    pub fn pose(t: f32) -> Pose {
        let spin = t * 1.35;
        let tilt = 0.80 + 0.06 * (t * 0.23).sin();
        let wobble = 0.11 * (t * 0.31).sin();
        let rotation = Mat3::rotation_z(wobble)
            .mul_mat3(Mat3::rotation_x(tilt))
            .mul_mat3(Mat3::rotation_y(spin));
        let center = Vec3::new(
            0.04 * (t * 0.37).sin(),
            0.07 * (t * 0.85).sin() + 0.02 * (t * 1.9).sin(),
            0.0,
        );
        Pose { rotation, center }
    }

    /// A point on (or just outside) the tube, in object space. Returns the
    /// position and the outward normal.
    #[inline]
    pub fn surface(u: f32, v: f32, radius: f32) -> (Vec3, Vec3) {
        let (su, cu) = u.sin_cos();
        let (sv, cv) = v.sin_cos();
        let ring = TORUS_RADIUS + radius * cv;
        (
            Vec3::new(ring * cu, radius * sv, ring * su),
            Vec3::new(cv * cu, sv, cv * su),
        )
    }

    /// Fill the framebuffer's depth channel with the front half of the torus.
    ///
    /// No colour is written: the donut's colour comes entirely from particles.
    /// This pass only answers "is this pixel on the near or far side of the
    /// tube?" for them.
    pub fn fill_depth(&self, fb: &mut Framebuffer, cam: &Camera, pose: &Pose) {
        let mut screen = Vec::with_capacity(self.verts.len());
        for vertex in &self.verts {
            let world = pose.world(vertex.pos);
            match cam.project(world) {
                Some((x, y, depth)) => screen.push(ScreenVertex { x, y, depth, world }),
                None => screen.push(ScreenVertex {
                    x: 0.0,
                    y: 0.0,
                    depth: f32::INFINITY,
                    world,
                }),
            }
        }

        for tri in &self.tris {
            let a = screen[tri.index[0] as usize];
            let b = screen[tri.index[1] as usize];
            let c = screen[tri.index[2] as usize];
            if a.depth.is_infinite() || b.depth.is_infinite() || c.depth.is_infinite() {
                continue;
            }
            raster_depth(fb, cam.pos, &a, &b, &c, tri.outward);
        }
    }
}

#[derive(Clone, Copy)]
struct ScreenVertex {
    x: f32,
    y: f32,
    depth: f32,
    world: Vec3,
}

#[inline]
fn edge(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    (px - ax) * (by - ay) - (py - ay) * (bx - ax)
}

fn raster_depth(
    fb: &mut Framebuffer,
    camera: Vec3,
    a: &ScreenVertex,
    b: &ScreenVertex,
    c: &ScreenVertex,
    outward: bool,
) {
    let mut face = (b.world - a.world).cross(c.world - a.world);
    if !outward {
        face = -face;
    }
    let centroid = (a.world + b.world + c.world) * (1.0 / 3.0);
    if face.dot(camera - centroid) <= 0.0 {
        return;
    }

    let mut area = edge(a.x, a.y, b.x, b.y, c.x, c.y);
    if area.abs() < 1e-6 {
        return;
    }
    let (b, c) = if area < 0.0 {
        area = -area;
        (c, b)
    } else {
        (b, c)
    };
    let inv_area = 1.0 / area;

    let min_x = a.x.min(b.x).min(c.x).floor().max(0.0) as i32;
    let max_x = a.x.max(b.x).max(c.x).ceil().min(fb.width as f32 - 1.0) as i32;
    let min_y = a.y.min(b.y).min(c.y).floor().max(0.0) as i32;
    let max_y = a.y.max(b.y).max(c.y).ceil().min(fb.height as f32 - 1.0) as i32;
    if max_x < min_x || max_y < min_y {
        return;
    }

    const EDGE_EPSILON: f32 = -0.0001;
    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let w0 = edge(b.x, b.y, c.x, c.y, px, py) * inv_area;
            if w0 < EDGE_EPSILON {
                continue;
            }
            let w1 = edge(c.x, c.y, a.x, a.y, px, py) * inv_area;
            if w1 < EDGE_EPSILON {
                continue;
            }
            let w2 = 1.0 - w0 - w1;
            if w2 < EDGE_EPSILON {
                continue;
            }
            let depth = w0 * a.depth + w1 * b.depth + w2 * c.depth;
            let index = y as usize * fb.width + x as usize;
            if depth < fb.depth[index] {
                fb.depth[index] = depth;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_vertices_lie_on_the_torus_surface() {
        let torus = Torus::new();
        for v in torus.verts.iter().take(500) {
            let radial = (v.pos.x * v.pos.x + v.pos.z * v.pos.z).sqrt();
            let tube = (radial - TORUS_RADIUS).powi(2) + v.pos.y * v.pos.y;
            assert!((tube.sqrt() - TUBE_RADIUS).abs() < 1e-5);
            assert!((v.normal.length() - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn every_triangle_indexes_existing_vertices() {
        let torus = Torus::new();
        let n = torus.verts.len() as u32;
        assert_eq!(torus.tris.len(), MAJOR_SEGMENTS * MINOR_SEGMENTS * 2);
        assert!(torus.tris.iter().all(|t| t.index.iter().all(|&i| i < n)));
        let first = torus.tris[0].outward;
        assert!(torus.tris.iter().all(|t| t.outward == first));
    }

    #[test]
    fn surface_point_matches_mesh_vertex() {
        let torus = Torus::new();
        let index = 37;
        let v = torus.verts[index];
        let (pos, normal) = Torus::surface(
            (index / MINOR_SEGMENTS) as f32 / MAJOR_SEGMENTS as f32 * TAU,
            (index % MINOR_SEGMENTS) as f32 / MINOR_SEGMENTS as f32 * TAU,
            TUBE_RADIUS,
        );
        assert!((pos - v.pos).length() < 1e-5);
        assert!((normal - v.normal).length() < 1e-5);
    }

    #[test]
    fn pose_is_deterministic() {
        let a = Torus::pose(3.25);
        let b = Torus::pose(3.25);
        assert_eq!(a.center, b.center);
        assert_eq!(a.rotation.rows[0], b.rotation.rows[0]);
    }
}
