//! The region model, ported from `com.sk89q.worldguard.protection.regions`.
//!
//! # Why regions are `Arc`-wrapped with interior mutability
//!
//! Java models a region as an object whose `parent` is a direct reference, so
//! `isOwner` walks the chain and `setParent` can detect cycles inline. The
//! port keeps that shape — parent references are real, not ids — because the
//! inheritance walk is on the hot path of every flag query.
//!
//! Two consequences follow, and both are deliberate:
//!
//! * Mutation goes through `RwLock`, because regions are shared behind `Arc`
//!   and read from several tick threads at once.
//! * Parent chains would leak if they could cycle. They cannot:
//!   [`ProtectedRegion::set_parent`] walks the prospective chain first and
//!   refuses to create a cycle, which is the same invariant Java relies on
//!   (and Java additionally relies on a garbage collector).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

static REGION_REVISION: AtomicU64 = AtomicU64::new(1);

/// Monotonic counter incremented whenever regions, flags, priorities, parents,
/// bounds, or domains change.
pub fn region_revision() -> u64 {
    REGION_REVISION.load(Ordering::Acquire)
}

/// Record a region mutation so stationary session refreshes re-evaluate.
pub fn bump_region_revision() {
    REGION_REVISION.fetch_add(1, Ordering::Release);
}

use crate::domains::DefaultDomain;
use crate::local_player::LocalPlayer;
use crate::protection::flags::Flag;
use crate::protection::flags::value::FlagValue;
use crate::util::area::{Polygon, Shape};
use crate::util::locations::Location;
use crate::util::vector::{BlockVector2, BlockVector3};
use crate::util::{ChangeTracked, normalize};

/// The id reserved for a world's whole-world region.
pub const GLOBAL_REGION: &str = "__global__";

/// The three region shapes WorldGuard supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionType {
    Cuboid,
    Polygonal,
    Global,
}

impl RegionType {
    /// The name written to `regions.yml` as `type:`.
    ///
    /// Note that `Polygonal` serialises as `poly2d`, which differs from
    /// `ProtectedRegion#getType().name()`.
    pub fn file_name(&self) -> &'static str {
        match self {
            RegionType::Cuboid => "cuboid",
            RegionType::Polygonal => "poly2d",
            RegionType::Global => "global",
        }
    }

    /// The display name, matching `RegionType#getName()`.
    pub fn name(&self) -> &'static str {
        self.file_name()
    }
}

/// The mutable part of a region.
#[derive(Clone, Debug, Default)]
struct RegionState {
    min: BlockVector3,
    max: BlockVector3,
    priority: i32,
    parent: Option<Arc<ProtectedRegion>>,
    owners: DefaultDomain,
    members: DefaultDomain,
    /// Keyed by lowercased flag name.
    ///
    /// Java keys on the `Flag` object identity. Flag names are unique across
    /// the registry and the unregistered `<flag>-group` companions, and all
    /// callers reach flags through those singletons, so name keying is
    /// equivalent while being `Ord`-able and robust to `Arc` plumbing.
    flags: BTreeMap<String, FlagValue>,
    dirty: bool,
}

/// The shape of a region.
#[derive(Clone, Debug)]
enum Geometry {
    /// An axis-aligned box.
    Cuboid,
    /// A vertical prism over a simple polygon, with explicit Y bounds.
    Polygonal {
        points: Vec<BlockVector2>,
        min_y: i32,
        max_y: i32,
    },
    /// A non-physical region covering the whole world.
    Global,
}

/// A protected region.
///
/// Mirrors `ProtectedRegion` and its three concrete subclasses.
#[derive(Debug)]
pub struct ProtectedRegion {
    /// Normalised with [`crate::util::normalize`], so `__GLOBAL__` and
    /// `__global__` resolve to the same region.
    id: String,
    transient: bool,
    geometry: Geometry,
    state: RwLock<RegionState>,
}

/// Raised when a parent assignment would create an inheritance cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CircularInheritanceException;

impl ProtectedRegion {
    /// Whether `id` is a legal region id: `^[A-Za-z0-9_,'\-\+/]{1,}$`.
    pub fn is_valid_id(id: &str) -> bool {
        let mut chars = id.chars();
        match chars.next() {
            None => false,
            Some(first) => {
                if !(first.is_ascii_alphanumeric() || "_,'-+/".contains(first)) {
                    return false;
                }
                chars.all(|c| c.is_ascii_alphanumeric() || "_,'-+/".contains(c))
            }
        }
    }

    fn new(id: &str, transient: bool, geometry: Geometry) -> Result<Self, String> {
        if !Self::is_valid_id(id) {
            return Err(format!("Invalid region ID: {id}"));
        }
        Ok(Self {
            id: normalize(id),
            transient,
            geometry,
            state: RwLock::new(RegionState {
                dirty: true,
                ..RegionState::default()
            }),
        })
    }

    /// Create an axis-aligned cuboid region.
    pub fn cuboid(id: &str, pt1: BlockVector3, pt2: BlockVector3) -> Result<Arc<Self>, String> {
        Self::cuboid_with(id, false, pt1, pt2)
    }

    /// Create an axis-aligned cuboid region, optionally transient.
    pub fn cuboid_with(
        id: &str,
        transient: bool,
        pt1: BlockVector3,
        pt2: BlockVector3,
    ) -> Result<Arc<Self>, String> {
        let region = Self::new(id, transient, Geometry::Cuboid)?;
        region.recompute_bounds(&[pt1, pt2])?;
        Ok(Arc::new(region))
    }

    /// Create a polygonal region spanning `min_y..=max_y`.
    pub fn polygonal(
        id: &str,
        points: Vec<BlockVector2>,
        min_y: i32,
        max_y: i32,
    ) -> Result<Arc<Self>, String> {
        Self::polygonal_with(id, false, points, min_y, max_y)
    }

    /// Create a polygonal region, optionally transient.
    pub fn polygonal_with(
        id: &str,
        transient: bool,
        points: Vec<BlockVector2>,
        min_y: i32,
        max_y: i32,
    ) -> Result<Arc<Self>, String> {
        let region = Self::new(
            id,
            transient,
            Geometry::Polygonal {
                points: points.clone(),
                // Java discards the `minY`/`maxY` arguments and re-derives the
                // bounds from the corners below, which alternate between the
                // two heights. Normalising here keeps `contains` in step with
                // the bounding box `minimum_point`/`maximum_point` report, so a
                // hand-edited `min-y: 255, max-y: 0` is swapped rather than
                // rejecting every Y.
                min_y: min_y.min(max_y),
                max_y: min_y.max(max_y),
            },
        )?;
        // `setMinMaxPoints` builds 3-D points alternating `min_y`/`max_y` so
        // the bounding box covers every vertex at both heights.
        let mut corners = Vec::with_capacity(points.len() * 2);
        let mut y = min_y;
        for point in &points {
            corners.push(BlockVector3::new(point.x, y, point.z));
            y = max_y;
        }
        region.recompute_bounds(&corners)?;
        Ok(Arc::new(region))
    }

    /// Create a whole-world region.
    pub fn global(id: &str) -> Result<Arc<Self>, String> {
        Self::global_with(id, false)
    }

    /// Create a whole-world region, optionally transient.
    pub fn global_with(id: &str, transient: bool) -> Result<Arc<Self>, String> {
        let region = Self::new(id, transient, Geometry::Global)?;
        {
            let mut state = region.state.write().expect("region lock");
            state.min = BlockVector3::ZERO;
            state.max = BlockVector3::ZERO;
        }
        Ok(Arc::new(region))
    }

    /// Recompute the bounding box from a point list, as
    /// `ProtectedRegion#setMinMaxPoints` does.
    fn recompute_bounds(&self, points: &[BlockVector3]) -> Result<(), String> {
        let first = points.first().ok_or_else(|| {
            format!(
                "Cannot compute the bounds of region '{}': no points",
                self.id
            )
        })?;
        let (mut min_x, mut min_y, mut min_z) = (first.x, first.y, first.z);
        let (mut max_x, mut max_y, mut max_z) = (min_x, min_y, min_z);
        for point in points {
            min_x = min_x.min(point.x);
            min_y = min_y.min(point.y);
            min_z = min_z.min(point.z);
            max_x = max_x.max(point.x);
            max_y = max_y.max(point.y);
            max_z = max_z.max(point.z);
        }
        let mut state = self.state.write().expect("region lock");
        state.min = BlockVector3::new(min_x, min_y, min_z);
        state.max = BlockVector3::new(max_x, max_y, max_z);
        state.dirty = true;
        drop(state);
        bump_region_revision();
        Ok(())
    }

    /// Move this region's bounding box to span two corners.
    ///
    /// Port of `AbstractProtectedRegion#redefinePoints`. Only the bounds
    /// change: flags, owners, members, priority and the parent are untouched,
    /// which is what `/rg expand`, `/rg shrink` and `/rg contract` rely on.
    ///
    /// The corners are normalised, so they may be given in either order.
    pub fn redefine(&self, pt1: BlockVector3, pt2: BlockVector3) -> Result<(), String> {
        if self.region_type() != RegionType::Cuboid {
            return Err(
                "redefine requires a cuboid; replace polygon geometry through RegionManager".into(),
            );
        }
        self.recompute_bounds(&[pt1, pt2])
    }

    /// The normalised region id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Whether this region's type covers physical area.
    pub fn is_physical_area(&self) -> bool {
        matches!(self.geometry, Geometry::Cuboid | Geometry::Polygonal { .. })
    }

    pub fn region_type(&self) -> RegionType {
        match self.geometry {
            Geometry::Cuboid => RegionType::Cuboid,
            Geometry::Polygonal { .. } => RegionType::Polygonal,
            Geometry::Global => RegionType::Global,
        }
    }

    pub fn minimum_point(&self) -> BlockVector3 {
        self.state.read().expect("region lock").min
    }

    pub fn maximum_point(&self) -> BlockVector3 {
        self.state.read().expect("region lock").max
    }

    pub fn priority(&self) -> i32 {
        self.state.read().expect("region lock").priority
    }

    pub fn set_priority(&self, priority: i32) {
        let mut state = self.state.write().expect("region lock");
        state.priority = priority;
        state.dirty = true;
        drop(state);
        bump_region_revision();
    }

    /// The parent region, if one is set.
    pub fn parent(&self) -> Option<Arc<ProtectedRegion>> {
        self.state.read().expect("region lock").parent.clone()
    }

    /// The parent region's id, if one is set.
    pub fn parent_id(&self) -> Option<String> {
        self.parent().map(|p| p.id().to_string())
    }

    /// Set the parent, refusing cycles.
    ///
    /// Port of `ProtectedRegion#setParent`. Java compares parent references
    /// with `==`; the port compares normalised ids, which is equivalent
    /// because ids are unique within a region manager — the invariant
    /// `RegionContainer` maintains — and avoids needing an `Arc` to `self`.
    pub fn set_parent(
        &self,
        parent: Option<&Arc<ProtectedRegion>>,
    ) -> Result<(), CircularInheritanceException> {
        let mut state = self.state.write().expect("region lock");
        state.dirty = true;

        let Some(parent) = parent else {
            state.parent = None;
            drop(state);
            bump_region_revision();
            return Ok(());
        };

        if parent.id() == self.id {
            return Err(CircularInheritanceException);
        }

        let mut cursor = parent.parent();
        while let Some(current) = cursor {
            if current.id() == self.id {
                return Err(CircularInheritanceException);
            }
            cursor = current.parent();
        }

        state.parent = Some(parent.clone());
        drop(state);
        bump_region_revision();
        Ok(())
    }

    /// Clear the parent.
    pub fn clear_parent(&self) {
        let mut state = self.state.write().expect("region lock");
        state.dirty = true;
        state.parent = None;
        drop(state);
        bump_region_revision();
    }

    /// A copy of the owners domain.
    pub fn owners(&self) -> DefaultDomain {
        self.state.read().expect("region lock").owners.clone()
    }

    /// Replace the owners domain, storing a copy as Java does.
    pub fn set_owners(&self, owners: &DefaultDomain) {
        let mut state = self.state.write().expect("region lock");
        state.owners = DefaultDomain::copy_from(owners);
        state.dirty = true;
        drop(state);
        bump_region_revision();
    }

    /// Mutate the owners domain in place.
    pub fn update_owners(&self, f: impl FnOnce(&mut DefaultDomain)) {
        let mut state = self.state.write().expect("region lock");
        f(&mut state.owners);
        state.dirty = true;
        drop(state);
        bump_region_revision();
    }

    /// A copy of the members domain.
    pub fn members(&self) -> DefaultDomain {
        self.state.read().expect("region lock").members.clone()
    }

    /// Replace the members domain, storing a copy as Java does.
    pub fn set_members(&self, members: &DefaultDomain) {
        let mut state = self.state.write().expect("region lock");
        state.members = DefaultDomain::copy_from(members);
        state.dirty = true;
        drop(state);
        bump_region_revision();
    }

    /// Mutate the members domain in place.
    pub fn update_members(&self, f: impl FnOnce(&mut DefaultDomain)) {
        let mut state = self.state.write().expect("region lock");
        f(&mut state.members);
        state.dirty = true;
        drop(state);
        bump_region_revision();
    }

    /// Whether the region has any owners or members.
    pub fn has_members_or_owners(&self) -> bool {
        let state = self.state.read().expect("region lock");
        state.owners.size() > 0 || state.members.size() > 0
    }

    /// Whether `player` is an owner of this region or any ancestor.
    pub fn is_owner(&self, player: &dyn LocalPlayer) -> bool {
        if self
            .state
            .read()
            .expect("region lock")
            .owners
            .contains(player)
        {
            return true;
        }
        let mut cursor = self.parent();
        while let Some(current) = cursor {
            if current
                .state
                .read()
                .expect("region lock")
                .owners
                .contains(player)
            {
                return true;
            }
            cursor = current.parent();
        }
        false
    }

    /// Whether `name` is an owner of this region or any ancestor.
    ///
    /// Deprecated in Java in favour of the UUID-aware [`Self::is_owner`];
    /// retained because the command layer still resolves names.
    pub fn is_owner_name(&self, name: &str) -> bool {
        if self
            .state
            .read()
            .expect("region lock")
            .owners
            .contains_name(name)
        {
            return true;
        }
        let mut cursor = self.parent();
        while let Some(current) = cursor {
            if current
                .state
                .read()
                .expect("region lock")
                .owners
                .contains_name(name)
            {
                return true;
            }
            cursor = current.parent();
        }
        false
    }

    /// Whether `player` is an owner or member of this region or any ancestor.
    pub fn is_member(&self, player: &dyn LocalPlayer) -> bool {
        self.is_owner(player) || self.is_member_only(player)
    }

    /// Whether `player` is a member or owner of this region or any ancestor.
    pub fn is_member_name(&self, name: &str) -> bool {
        if self.is_owner_name(name) {
            return true;
        }
        if self
            .state
            .read()
            .expect("region lock")
            .members
            .contains_name(name)
        {
            return true;
        }
        let mut cursor = self.parent();
        while let Some(current) = cursor {
            if current
                .state
                .read()
                .expect("region lock")
                .members
                .contains_name(name)
            {
                return true;
            }
            cursor = current.parent();
        }
        false
    }

    /// Whether `player` is a member (not an owner) of this region or an
    /// ancestor.
    pub fn is_member_only(&self, player: &dyn LocalPlayer) -> bool {
        if self
            .state
            .read()
            .expect("region lock")
            .members
            .contains(player)
        {
            return true;
        }
        let mut cursor = self.parent();
        while let Some(current) = cursor {
            if current
                .state
                .read()
                .expect("region lock")
                .members
                .contains(player)
            {
                return true;
            }
            cursor = current.parent();
        }
        false
    }

    /// Read a flag's value set directly on this region.
    pub fn flag(&self, flag: &Arc<dyn Flag>) -> Option<FlagValue> {
        let name = flag.name();
        let state = self.state.read().expect("region lock");
        if name.is_ascii() && !name.bytes().any(|b| b.is_ascii_uppercase()) {
            state.flags.get(name).cloned()
        } else {
            state.flags.get(&name.to_lowercase()).cloned()
        }
    }

    /// Set a flag's value directly on this region; `None` removes it.
    pub fn set_flag(&self, flag: &Arc<dyn Flag>, value: Option<FlagValue>) {
        let name = flag.name();
        let key = if name.is_ascii() && !name.bytes().any(|b| b.is_ascii_uppercase()) {
            name.to_string()
        } else {
            name.to_lowercase()
        };
        let mut state = self.state.write().expect("region lock");
        state.dirty = true;
        match value {
            Some(value) => {
                state.flags.insert(key, value);
            }
            None => {
                state.flags.remove(&key);
            }
        }
        drop(state);
        bump_region_revision();
    }

    /// Every flag set directly on this region.
    pub fn flags(&self) -> BTreeMap<String, FlagValue> {
        self.state.read().expect("region lock").flags.clone()
    }

    /// Replace the flag map wholesale, as `ProtectedRegion#setFlags` does.
    ///
    /// `values` maps flag names (not handles) to values, because that is the
    /// form the region file and command layer work in.
    pub fn set_flags_by_name(&self, values: BTreeMap<String, FlagValue>) {
        let mut state = self.state.write().expect("region lock");
        state.dirty = true;
        state.flags = values
            .into_iter()
            .map(|(name, value)| (name.to_lowercase(), value))
            .collect();
        drop(state);
        bump_region_revision();
    }

    /// Copy members, owners, flags, priority and parent from another region.
    pub fn copy_from(&self, other: &ProtectedRegion) {
        self.set_members(&other.members());
        self.set_owners(&other.owners());
        self.set_flags_by_name(other.flags());
        self.set_priority(other.priority());
        // Java swallows `CircularInheritanceException` here because it should
        // be unreachable when copying between valid regions.
        let _ = self.set_parent(other.parent().as_ref());
    }

    /// The region's outline projected onto the X-Z plane.
    pub fn points(&self) -> Vec<BlockVector2> {
        match &self.geometry {
            Geometry::Cuboid => {
                let min = self.minimum_point();
                let max = self.maximum_point();
                vec![
                    BlockVector2::new(min.x, min.z),
                    BlockVector2::new(max.x, min.z),
                    BlockVector2::new(max.x, max.z),
                    BlockVector2::new(min.x, max.z),
                ]
            }
            Geometry::Polygonal { points, .. } => points.clone(),
            Geometry::Global => vec![BlockVector2::new(0, 0)],
        }
    }

    /// The number of blocks in the region.
    ///
    /// Port of `ProtectedCuboidRegion#volume` and
    /// `ProtectedPolygonalRegion#volume`, the latter of which returns `0`.
    pub fn volume(&self) -> i32 {
        match &self.geometry {
            Geometry::Global => 0,
            Geometry::Polygonal { .. } => 0,
            Geometry::Cuboid => {
                let min = self.minimum_point();
                let max = self.maximum_point();
                let x = i64::from(max.x - min.x + 1);
                let y = i64::from(max.y - min.y + 1);
                let z = i64::from(max.z - min.z + 1);
                match crate::util::math::checked_multiply(x, y)
                    .and_then(|v| crate::util::math::checked_multiply(v, z))
                {
                    Some(v) if v > i64::from(i32::MAX) => i32::MAX,
                    Some(v) => v as i32,
                    None => i32::MAX,
                }
            }
        }
    }

    /// The minimum and maximum points read under a single lock.
    pub(crate) fn bounds(&self) -> (BlockVector3, BlockVector3) {
        let state = self.state.read().expect("region lock");
        (state.min, state.max)
    }

    /// Whether the block position is inside the region.
    pub fn contains(&self, position: BlockVector3) -> bool {
        match &self.geometry {
            Geometry::Global => false,
            Geometry::Cuboid => {
                let (min, max) = self.bounds();
                position.x >= min.x
                    && position.x <= max.x
                    && position.y >= min.y
                    && position.y <= max.y
                    && position.z >= min.z
                    && position.z <= max.z
            }
            Geometry::Polygonal {
                points,
                min_y,
                max_y,
            } => point_in_polygon(points, *min_y, *max_y, position, self),
        }
    }

    /// Whether the X-Z position is inside the region, at the region's minimum
    /// Y.
    pub fn contains_2d(&self, position: BlockVector2) -> bool {
        self.contains(BlockVector3::new(
            position.x,
            self.minimum_point().y,
            position.z,
        ))
    }

    /// Whether any of the X-Z positions is inside the region.
    pub fn contains_any(&self, positions: &[BlockVector2]) -> bool {
        positions.iter().any(|p| self.contains_2d(*p))
    }

    /// Whether the region is transient (never persisted).
    pub fn is_transient(&self) -> bool {
        self.transient
    }

    /// The regions from `others` that physically intersect this one.
    pub fn intersecting_regions<'a>(
        &self,
        others: impl IntoIterator<Item = &'a Arc<ProtectedRegion>>,
    ) -> Vec<Arc<ProtectedRegion>> {
        let mut out = Vec::new();
        for other in others {
            if !other.is_physical_area() {
                continue;
            }
            if self.intersects(other) {
                out.push(other.clone());
            }
        }
        out
    }

    /// Whether two regions overlap.
    ///
    /// Port of `ProtectedRegion#intersects`: an axis-aligned bounding-box
    /// test first, then the exact planar overlap. Two cuboids short-circuit to
    /// the bounding-box test, matching `ProtectedCuboidRegion#intersects`.
    ///
    /// Public because `RegionManager#getApplicableRegions(ProtectedRegion)` asks every
    /// candidate region about the one being created, and `/rg claim` has to reach it.
    /// Note that a region always intersects itself: a claim that is tested against itself
    /// before being added would find itself and refuse.
    #[must_use]
    pub fn intersects(&self, other: &ProtectedRegion) -> bool {
        // A world-wide region covers everything, which is what makes `__global__` show up
        // in an applicable-region set for every query.
        if self.region_type() == RegionType::Global || other.region_type() == RegionType::Global {
            return true;
        }
        if !self.intersects_bounding_box(other) {
            return false;
        }
        if self.region_type() == RegionType::Cuboid && other.region_type() == RegionType::Cuboid {
            return true;
        }
        let Some(subject) = self.to_shape() else {
            return false;
        };
        let Some(clip) = other.to_shape() else {
            return false;
        };
        // Area intersection discards zero-area contacts, but region containment
        // includes polygon edges and vertices. Such contacts must also count
        // for claim overlap checks; otherwise another player can claim blocks
        // already protected by a polygon. Use integer segment tests rather than
        // enumerating blocks, even for very large regions.
        subject.intersects(&clip) || self.outlines_touch(other)
    }

    fn outlines_touch(&self, other: &ProtectedRegion) -> bool {
        let y = self.minimum_point().y.max(other.minimum_point().y);
        let a = self.points();
        let b = other.points();
        if a.iter()
            .any(|p| other.contains(BlockVector3::new(p.x, y, p.z)))
            || b.iter()
                .any(|p| self.contains(BlockVector3::new(p.x, y, p.z)))
        {
            return true;
        }
        (0..a.len()).any(|i| {
            (0..b.len())
                .any(|j| segments_touch(a[i], a[(i + 1) % a.len()], b[j], b[(j + 1) % b.len()]))
        })
    }

    /// Whether the two regions' bounding boxes overlap, inclusive on all axes.
    fn intersects_bounding_box(&self, other: &ProtectedRegion) -> bool {
        let other_max = other.maximum_point();
        let min = self.minimum_point();
        if other_max.x < min.x || other_max.y < min.y || other_max.z < min.z {
            return false;
        }
        let other_min = other.minimum_point();
        let max = self.maximum_point();
        !(other_min.x > max.x || other_min.y > max.y || other_min.z > max.z)
    }

    /// The planar outline used by the overlap test.
    fn to_shape(&self) -> Option<Shape> {
        match &self.geometry {
            Geometry::Global => None,
            Geometry::Cuboid => {
                let min = self.minimum_point();
                let max = self.maximum_point();
                Some(Shape::Rect(crate::util::area::Rect::new(
                    f64::from(min.x),
                    f64::from(min.z),
                    f64::from(max.x) - f64::from(min.x) + 1.0,
                    f64::from(max.z) - f64::from(min.z) + 1.0,
                )))
            }
            Geometry::Polygonal { points, .. } => Some(Shape::Polygon(Polygon::new(
                points
                    .iter()
                    .map(|p| (f64::from(p.x), f64::from(p.z)))
                    .collect(),
            ))),
        }
    }

    /// The region containing `location`, as `/rg select` resolves it.
    pub fn contains_location(&self, location: &Location) -> bool {
        self.contains(location.to_block_point())
    }
}

/// Inclusive segment intersection with enough precision for all i32 coordinates.
fn segments_touch(a: BlockVector2, b: BlockVector2, c: BlockVector2, d: BlockVector2) -> bool {
    fn orientation(a: BlockVector2, b: BlockVector2, c: BlockVector2) -> i128 {
        (i128::from(b.x) - i128::from(a.x)) * (i128::from(c.z) - i128::from(a.z))
            - (i128::from(b.z) - i128::from(a.z)) * (i128::from(c.x) - i128::from(a.x))
    }
    fn on_segment(a: BlockVector2, b: BlockVector2, p: BlockVector2) -> bool {
        p.x >= a.x.min(b.x) && p.x <= a.x.max(b.x) && p.z >= a.z.min(b.z) && p.z <= a.z.max(b.z)
    }
    let (ab_c, ab_d, cd_a, cd_b) = (
        orientation(a, b, c),
        orientation(a, b, d),
        orientation(c, d, a),
        orientation(c, d, b),
    );
    (ab_c == 0 && on_segment(a, b, c))
        || (ab_d == 0 && on_segment(a, b, d))
        || (cd_a == 0 && on_segment(c, d, a))
        || (cd_b == 0 && on_segment(c, d, b))
        || ((ab_c > 0) != (ab_d > 0)
            && (cd_a > 0) != (cd_b > 0)
            && ab_c != 0
            && ab_d != 0
            && cd_a != 0
            && cd_b != 0)
}

impl ProtectedRegion {
    /// Clear the dirty bit on a shared region.
    ///
    /// [`ChangeTracked::set_dirty`] needs `&mut self`, but regions are handed
    /// out behind `Arc`, so persistence needs an interior-mutability variant.
    pub fn clear_dirty(&self) {
        let mut state = self.state.write().expect("region lock");
        state.dirty = false;
        state.owners.set_dirty(false);
        state.members.set_dirty(false);
    }
}

impl ChangeTracked for ProtectedRegion {
    /// Whether the region has unsaved changes; transient regions never do.
    fn is_dirty(&self) -> bool {
        if self.is_transient() {
            return false;
        }
        let state = self.state.read().expect("region lock");
        state.dirty || state.owners.is_dirty() || state.members.is_dirty()
    }

    fn set_dirty(&mut self, dirty: bool) {
        let mut state = self.state.write().expect("region lock");
        state.dirty = dirty;
        state.owners.set_dirty(dirty);
        state.members.set_dirty(dirty);
    }
}

/// The even-odd ray-cast containment test from
/// `ProtectedPolygonalRegion#contains`, including its corner and
/// on-edge short circuits.
fn point_in_polygon(
    points: &[BlockVector2],
    min_y: i32,
    max_y: i32,
    position: BlockVector3,
    region: &ProtectedRegion,
) -> bool {
    let target_x = position.x;
    let target_y = position.y;
    let target_z = position.z;

    if target_y < min_y || target_y > max_y {
        return false;
    }

    // Quick and dirty bounding-box check.
    let (min, max) = region.bounds();
    if target_x < min.x || target_x > max.x || target_z < min.z || target_z > max.z {
        return false;
    }

    let mut inside = false;
    let npoints = points.len();
    if npoints == 0 {
        return false;
    }
    let mut x_old = points[npoints - 1].x;
    let mut z_old = points[npoints - 1].z;

    for point in points {
        let x_new = point.x;
        let z_new = point.z;

        // Corner.
        if x_new == target_x && z_new == target_z {
            return true;
        }

        let (x1, x2, z1, z2) = if x_new > x_old {
            (x_old, x_new, z_old, z_new)
        } else {
            (x_new, x_old, z_new, z_old)
        };

        if x1 <= target_x && target_x <= x2 {
            let crossproduct = (i128::from(target_z) - i128::from(z1))
                * (i128::from(x2) - i128::from(x1))
                - (i128::from(z2) - i128::from(z1)) * (i128::from(target_x) - i128::from(x1));
            if crossproduct == 0 {
                if (z1 <= target_z) == (target_z <= z2) {
                    return true; // on edge
                }
            } else if crossproduct < 0 && x1 != target_x {
                inside = !inside;
            }
        }

        x_old = x_new;
        z_old = z_new;
    }

    inside
}

fn region_depth(region: &ProtectedRegion) -> usize {
    let mut depth = 0;
    let mut parent = region.parent();
    while let Some(node) = parent {
        depth += 1;
        parent = node.parent();
    }
    depth
}

/// Normative order: priority descending, descendants before ancestors on ties.
pub fn compare_regions(a: &ProtectedRegion, b: &ProtectedRegion) -> std::cmp::Ordering {
    match b.priority().cmp(&a.priority()) {
        std::cmp::Ordering::Equal => region_depth(b)
            .cmp(&region_depth(a))
            .then_with(|| a.id().cmp(b.id())),
        other => other,
    }
}

/// Sort regions in normative order, computing each region's priority and
/// inheritance depth once instead of walking parent chains inside the
/// comparator.
pub fn sort_regions(regions: &mut Vec<Arc<ProtectedRegion>>) {
    if regions.len() <= 1 {
        return;
    }
    let mut keyed: Vec<(i32, usize, Arc<ProtectedRegion>)> = regions
        .drain(..)
        .map(|region| (region.priority(), region_depth(&region), region))
        .collect();
    keyed.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.id().cmp(b.2.id()))
    });
    regions.extend(keyed.into_iter().map(|(_, _, region)| region));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::DefaultDomain;

    fn cube(x: i32, y: i32, z: i32) -> BlockVector3 {
        BlockVector3::new(x, y, z)
    }

    #[test]
    fn region_ids_are_validated_and_normalised() {
        assert!(ProtectedRegion::is_valid_id("spawn"));
        assert!(ProtectedRegion::is_valid_id("my-region_1"));
        assert!(!ProtectedRegion::is_valid_id("has space"));
        assert!(!ProtectedRegion::is_valid_id(""));
        assert!(!ProtectedRegion::is_valid_id("colon:here"));

        let region = ProtectedRegion::cuboid("Spawn", cube(0, 0, 0), cube(1, 1, 1)).unwrap();
        assert_eq!(region.id(), "spawn");
        assert!(ProtectedRegion::cuboid("bad id", cube(0, 0, 0), cube(1, 1, 1)).is_err());
    }

    #[test]
    fn cuboid_contains_uses_inclusive_bounds() {
        let region = ProtectedRegion::cuboid("r", cube(-10, 0, -10), cube(10, 5, 10)).unwrap();
        assert!(region.contains(cube(-10, 0, -10)));
        assert!(region.contains(cube(10, 5, 10)));
        assert!(!region.contains(cube(11, 0, 0)));
        assert!(!region.contains(cube(0, 6, 0)));
        assert!(!region.contains(cube(0, 0, -11)));
    }

    #[test]
    fn cuboid_volume_saturates_at_i32_max() {
        let region = ProtectedRegion::cuboid("r", cube(0, 0, 0), cube(9, 9, 9)).unwrap();
        assert_eq!(region.volume(), 1000);

        let huge = ProtectedRegion::cuboid(
            "huge",
            cube(-20_000_000, 0, -20_000_000),
            cube(20_000_000, 255, 20_000_000),
        )
        .unwrap();
        assert_eq!(huge.volume(), i32::MAX);
    }

    #[test]
    fn global_region_covers_nothing() {
        let region = ProtectedRegion::global("__global__").unwrap();
        assert!(!region.is_physical_area());
        assert_eq!(region.region_type(), RegionType::Global);
        assert_eq!(region.volume(), 0);
        assert!(!region.contains(cube(0, 0, 0)));
    }

    #[test]
    fn polygon_containment_follows_the_ray_cast() {
        // A 10x10 square in X-Z, Y 0..=10.
        let region = ProtectedRegion::polygonal(
            "poly",
            vec![
                BlockVector2::new(0, 0),
                BlockVector2::new(10, 0),
                BlockVector2::new(10, 10),
                BlockVector2::new(0, 10),
            ],
            0,
            10,
        )
        .unwrap();
        assert!(region.contains(cube(5, 5, 5)));
        assert!(!region.contains(cube(11, 5, 5)));
        // Outside the Y bounds.
        assert!(!region.contains(cube(5, 11, 5)));
        assert!(!region.contains(cube(5, -1, 5)));
        // A corner counts as inside.
        assert!(region.contains(cube(0, 0, 0)));
        // A point on an edge counts as inside.
        assert!(region.contains(cube(5, 0, 0)));
    }

    #[test]
    fn polygon_volume_is_zero_by_design() {
        // Java returns 0 here and documents it as a known defect; preserved.
        let region = ProtectedRegion::polygonal(
            "poly",
            vec![BlockVector2::new(0, 0), BlockVector2::new(5, 5)],
            0,
            10,
        )
        .unwrap();
        assert_eq!(region.volume(), 0);
    }

    #[test]
    fn bounding_box_covers_both_polygon_heights() {
        let region = ProtectedRegion::polygonal(
            "poly",
            vec![BlockVector2::new(-3, -7), BlockVector2::new(4, 9)],
            -64,
            319,
        )
        .unwrap();
        assert_eq!(region.minimum_point(), cube(-3, -64, -7));
        assert_eq!(region.maximum_point(), cube(4, 319, 9));
    }

    #[test]
    fn polygonal_y_bounds_are_normalised_like_java() {
        // `ProtectedPolygonalRegion`'s constructor throws the `minY`/`maxY`
        // arguments away: `setMinMaxPoints` builds corners alternating between
        // the two heights and the real bounds come from that bounding box, so
        // `min.y()` is `min(minY, maxY)` and an inverted pair is SWAPPED.
        // Keeping the arguments verbatim would reject every Y
        // (`targetY < minY || targetY > maxY` is always true for
        // `min-y: 255, max-y: 0`) while `minimum_point()`/`maximum_point()`
        // still advertise a healthy 0..=255 box to `/rg info`, the spatial
        // index and the marshaller.
        //
        // Only the in-memory object built from such a file is affected: the
        // marshaller writes the bounding box rather than the constructor
        // arguments, so a save/load round trip already agrees and the inverted
        // pair never survives on disk.
        let region = ProtectedRegion::polygonal(
            "inverted",
            vec![
                BlockVector2::new(0, 0),
                BlockVector2::new(10, 0),
                BlockVector2::new(10, 10),
                BlockVector2::new(0, 10),
            ],
            255,
            0,
        )
        .unwrap();

        // The bounding box already had it right, because it is built from
        // corners alternating `min_y`/`max_y`.
        assert_eq!(region.minimum_point(), cube(0, 0, 0));
        assert_eq!(region.maximum_point(), cube(10, 255, 10));

        // The stored pair must agree with it, or containment rejects everything.
        assert!(region.contains(cube(5, 128, 5)));
        assert!(region.contains(cube(5, 0, 5)));
        assert!(region.contains(cube(5, 255, 5)));
        assert!(!region.contains(cube(5, 256, 5)));
        assert!(!region.contains(cube(5, -1, 5)));
    }

    #[test]
    fn flags_are_stored_by_name() {
        let region = ProtectedRegion::cuboid("r", cube(0, 0, 0), cube(1, 1, 1)).unwrap();
        let build = crate::protection::flags::builtin::BUILD.clone();
        assert_eq!(region.flag(&build), None);
        region.set_flag(
            &build,
            Some(FlagValue::State(
                crate::protection::flags::value::State::Deny,
            )),
        );
        assert_eq!(
            region.flag(&build),
            Some(FlagValue::State(
                crate::protection::flags::value::State::Deny
            ))
        );
        region.set_flag(&build, None);
        assert_eq!(region.flag(&build), None);
    }

    #[test]
    fn ownership_walks_the_parent_chain() {
        let parent = ProtectedRegion::cuboid("parent", cube(0, 0, 0), cube(9, 9, 9)).unwrap();
        let mut owners = DefaultDomain::new();
        owners.add_player_name("Steve");
        parent.set_owners(&owners);

        let child = ProtectedRegion::cuboid("child", cube(0, 0, 0), cube(4, 4, 4)).unwrap();
        child.set_parent(Some(&parent)).unwrap();

        assert!(child.is_owner_name("steve"));
        assert!(child.is_member_name("steve"));
        assert!(!child.is_owner_name("alex"));
    }

    #[test]
    fn parent_cycles_are_refused() {
        let a = ProtectedRegion::cuboid("a", cube(0, 0, 0), cube(1, 1, 1)).unwrap();
        let b = ProtectedRegion::cuboid("b", cube(0, 0, 0), cube(1, 1, 1)).unwrap();
        a.set_parent(Some(&b)).unwrap();
        assert_eq!(b.set_parent(Some(&a)), Err(CircularInheritanceException));
        assert_eq!(a.set_parent(Some(&a)), Err(CircularInheritanceException));

        a.clear_parent();
        assert!(a.parent().is_none());
    }

    #[test]
    fn copy_from_copies_every_attribute() {
        let source = ProtectedRegion::cuboid("src", cube(0, 0, 0), cube(1, 1, 1)).unwrap();
        source.set_priority(5);
        let mut members = DefaultDomain::new();
        members.add_player_name("Alex");
        source.set_members(&members);

        let target = ProtectedRegion::cuboid("dst", cube(0, 0, 0), cube(1, 1, 1)).unwrap();
        target.copy_from(&source);

        assert_eq!(target.priority(), 5);
        assert!(target.members().contains_name("alex"));
    }

    #[test]
    fn intersecting_regions_skips_non_physical() {
        let a = ProtectedRegion::cuboid("a", cube(0, 0, 0), cube(10, 10, 10)).unwrap();
        let b = ProtectedRegion::cuboid("b", cube(5, 5, 5), cube(15, 15, 15)).unwrap();
        let c = ProtectedRegion::cuboid("c", cube(50, 50, 50), cube(60, 60, 60)).unwrap();
        let global = ProtectedRegion::global("__global__").unwrap();

        let found = a.intersecting_regions([&b, &c, &global]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id(), "b");
    }

    #[test]
    fn touching_cuboids_count_as_intersecting() {
        // The bounding-box test is inclusive, unlike the planar area test.
        let a = ProtectedRegion::cuboid("a", cube(0, 0, 0), cube(10, 10, 10)).unwrap();
        let b = ProtectedRegion::cuboid("b", cube(10, 0, 0), cube(20, 10, 10)).unwrap();
        assert_eq!(a.intersecting_regions([&b]).len(), 1);
    }

    #[test]
    fn polygon_against_cuboid_overlap_is_exact() {
        let poly = ProtectedRegion::polygonal(
            "poly",
            vec![
                BlockVector2::new(0, 0),
                BlockVector2::new(10, 0),
                BlockVector2::new(10, 10),
                BlockVector2::new(0, 10),
            ],
            0,
            255,
        )
        .unwrap();
        let inside = ProtectedRegion::cuboid("in", cube(1, 1, 1), cube(2, 2, 2)).unwrap();
        let outside = ProtectedRegion::cuboid("out", cube(50, 50, 50), cube(60, 60, 60)).unwrap();
        assert_eq!(poly.intersecting_regions([&inside]).len(), 1);
        assert_eq!(poly.intersecting_regions([&outside]).len(), 0);
    }

    #[test]
    fn polygon_boundary_blocks_are_reported_by_claim_overlap_query() {
        use crate::protection::flags::registry::FlagRegistry;
        use crate::protection::managers::{
            QueryOption, RegionDatabase, RegionManager, StorageError,
        };
        #[derive(Debug)]
        struct EmptyDatabase;
        impl RegionDatabase for EmptyDatabase {
            fn name(&self) -> String {
                "test".into()
            }
            fn load_all(
                &self,
                _: &dyn FlagRegistry,
            ) -> Result<Vec<Arc<ProtectedRegion>>, StorageError> {
                Ok(vec![])
            }
            fn save_all(&self, _: &[Arc<ProtectedRegion>]) -> Result<(), StorageError> {
                Ok(())
            }
        }
        for points in [
            vec![
                BlockVector2::new(0, 0),
                BlockVector2::new(10, 0),
                BlockVector2::new(10, 10),
                BlockVector2::new(0, 10),
            ],
            vec![
                BlockVector2::new(0, 10),
                BlockVector2::new(10, 10),
                BlockVector2::new(10, 0),
                BlockVector2::new(0, 0),
            ],
        ] {
            let manager = RegionManager::new("world", Arc::new(EmptyDatabase));
            let polygon = ProtectedRegion::polygonal("polygon", points, 0, 10).unwrap();
            manager.add(polygon.clone());
            for (x, z) in [(0, 5), (10, 5), (5, 0), (5, 10), (0, 0), (10, 10)] {
                let claim = ProtectedRegion::cuboid("claim", cube(x, 5, z), cube(x, 5, z)).unwrap();
                assert!(polygon.contains(cube(x, 5, z)));
                assert_eq!(
                    manager
                        .query_intersecting(&claim, QueryOption::ComputeParents)
                        .len(),
                    1,
                    "{x},{z}"
                );
                assert!(claim.intersects(&polygon));
            }
            let outside =
                ProtectedRegion::cuboid("outside", cube(11, 5, 5), cube(11, 5, 5)).unwrap();
            assert!(
                manager
                    .query_intersecting(&outside, QueryOption::None)
                    .is_empty()
            );
        }
    }

    #[test]
    fn polygon_intersections_include_shared_edges_and_vertices() {
        let polygon = |id, points| ProtectedRegion::polygonal(id, points, 0, 10).unwrap();
        let a = polygon(
            "a",
            vec![
                BlockVector2::new(0, 0),
                BlockVector2::new(10, 0),
                BlockVector2::new(10, 10),
                BlockVector2::new(0, 10),
            ],
        );
        let edge = polygon(
            "edge",
            vec![
                BlockVector2::new(10, 2),
                BlockVector2::new(15, 2),
                BlockVector2::new(15, 8),
                BlockVector2::new(10, 8),
            ],
        );
        let vertex = polygon(
            "vertex",
            vec![
                BlockVector2::new(10, 10),
                BlockVector2::new(15, 10),
                BlockVector2::new(15, 15),
                BlockVector2::new(10, 15),
            ],
        );
        assert!(a.intersects(&edge) && edge.intersects(&a));
        assert!(a.intersects(&vertex) && vertex.intersects(&a));
    }

    #[test]
    fn boundary_arithmetic_handles_extreme_coordinates() {
        let min = i32::MIN;
        let max = i32::MAX;
        let region = ProtectedRegion::polygonal(
            "extreme",
            vec![
                BlockVector2::new(min, min),
                BlockVector2::new(max, min),
                BlockVector2::new(max, max),
                BlockVector2::new(min, max),
            ],
            0,
            10,
        )
        .unwrap();
        let claim = ProtectedRegion::cuboid("claim", cube(max, 5, 0), cube(max, 5, 0)).unwrap();
        assert!(region.contains(cube(max, 5, 0)));
        assert!(claim.contains(cube(max, 5, 0)));
        assert!(region.intersects(&claim));
    }

    #[test]
    fn comparison_is_priority_descending_then_id() {
        let low = ProtectedRegion::cuboid("aaa", cube(0, 0, 0), cube(1, 1, 1)).unwrap();
        let high = ProtectedRegion::cuboid("zzz", cube(0, 0, 0), cube(1, 1, 1)).unwrap();
        high.set_priority(10);

        let mut regions = [low.clone(), high.clone()];
        regions.sort_by(|a, b| compare_regions(a, b));
        assert_eq!(regions[0].id(), "zzz");

        low.set_priority(10);
        let mut tie = [low.clone(), high.clone()];
        tie.sort_by(|a, b| compare_regions(a, b));
        assert_eq!(tie[0].id(), "aaa");
    }

    #[test]
    fn dirty_tracking_covers_domains() {
        let region = ProtectedRegion::cuboid("r", cube(0, 0, 0), cube(1, 1, 1)).unwrap();
        assert!(region.is_dirty());
        region.update_members(|_| {});
        assert!(region.is_dirty());
    }

    #[test]
    fn sort_regions_matches_compare_regions_order() {
        let grandparent = ProtectedRegion::cuboid("gp", cube(0, 0, 0), cube(10, 10, 10)).unwrap();
        let parent = ProtectedRegion::cuboid("p", cube(0, 0, 0), cube(10, 10, 10)).unwrap();
        let child = ProtectedRegion::cuboid("c", cube(0, 0, 0), cube(10, 10, 10)).unwrap();
        let high = ProtectedRegion::cuboid("z_high", cube(0, 0, 0), cube(10, 10, 10)).unwrap();
        parent.set_parent(Some(&grandparent)).unwrap();
        child.set_parent(Some(&parent)).unwrap();
        high.set_priority(5);

        let mut fast = vec![
            grandparent.clone(),
            child.clone(),
            high.clone(),
            parent.clone(),
        ];
        let mut ref_order = fast.clone();
        sort_regions(&mut fast);
        ref_order.sort_by(|a, b| compare_regions(a, b));
        let fast_ids: Vec<&str> = fast.iter().map(|r| r.id()).collect();
        let ref_ids: Vec<&str> = ref_order.iter().map(|r| r.id()).collect();
        assert_eq!(fast_ids, ref_ids);
        assert_eq!(fast_ids, vec!["z_high", "c", "p", "gp"]);
    }
}
