//! Location helpers.
//!
//! `Location` is the platform-independent position value shared by regions,
//! sessions and commands. Pumpkin worlds are resolved by name through the
//! [`Location::extent`] field rather than by an object reference, which keeps
//! `wg-core` free of platform types.

use crate::util::vector::{BlockVector3, Vector3};

/// A position in a named world extent.
#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    /// The world this location belongs to (the WorldEdit "extent").
    pub extent: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
}

impl Location {
    pub fn new(extent: impl Into<String>, x: f64, y: f64, z: f64) -> Self {
        Self {
            extent: extent.into(),
            x,
            y,
            z,
            yaw: 0.0,
            pitch: 0.0,
        }
    }

    pub fn with_rotation(mut self, yaw: f32, pitch: f32) -> Self {
        self.yaw = yaw;
        self.pitch = pitch;
        self
    }

    pub fn to_vector(&self) -> Vector3 {
        Vector3::new(self.x, self.y, self.z)
    }

    pub fn to_block_point(&self) -> BlockVector3 {
        Vector3::new(self.x, self.y, self.z).to_block_point()
    }

    /// Return a copy at a different height, mirroring `Location#setY`.
    pub fn with_y(&self, y: f64) -> Self {
        Self { y, ..self.clone() }
    }

    pub fn distance_squared(&self, other: &Location) -> f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        let dz = self.z - other.z;
        dx * dx + dy * dy + dz * dz
    }

    pub fn distance(&self, other: &Location) -> f64 {
        self.distance_squared(other).sqrt()
    }
}

/// Whether two locations sit in different blocks, matching
/// `com.sk89q.worldguard.util.Locations.isDifferentBlock`.
pub fn is_different_block(a: &Location, b: &Location) -> bool {
    a.extent != b.extent || a.to_block_point() != b.to_block_point()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn different_block_compares_floored_coordinates() {
        let a = Location::new("world", 0.1, 64.0, 0.1);
        let b = Location::new("world", 0.9, 64.9, 0.2);
        let c = Location::new("world", 1.0, 64.0, 0.1);
        assert!(!is_different_block(&a, &b));
        assert!(is_different_block(&a, &c));
        let other_world = Location::new("world_nether", 0.1, 64.0, 0.1);
        assert!(is_different_block(&a, &other_world));
    }

    #[test]
    fn with_y_preserves_everything_else() {
        let loc = Location::new("nether", 1.0, 2.0, 3.0).with_rotation(90.0, 45.0);
        let moved = loc.with_y(-64.0);
        assert_eq!(moved.y, -64.0);
        assert_eq!(moved.x, 1.0);
        assert_eq!(moved.yaw, 90.0);
        assert_eq!(moved.extent, "nether");
    }

    #[test]
    fn distance_is_euclidean() {
        let a = Location::new("world", 0.0, 0.0, 0.0);
        let b = Location::new("world", 3.0, 4.0, 0.0);
        assert!((b.distance(&a) - 5.0).abs() < f64::EPSILON);
    }
}
