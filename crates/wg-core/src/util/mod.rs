//! Platform-independent helpers ported from `com.sk89q.worldguard.util`.

pub mod area;
pub mod command_filter;
pub mod enums;
pub mod format;
pub mod locations;
pub mod math;
pub mod normal;
pub mod vector;

pub use area::{Polygon, Rect, Shape};
pub use command_filter::{CommandFilter, CommandFilterBuilder};
pub use locations::{Location, is_different_block};
pub use normal::{Normal, normalize};
pub use vector::{BlockVector2, BlockVector3, Vector2, Vector3};

/// A type that tracks whether it has unsaved changes.
///
/// Port of `com.sk89q.worldguard.util.ChangeTracked`.
pub trait ChangeTracked {
    /// Whether this object has changes that have not been persisted.
    fn is_dirty(&self) -> bool;
    fn set_dirty(&mut self, dirty: bool);
}
