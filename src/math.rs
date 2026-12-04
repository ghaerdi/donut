//! Small, allocation-free 3D math: vectors, rotation matrices, and a pinhole
//! camera. Everything is `f32` because the frame buffer is 8-bit sRGB and the
//! extra precision would only cost time.

pub const TAU: f32 = std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    pub fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    pub fn normalize(self) -> Self {
        let len = self.length();
        if len > 1e-12 {
            self * (1.0 / len)
        } else {
            Self::new(0.0, 0.0, 0.0)
        }
    }
}

impl std::ops::Add for Vec3 {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y, self.z + other.z)
    }
}

impl std::ops::Sub for Vec3 {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y, self.z - other.z)
    }
}

impl std::ops::Mul<f32> for Vec3 {
    type Output = Self;
    fn mul(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }
}

impl std::ops::Neg for Vec3 {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

/// Row-major 3x3 matrix.
#[derive(Clone, Copy, Debug)]
pub struct Mat3 {
    pub rows: [Vec3; 3],
}

impl Mat3 {
    pub fn rotation_x(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self {
            rows: [
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, c, -s),
                Vec3::new(0.0, s, c),
            ],
        }
    }

    pub fn rotation_y(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self {
            rows: [
                Vec3::new(c, 0.0, s),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(-s, 0.0, c),
            ],
        }
    }

    pub fn rotation_z(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self {
            rows: [
                Vec3::new(c, -s, 0.0),
                Vec3::new(s, c, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
            ],
        }
    }

    pub fn mul_vec3(self, v: Vec3) -> Vec3 {
        Vec3::new(
            self.rows[0].dot(v),
            self.rows[1].dot(v),
            self.rows[2].dot(v),
        )
    }

    pub fn mul_mat3(self, other: Self) -> Self {
        let mut rows = [Vec3::default(); 3];
        for (row, slot) in rows.iter_mut().enumerate() {
            *slot = Vec3::new(
                self.rows[row].dot(Vec3::new(other.rows[0].x, other.rows[1].x, other.rows[2].x)),
                self.rows[row].dot(Vec3::new(other.rows[0].y, other.rows[1].y, other.rows[2].y)),
                self.rows[row].dot(Vec3::new(other.rows[0].z, other.rows[1].z, other.rows[2].z)),
            );
        }
        Self { rows }
    }
}

/// A pinhole camera looking at `target` from `pos`.
///
/// Screen coordinates are in buffer pixels with the origin at the top-left;
/// `depth` is view-space z, in the same units as the world. A projected point is
/// only returned when it is in front of the camera.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub pos: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub focal: f32,
    pub cx: f32,
    pub cy: f32,
}

impl Camera {
    pub fn look_at(
        pos: Vec3,
        target: Vec3,
        up_hint: Vec3,
        fov_y_deg: f32,
        width: f32,
        height: f32,
    ) -> Self {
        let forward = (target - pos).normalize();
        // Right-handed basis: forward x up is screen-right when looking down
        // -Z; `right x forward` then restores the camera's up axis.
        let right = forward.cross(up_hint).normalize();
        let up = right.cross(forward);
        let focal = (height * 0.5) / (fov_y_deg.to_radians() * 0.5).tan();
        Self {
            pos,
            forward,
            right,
            up,
            focal,
            cx: width * 0.5,
            cy: height * 0.5,
        }
    }

    /// Project a world point: `(screen_x, screen_y, view_depth)`.
    pub fn project(&self, point: Vec3) -> Option<(f32, f32, f32)> {
        let rel = point - self.pos;
        let depth = rel.dot(self.forward);
        if depth <= 0.05 {
            return None;
        }
        let inv = 1.0 / depth;
        Some((
            self.cx + rel.dot(self.right) * inv * self.focal,
            self.cy - rel.dot(self.up) * inv * self.focal,
            depth,
        ))
    }

    /// Screen y of the horizon for a horizontal plane at the camera's height.
    ///
    /// The gradient of the ground is drawn in screen space, so this is the one
    /// number that keeps the painted horizon consistent with the 3D camera.
    pub fn horizon_y(&self) -> f32 {
        if self.up.y.abs() < 1e-4 {
            return self.cy;
        }
        self.cy + self.focal * (self.forward.y / self.up.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_on_optical_axis_lands_at_screen_center() {
        let cam = Camera::look_at(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            40.0,
            800.0,
            600.0,
        );
        let (x, y, depth) = cam.project(Vec3::new(0.0, 0.0, 0.0)).unwrap();
        assert!((x - 400.0).abs() < 1e-3);
        assert!((y - 300.0).abs() < 1e-3);
        assert!((depth - 5.0).abs() < 1e-3);
    }

    #[test]
    fn camera_right_is_right_and_projection_keeps_it_there() {
        let cam = Camera::look_at(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            40.0,
            800.0,
            600.0,
        );
        // Looking down -Z, +X must land to the right of the optical axis.
        let (x, y, _) = cam.project(Vec3::new(1.0, 0.0, 0.0)).unwrap();
        assert!(x > 400.0);
        assert!((y - 300.0).abs() < 1e-3);
    }

    #[test]
    fn points_behind_the_camera_are_not_projected() {
        let cam = Camera::look_at(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            40.0,
            800.0,
            600.0,
        );
        assert!(cam.project(Vec3::new(0.0, 0.0, 6.0)).is_none());
    }

    #[test]
    fn rotation_matrix_matches_known_rotation() {
        let r = Mat3::rotation_y(TAU / 4.0);
        let v = r.mul_vec3(Vec3::new(1.0, 0.0, 0.0));
        assert!(v.x.abs() < 1e-5);
        assert!(v.y.abs() < 1e-5);
        assert!((v.z + 1.0).abs() < 1e-5);
    }

    #[test]
    fn matrix_product_is_associative_over_vector() {
        let a = Mat3::rotation_x(0.3);
        let b = Mat3::rotation_y(0.7);
        let v = Vec3::new(0.2, -0.4, 0.9);
        let lhs = a.mul_mat3(b).mul_vec3(v);
        let rhs = a.mul_vec3(b.mul_vec3(v));
        assert!((lhs - rhs).length() < 1e-5);
    }
}
