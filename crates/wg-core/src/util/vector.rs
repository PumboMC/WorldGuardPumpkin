//! Vector types mirroring WorldEdit's `com.sk89q.worldedit.math`.
//!
//! `Vector2`/`Vector3` are floating point; `BlockVector2`/`BlockVector3` are
//! integral. WorldGuard only ever uses the X-Z projection of a vector in
//! region geometry, so `Vector2` carries `(x, z)` rather than `(x, y)`.

use std::fmt;

/// A floating point X-Z vector.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vector2 {
    pub x: f64,
    pub z: f64,
}

impl Vector2 {
    pub const fn new(x: f64, z: f64) -> Self {
        Self { x, z }
    }

    pub fn x(&self) -> f64 {
        self.x
    }

    pub fn z(&self) -> f64 {
        self.z
    }

    /// Euclidean length.
    pub fn length(&self) -> f64 {
        self.x.hypot(self.z)
    }

    /// Squared length; avoids the square root when only comparing distances.
    pub fn length_sq(&self) -> f64 {
        self.x * self.x + self.z * self.z
    }
}

impl fmt::Display for Vector2 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, {}", self.x, self.z)
    }
}

/// An integral X-Z vector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockVector2 {
    pub x: i32,
    pub z: i32,
}

impl BlockVector2 {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    pub const fn x(&self) -> i32 {
        self.x
    }

    pub const fn z(&self) -> i32 {
        self.z
    }

    /// Component-wise minimum, matching `BlockVector2::at(x, z).min(other)`.
    pub fn min_components(&self, other: &Self) -> Self {
        Self::new(self.x.min(other.x), self.z.min(other.z))
    }

    /// Component-wise maximum.
    pub fn max_components(&self, other: &Self) -> Self {
        Self::new(self.x.max(other.x), self.z.max(other.z))
    }
}

impl fmt::Display for BlockVector2 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, {}", self.x, self.z)
    }
}

/// A floating point XYZ vector.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vector3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vector3 {
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    pub fn x(&self) -> f64 {
        self.x
    }

    pub fn y(&self) -> f64 {
        self.y
    }

    pub fn z(&self) -> f64 {
        self.z
    }

    /// Component-wise minimum.
    pub fn min_components(&self, other: &Self) -> Self {
        Self::new(
            self.x.min(other.x),
            self.y.min(other.y),
            self.z.min(other.z),
        )
    }

    /// Component-wise maximum.
    pub fn max_components(&self, other: &Self) -> Self {
        Self::new(
            self.x.max(other.x),
            self.y.max(other.y),
            self.z.max(other.z),
        )
    }

    /// Clamp `y` into `[lo, hi]`, matching `Vector3.clampY`.
    pub fn clamp_y(&self, lo: f64, hi: f64) -> Self {
        Self::new(self.x, self.y.max(lo).min(hi), self.z)
    }

    pub fn xz(&self) -> Vector2 {
        Vector2::new(self.x, self.z)
    }

    pub fn sub(&self, x: f64, y: f64, z: f64) -> Self {
        Self::new(self.x - x, self.y - y, self.z - z)
    }

    pub fn add(&self, x: f64, y: f64, z: f64) -> Self {
        Self::new(self.x + x, self.y + y, self.z + z)
    }

    pub fn length(&self) -> f64 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }

    pub fn length_sq(&self) -> f64 {
        self.x * self.x + self.y * self.y + self.z * self.z
    }

    /// Floor every component to the containing block position.
    pub fn to_block_point(&self) -> BlockVector3 {
        BlockVector3::new(
            self.x.floor() as i32,
            self.y.floor() as i32,
            self.z.floor() as i32,
        )
    }
}

impl fmt::Display for Vector3 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, {}, {}", self.x, self.y, self.z)
    }
}

/// An integral XYZ vector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockVector3 {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockVector3 {
    pub const ZERO: Self = Self::new(0, 0, 0);

    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    pub const fn x(&self) -> i32 {
        self.x
    }

    pub const fn y(&self) -> i32 {
        self.y
    }

    pub const fn z(&self) -> i32 {
        self.z
    }

    /// Component-wise minimum.
    pub fn min_components(&self, other: &Self) -> Self {
        Self::new(
            self.x.min(other.x),
            self.y.min(other.y),
            self.z.min(other.z),
        )
    }

    /// Component-wise maximum.
    pub fn max_components(&self, other: &Self) -> Self {
        Self::new(
            self.x.max(other.x),
            self.y.max(other.y),
            self.z.max(other.z),
        )
    }

    /// Subtract a scalar from one axis, matching `BlockVector3.subtract(x, y, z)`.
    pub fn subtract(self, x: i32, y: i32, z: i32) -> Self {
        Self::new(self.x - x, self.y - y, self.z - z)
    }

    pub fn add(self, x: i32, y: i32, z: i32) -> Self {
        Self::new(self.x + x, self.y + y, self.z + z)
    }

    /// Replace the Y coordinate.
    pub fn with_y(self, y: i32) -> Self {
        Self::new(self.x, y, self.z)
    }

    pub fn xz(&self) -> BlockVector2 {
        BlockVector2::new(self.x, self.z)
    }

    pub fn to_vec3(&self) -> Vector3 {
        Vector3::new(self.x as f64, self.y as f64, self.z as f64)
    }
}

impl fmt::Display for BlockVector3 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, {}, {}", self.x, self.y, self.z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_vector3_helpers() {
        let a = BlockVector3::new(-10, 0, 5);
        let b = BlockVector3::new(10, 64, -5);
        assert_eq!(a.min_components(&b), BlockVector3::new(-10, 0, -5));
        assert_eq!(a.max_components(&b), BlockVector3::new(10, 64, 5));
        assert_eq!(a.subtract(3, 1, 1), BlockVector3::new(-13, -1, 4));
        assert_eq!(a.add(1, 1, 1), BlockVector3::new(-9, 1, 6));
        assert_eq!(a.with_y(-64), BlockVector3::new(-10, -64, 5));
    }

    #[test]
    fn vector3_clamp_y() {
        let v = Vector3::new(1.0, 300.0, 2.0);
        assert_eq!(v.clamp_y(0.0, 255.0).y(), 255.0);
        assert_eq!(v.clamp_y(0.0, 512.0).y(), 300.0);
    }

    #[test]
    fn vector3_to_block_point_floors() {
        assert_eq!(
            Vector3::new(0.9, -0.1, 3.5).to_block_point(),
            BlockVector3::new(0, -1, 3)
        );
    }
}
