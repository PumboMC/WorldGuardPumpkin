//! Region storage and lookup.
//!
//! Port of `com.sk89q.worldguard.protection.managers` (region managers and the
//! container) plus `com.sk89q.worldguard.protection.regions.RegionQuery` and
//! `QueryCache`, and `YamlRegionFile` from the persistence package.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use crate::local_player::LocalPlayer;
use crate::protection::association::RegionAssociable;
use crate::protection::flags::flag::Flag;
use crate::protection::flags::registry::FlagRegistry;
use crate::protection::regions::{GLOBAL_REGION, ProtectedRegion, RegionType};
use crate::protection::{
    ApplicableRegionSet, FailedLoadRegionSet, PermissiveRegionSet, RegionResultSet,
};
use crate::util::ChangeTracked;
use crate::util::locations::Location;
use crate::util::vector::BlockVector2;
use crate::yaml::{Value, YamlFormat, YamlProcessor};

/// A region persistence failure.
///
/// Port of `com.sk89q.worldguard.protection.regions.StorageException`.
#[derive(Debug)]
pub enum StorageError {
    /// An I/O failure, carrying the path that failed.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// A malformed document.
    Parse { path: PathBuf, message: String },
    /// An operation would discard unsaved data or is already in progress.
    Conflict { message: String },
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StorageError::Conflict { message } => write!(f, "{message}"),
            StorageError::Io { path, source } => {
                write!(
                    f,
                    "Failed to load region data from '{}': {source}",
                    path.display()
                )
            }
            StorageError::Parse { path, message } => {
                write!(
                    f,
                    "Failed to load region data from '{}': {message}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for StorageError {}

/// A region store for one world.
///
/// Port of `RegionDatabase`.
pub trait RegionDatabase: Send + Sync + std::fmt::Debug {
    /// The store's name, used in log messages.
    fn name(&self) -> String;

    /// Load every region.
    fn load_all(&self, flags: &dyn FlagRegistry)
    -> Result<Vec<Arc<ProtectedRegion>>, StorageError>;

    /// Persist the given regions, replacing the store's contents.
    fn save_all(&self, regions: &[Arc<ProtectedRegion>]) -> Result<(), StorageError>;
}

/// How much of the world a query considers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryOption {
    /// Just the regions that contain the location.
    None,
    /// The same, sorted by descending priority.
    Sort,
    /// Containing regions plus every ancestor.
    ComputeParents,
}

impl QueryOption {
    /// Whether ancestors are included.
    pub fn compute_parents(&self) -> bool {
        matches!(self, QueryOption::ComputeParents)
    }

    /// Whether results must be sorted.
    pub fn sort(&self) -> bool {
        matches!(self, QueryOption::Sort)
    }
}

/// A chunk-coordinate bucket key.
type ChunkKey = (i32, i32);

const CHUNK_SIZE: i32 = 16;

/// Regions larger than this many chunks go into an overflow list that is
/// scanned linearly, so a single enormous region cannot exhaust memory.
const MAX_INDEXED_CHUNKS: i64 = 4096;

/// The spatial index over one world's regions.
///
/// WorldGuard uses a priority R-tree (`org.khelekore:prtree`); this uses
/// chunk bucketing, which answers the only query WorldGuard asks — "which
/// regions contain this block" — with the same results and a smaller memory
/// footprint than a general-purpose R-tree for Minecraft's block-aligned
/// queries.
#[derive(Debug, Default)]
struct RegionIndex {
    /// Chunk key to indexed regions.
    by_chunk: HashMap<ChunkKey, Vec<Arc<ProtectedRegion>>>,
    /// Regions whose bounding box spans more than [`MAX_INDEXED_CHUNKS`], with
    /// their cached X-Z bounds for fast rejection.
    oversized: Vec<(Arc<ProtectedRegion>, BlockVector2, BlockVector2)>,
}

impl RegionIndex {
    fn insert(&mut self, region: &Arc<ProtectedRegion>) {
        if !region.is_physical_area() {
            // Non-physical regions never contain a point.
            return;
        }
        let (min, max) = region.bounds();

        let min_chunk = (min.x.div_euclid(CHUNK_SIZE), min.z.div_euclid(CHUNK_SIZE));
        let max_chunk = (max.x.div_euclid(CHUNK_SIZE), max.z.div_euclid(CHUNK_SIZE));
        let span =
            i64::from(max_chunk.0 - min_chunk.0 + 1) * i64::from(max_chunk.1 - min_chunk.1 + 1);
        if span > MAX_INDEXED_CHUNKS {
            if !self.oversized.iter().any(|(r, _, _)| r.id() == region.id()) {
                self.oversized.push((region.clone(), min.xz(), max.xz()));
            }
            return;
        }

        for cx in min_chunk.0..=max_chunk.0 {
            for cz in min_chunk.1..=max_chunk.1 {
                self.by_chunk
                    .entry((cx, cz))
                    .or_default()
                    .push(region.clone());
            }
        }
    }

    fn remove(&mut self, id: &str) {
        self.oversized.retain(|(entry, _, _)| entry.id() != id);
        for entries in self.by_chunk.values_mut() {
            entries.retain(|entry| entry.id() != id);
        }
        self.by_chunk.retain(|_, entries| !entries.is_empty());
    }

    /// Offer every candidate region for a position to `visit`.
    fn for_each_candidate(
        &self,
        position: crate::util::vector::BlockVector3,
        mut visit: impl FnMut(&Arc<ProtectedRegion>),
    ) {
        let key = (
            position.x.div_euclid(CHUNK_SIZE),
            position.z.div_euclid(CHUNK_SIZE),
        );
        if let Some(entries) = self.by_chunk.get(&key) {
            for region in entries {
                visit(region);
            }
        }
        for (region, min, max) in &self.oversized {
            if position.x >= min.x
                && position.x <= max.x
                && position.z >= min.z
                && position.z <= max.z
            {
                visit(region);
            }
        }
    }

    /// Offer every distinct candidate region overlapping the X-Z bounds to
    /// `visit`. Returns `false` when the query box spans more than
    /// [`MAX_INDEXED_CHUNKS`] chunks so the caller can fall back to a full scan.
    fn for_each_in_bounds(
        &self,
        min: BlockVector2,
        max: BlockVector2,
        mut visit: impl FnMut(&Arc<ProtectedRegion>),
    ) -> bool {
        let min_chunk = (min.x.div_euclid(CHUNK_SIZE), min.z.div_euclid(CHUNK_SIZE));
        let max_chunk = (max.x.div_euclid(CHUNK_SIZE), max.z.div_euclid(CHUNK_SIZE));
        let span =
            i64::from(max_chunk.0 - min_chunk.0 + 1) * i64::from(max_chunk.1 - min_chunk.1 + 1);
        if span > MAX_INDEXED_CHUNKS {
            return false;
        }
        let mut seen: HashSet<*const ProtectedRegion> = HashSet::new();
        for cx in min_chunk.0..=max_chunk.0 {
            for cz in min_chunk.1..=max_chunk.1 {
                if let Some(entries) = self.by_chunk.get(&(cx, cz)) {
                    for region in entries {
                        if seen.insert(Arc::as_ptr(region)) {
                            visit(region);
                        }
                    }
                }
            }
        }
        for (region, rmin, rmax) in &self.oversized {
            if rmax.x >= min.x
                && rmax.z >= min.z
                && rmin.x <= max.x
                && rmin.z <= max.z
                && seen.insert(Arc::as_ptr(region))
            {
                visit(region);
            }
        }
        true
    }
}

/// A world's regions.
///
/// Port of `RegionManager`.
#[derive(Debug)]
pub struct RegionManager {
    name: String,
    database: Arc<dyn RegionDatabase>,
    regions: RwLock<BTreeMap<String, Arc<ProtectedRegion>>>,
    index: RwLock<RegionIndex>,
    saving: AtomicBool,
    /// Set when a save failed, surfaced by `/rg` as a warning.
    save_failed: AtomicBool,
    structural_dirty: AtomicBool,
    load_failed: AtomicBool,
}

impl RegionManager {
    /// Create a manager over `database`.
    pub fn new(name: impl Into<String>, database: Arc<dyn RegionDatabase>) -> Self {
        Self {
            name: name.into(),
            database,
            regions: RwLock::new(BTreeMap::new()),
            index: RwLock::new(RegionIndex::default()),
            saving: AtomicBool::new(false),
            save_failed: AtomicBool::new(false),
            structural_dirty: AtomicBool::new(false),
            load_failed: AtomicBool::new(false),
        }
    }

    /// The world this manager belongs to.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// How many regions are loaded.
    pub fn size(&self) -> usize {
        self.regions.read().expect("region manager").len()
    }

    /// Whether no regions are loaded.
    pub fn is_empty(&self) -> bool {
        self.size() == 0
    }

    /// Look a region up by id (case-insensitive, since ids are normalised).
    pub fn get(&self, id: &str) -> Option<Arc<ProtectedRegion>> {
        let key = crate::util::normalize(id);
        self.regions
            .read()
            .expect("region manager")
            .get(&key)
            .cloned()
    }

    /// Every region, in id order.
    pub fn all(&self) -> Vec<Arc<ProtectedRegion>> {
        self.regions
            .read()
            .expect("region manager")
            .values()
            .cloned()
            .collect()
    }

    /// Add a region, returning `false` when the id is taken.
    pub fn add(&self, region: Arc<ProtectedRegion>) -> bool {
        let key = region.id().to_string();
        {
            let mut regions = self.regions.write().expect("region manager");
            if regions.contains_key(&key) {
                return false;
            }
            regions.insert(key.clone(), region.clone());
        }
        self.index.write().expect("region index").insert(&region);
        if !region.is_transient() {
            self.structural_dirty.store(true, Ordering::Release);
        }
        crate::protection::regions::bump_region_revision();
        true
    }

    /// Remove a region by id.
    pub fn remove(&self, id: &str) -> Option<Arc<ProtectedRegion>> {
        let key = crate::util::normalize(id);
        let removed = self.regions.write().expect("region manager").remove(&key);
        if removed.is_some() {
            self.index.write().expect("region index").remove(&key);
            if removed.as_ref().is_some_and(|r| !r.is_transient()) {
                self.structural_dirty.store(true, Ordering::Release);
            }
            crate::protection::regions::bump_region_revision();
        }
        removed
    }

    /// Whether any region is unsaved.
    pub fn has_changed(&self) -> bool {
        self.structural_dirty.load(Ordering::Acquire)
            || self
                .regions
                .read()
                .expect("region manager")
                .values()
                .any(|region| region.is_dirty())
    }

    /// Clear every region without touching the store.
    pub fn clear(&self) {
        if self.all().iter().any(|r| !r.is_transient()) {
            self.structural_dirty.store(true, Ordering::Release);
        }
        self.regions.write().expect("region manager").clear();
        *self.index.write().expect("region index") = RegionIndex::default();
        crate::protection::regions::bump_region_revision();
    }

    /// Reload only when doing so will not discard unsaved changes.
    pub fn load(&self, flags: &dyn FlagRegistry) -> Result<(), StorageError> {
        if self.has_changed() {
            return Err(StorageError::Conflict {
                message: format!("Cannot reload '{}': unsaved region changes", self.name),
            });
        }
        self.load_discarding_changes(flags)
    }

    /// Explicitly discard unsaved changes after a successful read.
    pub fn load_discarding_changes(&self, flags: &dyn FlagRegistry) -> Result<(), StorageError> {
        self.load_failed.store(true, Ordering::Release);
        let loaded = self.database.load_all(flags)?;
        let mut replacement = BTreeMap::new();
        let mut index = RegionIndex::default();
        for region in loaded {
            if replacement.contains_key(region.id()) {
                return Err(StorageError::Conflict {
                    message: format!("Duplicate region '{}' in '{}'", region.id(), self.name),
                });
            }
            index.insert(&region);
            region.clear_dirty();
            replacement.insert(region.id().to_string(), region);
        }
        let mut regions = self.regions.write().expect("region manager");
        let mut current_index = self.index.write().expect("region index");
        *regions = replacement;
        *current_index = index;
        self.structural_dirty.store(false, Ordering::Release);
        self.load_failed.store(false, Ordering::Release);
        crate::protection::regions::bump_region_revision();
        Ok(())
    }

    /// Persist every non-transient region.
    pub fn save(&self) -> Result<(), StorageError> {
        self.ensure_writable()?;
        if self.saving.swap(true, Ordering::AcqRel) {
            return Err(StorageError::Conflict {
                message: format!("Save already in progress for '{}'", self.name),
            });
        }
        let regions: Vec<Arc<ProtectedRegion>> = self
            .regions
            .read()
            .expect("region manager")
            .values()
            .filter(|region| !region.is_transient())
            .cloned()
            .collect();
        let result = self.database.save_all(&regions);
        if result.is_ok() {
            self.save_failed.store(false, Ordering::Release);
            self.structural_dirty.store(false, Ordering::Release);
        } else {
            self.save_failed.store(true, Ordering::Release);
        }
        self.saving.store(false, Ordering::Release);
        result
    }

    /// Whether the last save failed.
    pub fn save_failed(&self) -> bool {
        self.save_failed.load(Ordering::Acquire)
    }

    /// Refuse command mutations before changing memory after a failed read.
    /// The last good snapshot stays active until the repaired file is reloaded.
    pub fn ensure_writable(&self) -> Result<(), StorageError> {
        if self.load_failed.load(Ordering::Acquire) {
            return Err(StorageError::Conflict {
                message: format!(
                    "Cannot modify or save '{}': region data failed to load; repair the file and reload first",
                    self.name
                ),
            });
        }
        Ok(())
    }

    /// Replace geometry with a newly constructed region of the same ID, preserving
    /// metadata and reconnecting children. Use instead of mutating indexed bounds.
    pub fn replace_geometry(
        &self,
        replacement: Arc<ProtectedRegion>,
    ) -> Result<Arc<ProtectedRegion>, String> {
        let mut regions = self.regions.write().expect("region manager");
        let old = regions
            .get(replacement.id())
            .cloned()
            .ok_or_else(|| format!("Unknown region '{}'", replacement.id()))?;
        if old.is_transient() != replacement.is_transient()
            || !old.is_physical_area()
            || !replacement.is_physical_area()
        {
            return Err(
                "Geometry replacement requires physical regions with matching persistence".into(),
            );
        }
        replacement.copy_from(&old);
        let mut index = self.index.write().expect("region index");
        for child in regions
            .values()
            .filter(|r| r.parent_id().as_deref() == Some(old.id()))
        {
            child
                .set_parent(Some(&replacement))
                .map_err(|_| "Circular parent during geometry replacement".to_string())?;
        }
        index.remove(old.id());
        index.insert(&replacement);
        regions.insert(replacement.id().to_string(), replacement.clone());
        self.structural_dirty.store(true, Ordering::Release);
        crate::protection::regions::bump_region_revision();
        Ok(replacement)
    }

    /// Redefine a cuboid and rebuild its index entry while preserving metadata.
    pub fn redefine_cuboid(
        &self,
        id: &str,
        first: crate::util::vector::BlockVector3,
        second: crate::util::vector::BlockVector3,
    ) -> Result<Arc<ProtectedRegion>, String> {
        let old = self
            .get(id)
            .ok_or_else(|| format!("Unknown region '{id}'"))?;
        if old.region_type() != RegionType::Cuboid {
            return Err("Region is not a cuboid; construct replacement geometry explicitly".into());
        }
        let replacement =
            ProtectedRegion::cuboid_with(old.id(), old.is_transient(), first, second)?;
        self.replace_geometry(replacement)
    }

    /// The regions containing `location`, plus the global region.
    ///
    /// Port of `RegionManager#queryContains`.
    pub fn query_contains(
        &self,
        location: &Location,
        option: QueryOption,
    ) -> Vec<Arc<ProtectedRegion>> {
        self.query_contains_inner(location, option, true)
    }

    fn query_contains_inner(
        &self,
        location: &Location,
        option: QueryOption,
        include_global: bool,
    ) -> Vec<Arc<ProtectedRegion>> {
        let position = location.to_block_point();

        let mut found: Vec<Arc<ProtectedRegion>> = Vec::new();
        {
            let index = self.index.read().expect("region index");
            index.for_each_candidate(position, |region| {
                if region.contains(position) {
                    found.push(region.clone());
                }
            });
        }

        if option.compute_parents() {
            let mut seen: Vec<String> = found.iter().map(|r| r.id().to_string()).collect();
            let mut pending: Vec<Arc<ProtectedRegion>> = found.clone();
            while let Some(region) = pending.pop() {
                if let Some(parent) = region.parent() {
                    let id = parent.id().to_string();
                    if !seen.contains(&id) {
                        seen.push(id);
                        pending.push(parent.clone());
                        found.push(parent);
                    }
                }
            }
        }

        if include_global && let Some(global) = self.get(GLOBAL_REGION) {
            found.push(global);
        }

        if option.sort() {
            crate::protection::regions::sort_regions(&mut found);
        }

        found
    }

    /// The regions overlapping `region`, plus its ancestors when asked.
    ///
    /// Port of `RegionManager#getApplicableRegions(ProtectedRegion, QueryOption)`, which
    /// `/rg claim` uses to refuse a claim that lands on somebody else's land.
    ///
    /// Candidates are narrowed via [`RegionIndex`] chunk buckets (plus the
    /// oversized overflow list), falling back to a full scan when the query
    /// region itself is global or spans more than [`MAX_INDEXED_CHUNKS`].
    ///
    /// `__global__` is deliberately left out. Java's `RegionResultSet` takes the global
    /// region "set aside for special handling", and `size()` counts only `applicable` — so
    /// a claim in open land is not reported as overlapping the world.
    pub fn query_intersecting(
        &self,
        region: &ProtectedRegion,
        option: QueryOption,
    ) -> Vec<Arc<ProtectedRegion>> {
        let mut found: Vec<Arc<ProtectedRegion>> = Vec::new();
        let indexed = if region.is_physical_area() {
            let (min, max) = region.bounds();
            let index = self.index.read().expect("region index");
            index.for_each_in_bounds(min.xz(), max.xz(), |candidate| {
                // Asked from the candidate's side, as Java does, so a polygonal region's
                // own outline is the one that decides.
                if candidate.id() != GLOBAL_REGION && candidate.intersects(region) {
                    found.push(candidate.clone());
                }
            })
        } else {
            false
        };
        if !indexed {
            found.clear();
            let regions = self.regions.read().expect("region manager");
            found.extend(
                regions
                    .values()
                    .filter(|candidate| candidate.id() != GLOBAL_REGION)
                    .filter(|candidate| candidate.intersects(region))
                    .cloned(),
            );
        }

        if option.compute_parents() {
            let mut seen: Vec<String> = found.iter().map(|r| r.id().to_string()).collect();
            let mut pending: Vec<Arc<ProtectedRegion>> = found.clone();
            while let Some(candidate) = pending.pop() {
                if let Some(parent) = candidate.parent() {
                    let id = parent.id().to_string();
                    if !seen.contains(&id) {
                        seen.push(id);
                        pending.push(parent.clone());
                        found.push(parent);
                    }
                }
            }
        }

        if option.sort() {
            crate::protection::regions::sort_regions(&mut found);
        }

        found
    }

    /// How many regions `player` owns.
    ///
    /// Port of `RegionManager#getRegionCountOfPlayer`, which `/rg claim` checks against
    /// `regions.max-region-count-per-player`. Owners only: members do not count.
    ///
    /// Java asks `test.getOwners().contains(player)`, which does not walk the
    /// parent chain, so a child of a region the player owns must not count
    /// towards the limit. [`ProtectedRegion::is_owner`] does walk the chain and
    /// is the right question for the overlap check `/rg claim` also performs.
    pub fn count_owned_by(&self, player: &dyn crate::local_player::LocalPlayer) -> usize {
        self.regions
            .read()
            .expect("region manager")
            .values()
            .filter(|region| region.owners().contains(player))
            .count()
    }

    /// The `__global__` region, if one is loaded.
    pub fn global(&self) -> Option<Arc<ProtectedRegion>> {
        self.get(GLOBAL_REGION)
    }

    /// Regions that inherit from `id`.
    pub fn children_of(&self, id: &str) -> Vec<Arc<ProtectedRegion>> {
        let key = crate::util::normalize(id);
        self.regions
            .read()
            .expect("region manager")
            .values()
            .filter(|region| region.parent_id().as_deref() == Some(key.as_str()))
            .cloned()
            .collect()
    }

    /// Re-link parent references after a bulk load.
    ///
    /// Port of `RegionDatabaseUtils#relinkParents`, including the warnings for
    /// unknown and circular parents.
    pub fn relink_parents(&self) {
        let regions = self.regions.read().expect("region manager");
        let ids: Vec<(String, Option<String>)> = regions
            .values()
            .map(|region| (region.id().to_string(), region.parent_id()))
            .collect();
        drop(regions);

        for (id, parent_id) in ids {
            let Some(parent_id) = parent_id else {
                continue;
            };
            let Some(parent) = self.get(&parent_id) else {
                crate::world_guard::log_warning(&format!("Unknown region parent: {parent_id}"));
                continue;
            };
            let Some(region) = self.get(&id) else {
                continue;
            };
            if region.set_parent(Some(&parent)).is_err() {
                crate::world_guard::log_warning(&format!(
                    "Circular inheritance detected! Can't set the parent of '{id}' to parent '{parent_id}'"
                ));
            }
        }
    }
}

/// Every world's regions.
///
/// Port of `RegionContainer` / `RegionContainerImpl`.
#[derive(Debug, Default)]
pub struct RegionContainer {
    managers: RwLock<BTreeMap<String, Arc<RegionManager>>>,
    lock: std::sync::Mutex<()>,
}

impl RegionContainer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a manager for a world.
    pub fn put(&self, manager: Arc<RegionManager>) {
        let name = manager.name().to_string();
        let _guard = self.lock.lock().expect("region container lock");
        self.managers
            .write()
            .expect("region container")
            .insert(name, manager);
        crate::protection::regions::bump_region_revision();
    }

    /// The manager for a world, if one is loaded.
    pub fn get(&self, world: &str) -> Option<Arc<RegionManager>> {
        self.managers
            .read()
            .expect("region container")
            .get(world)
            .cloned()
    }

    /// Whether a world has a loaded manager.
    pub fn contains_key(&self, world: &str) -> bool {
        self.managers
            .read()
            .expect("region container")
            .contains_key(world)
    }

    /// Every loaded world name.
    pub fn loaded(&self) -> Vec<String> {
        self.managers
            .read()
            .expect("region container")
            .keys()
            .cloned()
            .collect()
    }

    /// Unload a world's manager.
    pub fn remove(&self, world: &str) {
        self.managers
            .write()
            .expect("region container")
            .remove(world);
        crate::protection::regions::bump_region_revision();
    }

    /// Construct an unpublished manager. Prefer [`Self::load_checked`].
    pub fn load(&self, world: &str, database: Arc<dyn RegionDatabase>) -> Arc<RegionManager> {
        Arc::new(RegionManager::new(world, database))
    }

    /// Load privately, publishing only after a complete successful read. Existing
    /// dirty managers are never replaced implicitly.
    pub fn load_checked(
        &self,
        world: &str,
        database: Arc<dyn RegionDatabase>,
        flags: &dyn FlagRegistry,
    ) -> Result<Arc<RegionManager>, StorageError> {
        let _guard = self.lock.lock().expect("region container lock");
        let mut managers = self.managers.write().expect("region container");
        if managers.get(world).is_some_and(|m| m.has_changed()) {
            return Err(StorageError::Conflict {
                message: format!("Cannot replace '{world}': unsaved region changes"),
            });
        }
        let manager = Arc::new(RegionManager::new(world, database));
        manager.load(flags)?;
        managers.insert(world.to_string(), manager.clone());
        Ok(manager)
    }

    /// Return per-world reload failures without discarding dirty managers.
    pub fn reload_checked(&self, flags: &dyn FlagRegistry) -> Vec<(String, StorageError)> {
        self.managers
            .read()
            .expect("region container")
            .values()
            .filter_map(|manager| {
                manager
                    .load(flags)
                    .err()
                    .map(|e| (manager.name().to_string(), e))
            })
            .collect()
    }

    /// Return per-world save failures to the caller.
    pub fn save_all_checked(&self) -> Vec<(String, StorageError)> {
        self.managers
            .read()
            .expect("region container")
            .values()
            .filter_map(|manager| {
                manager
                    .save()
                    .err()
                    .map(|e| (manager.name().to_string(), e))
            })
            .collect()
    }

    /// Reload every world's regions.
    pub fn reload(&self, flags: &dyn FlagRegistry) {
        for manager in self.managers.read().expect("region container").values() {
            if let Err(err) = manager.load(flags) {
                crate::world_guard::log_warning(&format!(
                    "Failed to reload regions for '{}': {err}",
                    manager.name()
                ));
            }
        }
    }

    /// Save every world's regions.
    pub fn save_all(&self) {
        for manager in self.managers.read().expect("region container").values() {
            if let Err(err) = manager.save() {
                crate::world_guard::log_warning(&format!(
                    "Failed to save regions for '{}': {err}",
                    manager.name()
                ));
            }
        }
    }

    /// Create a query bound to this container.
    pub fn create_query(self: &Arc<Self>) -> RegionQuery {
        RegionQuery {
            container: self.clone(),
        }
    }
}

/// Answers "which flags apply at this location".
///
/// Port of `RegionQuery`.
#[derive(Clone, Debug)]
pub struct RegionQuery {
    container: Arc<RegionContainer>,
}

impl RegionQuery {
    pub fn new(container: Arc<RegionContainer>) -> Self {
        Self { container }
    }

    /// The applicable region set at `location`.
    ///
    /// Port of `RegionQuery#getApplicableRegions`, including the three
    /// synthetic outcomes: region support disabled, region data missing, and
    /// a real query.
    ///
    /// The world configuration is supplied by the caller rather than looked up
    /// globally, so the core keeps no hidden state.
    pub fn applicable_regions(
        &self,
        location: &Location,
        option: QueryOption,
        world_config: &crate::config::WorldConfiguration,
    ) -> Box<dyn ApplicableRegionSet> {
        if world_config.load_error.is_some() {
            return Box::new(FailedLoadRegionSet::instance());
        }
        if !world_config.use_regions {
            return Box::new(PermissiveRegionSet::instance());
        }
        let Some(manager) = self.container.get(&location.extent) else {
            return Box::new(FailedLoadRegionSet::instance());
        };

        let regions = manager.query_contains_inner(location, option, false);
        let global = manager.global();
        Box::new(RegionResultSet::from_sorted_list(regions, global))
    }

    /// Whether `player` may build at `location`.
    ///
    /// Port of `RegionQuery#testBuild`. Java's legacy rules let other flags
    /// override `build` but not vice versa; the extra flags are combined into
    /// the deny check.
    pub fn test_build(
        &self,
        location: &Location,
        player: &dyn LocalPlayer,
        extra: &[Arc<dyn Flag>],
        world_config: &crate::config::WorldConfiguration,
    ) -> bool {
        let subject = crate::protection::association::subject(player);
        self.test_build_with(location, &subject, extra, world_config)
    }

    /// [`Self::test_build`] for any associable, such as a non-player cause.
    ///
    /// Java's `testBuild(Location, RegionAssociable, StateFlag...)`.
    pub fn test_build_with(
        &self,
        location: &Location,
        subject: &dyn RegionAssociable,
        extra: &[Arc<dyn Flag>],
        world_config: &crate::config::WorldConfiguration,
    ) -> bool {
        let set = self.applicable_regions(location, QueryOption::ComputeParents, world_config);
        build_allowed(set.as_ref(), subject, extra)
    }
}

/// The `testBuild` combination over an already resolved region set.
pub fn build_allowed(
    set: &dyn ApplicableRegionSet,
    subject: &dyn RegionAssociable,
    extra: &[Arc<dyn Flag>],
) -> bool {
    let build = set.query_state(
        Some(subject),
        std::slice::from_ref(&crate::protection::flags::builtin::BUILD),
    );
    if extra.is_empty() {
        return crate::protection::flags::value::State::test(&[build]);
    }
    crate::protection::flags::value::State::test(&[
        crate::protection::flags::value::State::deny_to_none(build),
        set.query_state(Some(subject), extra),
    ])
}

impl std::fmt::Debug for QueryCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let entries = self.entries.read().map(|e| e.len()).unwrap_or_default();
        f.debug_struct("QueryCache")
            .field("entries", &entries)
            .finish()
    }
}

/// A short-lived cache of region queries.
///
/// Port of `QueryCache`. WorldGuard invalidates the whole cache every two
/// ticks; the same cadence is used here so a cached set is never more than one
/// tick stale beyond the change itself.
#[derive(Default)]
pub struct QueryCache {
    entries: RwLock<HashMap<CacheKey, Arc<dyn ApplicableRegionSet>>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    world: String,
    position: crate::util::vector::BlockVector3,
}

impl QueryCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Cached applicable regions for a location.
    pub fn get(
        &self,
        manager: &RegionManager,
        location: &Location,
        option: QueryOption,
    ) -> Arc<dyn ApplicableRegionSet> {
        let key = CacheKey {
            world: manager.name().to_string(),
            position: location.to_block_point(),
        };

        if let Some(cached) = self.entries.read().expect("query cache").get(&key) {
            return cached.clone();
        }

        let global = manager.global();
        let regions = manager.query_contains_inner(location, option, false);
        let set: Arc<dyn ApplicableRegionSet> =
            Arc::new(RegionResultSet::from_sorted_list(regions, global));

        self.entries
            .write()
            .expect("query cache")
            .insert(key, set.clone());
        set
    }

    /// Drop every cached entry, as the two-tick invalidation timer does.
    pub fn invalidate_all(&self) {
        self.entries.write().expect("query cache").clear();
    }
}

// ---------------------------------------------------------------------------
// YAML region persistence
// ---------------------------------------------------------------------------

/// The header written at the top of every `regions.yml`.
pub const REGIONS_FILE_HEADER: &str = "\
#
# WorldGuard regions file
#
# WARNING: THIS FILE IS AUTOMATICALLY GENERATED. If you modify this file by
# hand, be aware that A SINGLE MISTYPED CHARACTER CAN CORRUPT THE FILE. If
# WorldGuard is unable to parse the file, your regions will FAIL TO LOAD and
# the contents of this file will reset. Please use a YAML validator such as
# http://yaml-online-parser.appspot.com (for smaller files).
#
# REMEMBER TO KEEP PERIODICAL BACKUPS.
#";

/// `regions.yml` for one world.
///
/// Port of `YamlRegionFile`. The save path writes `<file>.tmp` and renames it,
/// as Java does, and is serialised against a lock so two saves cannot
/// interleave.
#[derive(Debug)]
pub struct YamlRegionDatabase {
    path: PathBuf,
    /// The registry flag values are marshalled against.
    ///
    /// Java reaches this through the `WorldGuard` singleton; the database
    /// holds it directly so saving works for any registry the caller built.
    flags: std::sync::Arc<crate::protection::flags::registry::SimpleFlagRegistry>,
    save_lock: std::sync::Mutex<()>,
}

impl YamlRegionDatabase {
    /// Create a database that marshals against `flags`.
    pub fn new(
        path: impl Into<PathBuf>,
        flags: std::sync::Arc<crate::protection::flags::registry::SimpleFlagRegistry>,
    ) -> Self {
        Self {
            path: path.into(),
            flags,
            save_lock: std::sync::Mutex::new(()),
        }
    }

    /// The file this database reads and writes.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn processor(&self) -> YamlProcessor {
        let mut processor = YamlProcessor::new(self.path.clone(), false, YamlFormat::Compact);
        processor.set_header(REGIONS_FILE_HEADER);
        processor
    }
}

/// Marshal a region into the `regions.yml` shape.
///
/// Port of `YamlRegionFile`'s per-region node construction: `type` plus
/// geometry, then `priority`, `flags`, `owners`, `members` and an optional
/// `parent`.
fn marshal_region(
    region: &Arc<ProtectedRegion>,
    flags: &dyn FlagRegistry,
) -> Result<Value, StorageError> {
    let mut node = BTreeMap::new();
    node.insert(
        "type".to_string(),
        Value::Str(region.region_type().file_name().to_string()),
    );

    let min = region.minimum_point();
    let max = region.maximum_point();
    match region.region_type() {
        RegionType::Cuboid => {
            node.insert(
                "min".to_string(),
                Value::map([
                    ("x", Value::Int(i64::from(min.x))),
                    ("y", Value::Int(i64::from(min.y))),
                    ("z", Value::Int(i64::from(min.z))),
                ]),
            );
            node.insert(
                "max".to_string(),
                Value::map([
                    ("x", Value::Int(i64::from(max.x))),
                    ("y", Value::Int(i64::from(max.y))),
                    ("z", Value::Int(i64::from(max.z))),
                ]),
            );
        }
        RegionType::Polygonal => {
            node.insert("min-y".to_string(), Value::Int(i64::from(min.y)));
            node.insert("max-y".to_string(), Value::Int(i64::from(max.y)));
            node.insert(
                "points".to_string(),
                Value::Seq(
                    region
                        .points()
                        .into_iter()
                        .map(|p| {
                            Value::map([
                                ("x", Value::Int(i64::from(p.x))),
                                ("z", Value::Int(i64::from(p.z))),
                            ])
                        })
                        .collect(),
                ),
            );
        }
        RegionType::Global => {}
    }

    node.insert(
        "priority".to_string(),
        Value::Int(i64::from(region.priority())),
    );

    let mut flag_values = BTreeMap::new();
    for (name, value) in region.flags() {
        // Group companions are stored on regions but deliberately not registered.
        // Java retains their flag handles in the map; our name-keyed map must
        // resolve the companion through its parent before marshalling it.
        let Some(flag) = flags
            .get(&name)
            .or_else(|| flags.get(name.strip_suffix("-group")?)?.region_group_flag())
        else {
            continue;
        };
        flag_values.insert(name, flag.marshal(&value));
    }
    node.insert("flags".to_string(), Value::Map(flag_values));

    if let Some(domain) = marshal_domain(&region.owners()) {
        node.insert("owners".to_string(), domain);
    }
    if let Some(domain) = marshal_domain(&region.members()) {
        node.insert("members".to_string(), domain);
    }
    if let Some(parent) = region.parent_id() {
        node.insert("parent".to_string(), Value::Str(parent));
    }

    Ok(Value::Map(node))
}

/// Serialise a domain, omitting the key entirely when empty.
fn marshal_domain(domain: &crate::domains::DefaultDomain) -> Option<Value> {
    let mut node = BTreeMap::new();
    if !domain.players().is_empty() {
        node.insert("players".to_string(), Value::seq(domain.players()));
    }
    if !domain.unique_ids().is_empty() {
        node.insert(
            "unique-ids".to_string(),
            Value::Seq(
                domain
                    .unique_ids()
                    .iter()
                    .map(|id| Value::Str(id.to_string()))
                    .collect(),
            ),
        );
    }
    if !domain.groups().is_empty() {
        node.insert("groups".to_string(), Value::seq(domain.groups()));
    }
    if node.is_empty() {
        None
    } else {
        Some(Value::Map(node))
    }
}

/// Read a domain, matching `parseDomain`'s keys and its empty-name skip.
fn unmarshal_domain(value: Option<&Value>) -> crate::domains::DefaultDomain {
    let mut domain = crate::domains::DefaultDomain::new();
    let Some(node) = value else {
        return domain;
    };

    if let Some(items) = node.get("players").and_then(Value::as_seq) {
        for item in items {
            let name = item.as_str().unwrap_or_default();
            if !name.is_empty() {
                domain.add_player_name(name);
            }
        }
    }
    if let Some(items) = node.get("unique-ids").and_then(Value::as_seq) {
        for item in items {
            let text = item.as_str().unwrap_or_default();
            match uuid::Uuid::parse_str(text) {
                Ok(id) => domain.add_player_uuid(id),
                Err(_) => {
                    crate::world_guard::log_warning(&format!("Failed to parse UUID '{text}'"))
                }
            }
        }
    }
    if let Some(items) = node.get("groups").and_then(Value::as_seq) {
        for item in items {
            let name = item.as_str().unwrap_or_default();
            if !name.is_empty() {
                domain.add_group(name);
            }
        }
    }
    domain
}

impl RegionDatabase for YamlRegionDatabase {
    fn name(&self) -> String {
        "YAML".to_string()
    }

    fn load_all(
        &self,
        flags: &dyn FlagRegistry,
    ) -> Result<Vec<Arc<ProtectedRegion>>, StorageError> {
        let mut processor = self.processor();
        if let Err(err) = processor.load_existing() {
            // A missing file is not an error: the world simply has no regions.
            if matches!(&err, crate::yaml::LoadError::Io(source) if source.kind() == std::io::ErrorKind::NotFound)
            {
                return Ok(Vec::new());
            }
            return Err(match err {
                crate::yaml::LoadError::Io(source) => StorageError::Io {
                    path: self.path.clone(),
                    source,
                },
                crate::yaml::LoadError::Parse(err) => StorageError::Parse {
                    path: self.path.clone(),
                    message: err.to_string(),
                },
            });
        }

        if processor
            .get_property("regions")
            .is_none_or(|value| value.as_map().is_none())
        {
            return Err(StorageError::Parse {
                path: self.path.clone(),
                message: "An existing region file must contain a 'regions' mapping".into(),
            });
        }
        let region_data = processor.get_nodes("regions");
        let mut loaded: Vec<Arc<ProtectedRegion>> = Vec::new();
        let mut pending: Vec<(String, String)> = Vec::new();

        for (id, node) in region_data {
            let kind = match node.get("type").and_then(Value::as_str) {
                Some(kind) => kind,
                None => {
                    return Err(StorageError::Parse {
                        path: self.path.clone(),
                        message: format!("Missing type for region '{id}'"),
                    });
                }
            };

            let result = match kind {
                "cuboid" => match (node.get("min"), node.get("max")) {
                    (Some(min), Some(max)) => {
                        let (a, b) = (read_vector(min), read_vector(max));
                        match (a, b) {
                            (Some(a), Some(b)) => ProtectedRegion::cuboid(
                                id,
                                a.min_components(&b),
                                a.max_components(&b),
                            )
                            .ok(),
                            _ => {
                                crate::world_guard::log_warning(&format!(
                                    "Unexpected NullPointerException encountered during parsing for the region '{id}'!"
                                ));
                                None
                            }
                        }
                    }
                    _ => {
                        crate::world_guard::log_warning(&format!(
                            "Unexpected NullPointerException encountered during parsing for the region '{id}'!"
                        ));
                        None
                    }
                },
                "poly2d" => {
                    let min_y = node.get("min-y").and_then(Value::as_i64);
                    let max_y = node.get("max-y").and_then(Value::as_i64);
                    let points: Vec<BlockVector2> = node
                        .get("points")
                        .and_then(Value::as_seq)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|item| {
                                    let x = item.get("x").and_then(Value::as_i64)?;
                                    let z = item.get("z").and_then(Value::as_i64)?;
                                    Some(BlockVector2::new(x as i32, z as i32))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    match (min_y, max_y) {
                        (Some(min_y), Some(max_y)) => {
                            ProtectedRegion::polygonal(id, points, min_y as i32, max_y as i32).ok()
                        }
                        _ => {
                            crate::world_guard::log_warning(&format!(
                                "Unexpected NullPointerException encountered during parsing for the region '{id}'!"
                            ));
                            None
                        }
                    }
                }
                "global" => ProtectedRegion::global(id).ok(),
                other => {
                    crate::world_guard::log_warning(&format!(
                        "Unknown region type for region '{id}': {other}"
                    ));
                    None
                }
            };

            let Some(region) = result else {
                return Err(StorageError::Parse {
                    path: self.path.clone(),
                    message: format!("Invalid geometry or type for region '{id}'"),
                });
            };

            if let Some(priority) = node.get("priority").and_then(Value::as_i64) {
                region.set_priority(priority as i32);
            }

            if let Some(flag_node) = node.get("flags") {
                let raw = flag_node.as_map().ok_or_else(|| StorageError::Parse {
                    path: self.path.clone(),
                    message: format!("Flags for region '{id}' must be a mapping"),
                })?;
                let raw: BTreeMap<String, Value> =
                    raw.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                let parsed =
                    flags
                        .unmarshal_checked(&raw, true)
                        .map_err(|message| StorageError::Parse {
                            path: self.path.clone(),
                            message: format!("Region '{id}': {message}"),
                        })?;
                for (flag, value) in parsed {
                    region.set_flag(&flag, Some(value));
                }
            }

            region.set_owners(&unmarshal_domain(node.get("owners")));
            region.set_members(&unmarshal_domain(node.get("members")));

            if let Some(parent) = node.get("parent").and_then(Value::as_str) {
                pending.push((region.id().to_string(), parent.to_string()));
            }

            // Loaded regions are clean.
            let _ = dirty_of(&region);
            loaded.push(region);
        }

        // Re-link parents now that every region exists.
        let by_id: BTreeMap<String, Arc<ProtectedRegion>> = loaded
            .iter()
            .map(|r| (r.id().to_string(), r.clone()))
            .collect();
        for (id, parent_id) in pending {
            let Some(parent) = by_id.get(&crate::util::normalize(&parent_id)) else {
                return Err(StorageError::Parse {
                    path: self.path.clone(),
                    message: format!("Unknown parent '{parent_id}' for region '{id}'"),
                });
            };
            let Some(region) = by_id.get(&id) else {
                continue;
            };
            if region.set_parent(Some(parent)).is_err() {
                return Err(StorageError::Parse {
                    path: self.path.clone(),
                    message: format!("Circular parent '{parent_id}' for region '{id}'"),
                });
            }
        }

        for region in &loaded {
            region.clear_dirty();
        }

        Ok(loaded)
    }

    fn save_all(&self, regions: &[Arc<ProtectedRegion>]) -> Result<(), StorageError> {
        // Java synchronises on the class so two saves cannot interleave, then
        // writes a temporary file and renames it into place.
        let _guard = self.save_lock.lock().expect("region save lock");

        let mut regions_node: BTreeMap<String, Value> = BTreeMap::new();
        for region in regions {
            regions_node.insert(
                region.id().to_string(),
                marshal_region(region, self.flags.as_ref())?,
            );
        }

        let root = Value::map([("regions", Value::Map(regions_node))]);
        let body = crate::yaml::emit::to_string(&root, YamlFormat::Compact);
        let mut text = String::new();
        text.push_str(REGIONS_FILE_HEADER);
        text.push('\n');
        text.push_str(&body);

        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| StorageError::Io {
                path: self.path.clone(),
                source,
            })?;
        }

        let temp = self.path.with_extension("yml.tmp");
        std::fs::write(&temp, text.as_bytes()).map_err(|source| StorageError::Io {
            path: temp.clone(),
            source,
        })?;
        std::fs::rename(&temp, &self.path).map_err(|source| StorageError::Io {
            path: self.path.clone(),
            source,
        })?;

        // Persisted regions are clean. A region is behind `Arc`, so the dirty
        // bit is cleared through `interior mutability` on the region itself;
        // `ChangeTracked::set_dirty` takes `&mut self`, so this goes through
        // the same lock the mutation paths use.
        for region in regions {
            region.clear_dirty();
        }

        Ok(())
    }
}

/// Read the `x`/`y`/`z` triple from a `min:`/`max:` node.
fn read_vector(value: &Value) -> Option<crate::util::vector::BlockVector3> {
    let x = value.get("x")?.as_f64()?;
    let y = value.get("y")?.as_f64()?;
    let z = value.get("z")?.as_f64()?;
    Some(crate::util::vector::BlockVector3::new(
        x.floor() as i32,
        y.floor() as i32,
        z.floor() as i32,
    ))
}

/// Whether a freshly loaded region still reports as dirty.
///
/// Regions are built dirty; a load that succeeds should leave them clean so
/// the manager does not immediately re-save. This is the check that documents
/// that intent; the actual clear happens in `save_all`.
fn dirty_of(region: &Arc<ProtectedRegion>) -> bool {
    region.is_dirty()
}

/// A driver that maps world names to region databases.
///
/// Port of `DirectoryYamlDriver`.
#[derive(Debug)]
pub struct DirectoryYamlDriver {
    root: PathBuf,
    filename: String,
    flags: std::sync::Arc<crate::protection::flags::registry::SimpleFlagRegistry>,
}

impl DirectoryYamlDriver {
    /// Create a driver whose databases marshal against `flags`.
    pub fn new(
        root: impl Into<PathBuf>,
        filename: impl Into<String>,
        flags: std::sync::Arc<crate::protection::flags::registry::SimpleFlagRegistry>,
    ) -> Self {
        Self {
            root: root.into(),
            filename: filename.into(),
            flags,
        }
    }

    /// The store for one world.
    pub fn get(&self, world: &str) -> Arc<YamlRegionDatabase> {
        Arc::new(YamlRegionDatabase::new(
            self.root.join(world).join(&self.filename),
            self.flags.clone(),
        ))
    }

    /// Every world that has a `regions.yml`.
    pub fn get_all(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut worlds = Vec::new();
        for entry in entries.flatten() {
            let candidate = entry.path().join(&self.filename);
            if candidate.is_file()
                && let Some(name) = entry.file_name().to_str()
            {
                worlds.push(name.to_string());
            }
        }
        worlds.sort();
        worlds
    }
}

/// Whether `regions` contains `region`, used by tests and by the parent walk.
pub fn contains_region(regions: &[Arc<ProtectedRegion>], region: &Arc<ProtectedRegion>) -> bool {
    regions
        .iter()
        .any(|candidate| Arc::ptr_eq(candidate, region))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protection::flags::builtin::{BLOCK_BREAK, BUILD, PASSTHROUGH, PVP};
    use crate::protection::flags::registry::SimpleFlagRegistry;
    use crate::protection::flags::value::{FlagValue, State};
    use crate::util::vector::BlockVector3;

    #[test]
    fn replacing_geometry_reindexes_and_preserves_relationships() {
        let dir = temp_dir("replace-geometry");
        let manager = RegionManager::new("world", driver(&dir).get("world"));
        let parent = cube(
            "parent",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        );
        parent.set_priority(7);
        parent.set_flag(&PVP, Some(FlagValue::State(State::Deny)));
        let child = cube(
            "child",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(1, 1, 1),
        );
        child.set_parent(Some(&parent)).unwrap();
        manager.add(parent);
        manager.add(child.clone());
        for (min, max, present, absent) in [
            (0, 40, 32, 50),
            (100, 110, 105, 32),
            (-10000, 10000, 9000, 11000),
            (200, 210, 205, 9000),
        ] {
            let replacement = cube(
                "parent",
                BlockVector3::new(min, 0, min),
                BlockVector3::new(max, 10, max),
            );
            let replacement = manager.replace_geometry(replacement).unwrap();
            assert_eq!(replacement.priority(), 7);
            assert_eq!(replacement.flag(&PVP), Some(FlagValue::State(State::Deny)));
            assert!(Arc::ptr_eq(&child.parent().unwrap(), &replacement));
            let query = |x| {
                manager
                    .query_contains(
                        &Location::new("world", x as f64, 5.0, x as f64),
                        QueryOption::None,
                    )
                    .iter()
                    .any(|r| r.id() == "parent")
            };
            assert!(query(present));
            assert!(!query(absent));
        }
        let poly = ProtectedRegion::polygonal(
            "parent",
            vec![
                BlockVector2::new(100, 100),
                BlockVector2::new(110, 100),
                BlockVector2::new(110, 110),
                BlockVector2::new(100, 110),
            ],
            20,
            30,
        )
        .unwrap();
        manager.replace_geometry(poly).unwrap();
        manager.save().unwrap();
        let loaded = RegionManager::new("world", driver(&dir).get("world"));
        loaded.load(&registry()).unwrap();
        assert!(
            loaded
                .get("parent")
                .unwrap()
                .contains(BlockVector3::new(105, 25, 105))
        );
        assert!(Arc::ptr_eq(
            &loaded.get("child").unwrap().parent().unwrap(),
            &loaded.get("parent").unwrap()
        ));
    }

    #[test]
    fn failed_load_is_not_published_and_dirty_reload_is_refused() {
        let dir = temp_dir("failed-load");
        let db = driver(&dir).get("world");
        std::fs::create_dir_all(db.path().parent().unwrap()).unwrap();
        std::fs::write(db.path(), "regions: [bad").unwrap();
        let container = Arc::new(RegionContainer::new());
        assert!(
            container
                .load_checked("world", db.clone(), &registry())
                .is_err()
        );
        assert!(container.get("world").is_none());
        let set = container.create_query().applicable_regions(
            &Location::new("world", 0., 0., 0.),
            QueryOption::None,
            &config(),
        );
        assert_eq!(
            set.query_value(None, &PVP),
            Some(FlagValue::State(State::Deny))
        );
        assert_eq!(std::fs::read_to_string(db.path()).unwrap(), "regions: [bad");
        let manager = Arc::new(RegionManager::new("world", db));
        manager.add(cube(
            "kept",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(1, 1, 1),
        ));
        container.put(manager.clone());
        assert!(manager.load(&registry()).is_err());
        assert!(manager.get("kept").is_some());
        assert!(manager.load_discarding_changes(&registry()).is_err());
        assert!(manager.get("kept").is_some());
    }

    fn temp_dir(name: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!("wg-regions-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn registry() -> SimpleFlagRegistry {
        let registry = SimpleFlagRegistry::new();
        crate::protection::flags::builtin::register_all(&registry);
        registry
    }

    /// A driver backed by a fresh registry, matching the one the manager loads.
    fn driver(dir: &Path) -> DirectoryYamlDriver {
        DirectoryYamlDriver::new(dir, "regions.yml", std::sync::Arc::new(registry()))
    }

    /// A player for the tests below, which only need a name and a uuid.
    ///
    /// Each test module in this crate defines its own, because `LocalPlayer` has thirty-odd
    /// methods and a shared `#[cfg(test)]` fixture would mean every module that does not
    /// need one still pays to compile it.
    struct TestPlayer {
        name: String,
        id: uuid::Uuid,
    }

    impl std::fmt::Debug for TestPlayer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.name)
        }
    }

    impl TestPlayer {
        fn new(name: &str) -> Self {
            Self {
                name: name.to_string(),
                // Distinct per player, so a domain holding one player's uuid cannot match
                // another. Name matching is what these tests exercise.
                id: uuid::Uuid::from_u128(
                    u128::from(name.bytes().fold(0u64, |acc, b| acc * 31 + u64::from(b))) + 1,
                ),
            }
        }
    }

    impl LocalPlayer for TestPlayer {
        fn name(&self) -> String {
            self.name.clone()
        }
        fn unique_id(&self) -> uuid::Uuid {
            self.id
        }
        fn world_name(&self) -> String {
            "world".into()
        }
        fn location(&self) -> crate::util::locations::Location {
            crate::util::locations::Location::new("world", 0.0, 0.0, 0.0)
        }
        fn has_permission(&self, _p: &str) -> bool {
            false
        }
        fn has_group(&self, _g: &str) -> bool {
            false
        }
        fn kick(&self, _m: &str) {}
        fn ban(&self, _m: &str) {}
        fn health(&self) -> f64 {
            20.0
        }
        fn set_health(&self, _h: f64) {}
        fn max_health(&self) -> f64 {
            20.0
        }
        fn food_level(&self) -> i32 {
            20
        }
        fn set_food_level(&self, _l: i32) {}
        fn saturation(&self) -> f64 {
            5.0
        }
        fn set_saturation(&self, _s: f64) {}
        fn exhaustion(&self) -> f64 {
            0.0
        }
        fn set_exhaustion(&self, _e: f64) {}
        fn game_mode(&self) -> crate::local_player::GameMode {
            crate::local_player::GameMode::Survival
        }
        fn set_game_mode(&self, _m: crate::local_player::GameMode) {}
        fn fire_ticks(&self) -> i32 {
            0
        }
        fn set_fire_ticks(&self, _t: i32) {}
        fn reset_fall_distance(&self) {}
        fn player_weather(&self) -> crate::local_player::WeatherType {
            crate::local_player::WeatherType::Clear
        }
        fn set_player_weather(&self, _w: crate::local_player::WeatherType) {}
        fn reset_player_weather(&self) {}
        fn is_player_time_relative(&self) -> bool {
            false
        }
        fn player_time_offset(&self) -> i64 {
            0
        }
        fn set_player_time(&self, _t: i64, _r: bool) {}
        fn reset_player_time(&self) {}
        fn teleport(
            &self,
            _l: &crate::util::locations::Location,
            _s: Option<&str>,
            _f: Option<&str>,
        ) {
        }
        fn print_raw(&self, _m: &str) {}
        fn print_component(&self, _c: &crate::text::TextComponent) {}
        fn print_debug(&self, _m: &str) {}
        fn print_info(&self, _m: &str) {}
        fn print_warning(&self, _m: &str) {}
        fn print_error(&self, _m: &str) {}
        fn send_title(&self, _t: &str, _s: Option<&str>) {}
    }
    /// A configuration with the documented defaults, which is all the query needs.
    fn config() -> crate::config::WorldConfiguration {
        crate::config::WorldConfiguration::new("world", &temp_dir("config"))
    }
    fn cube(id: &str, min: BlockVector3, max: BlockVector3) -> Arc<ProtectedRegion> {
        ProtectedRegion::cuboid(id, min, max).unwrap()
    }

    #[test]
    fn query_intersecting_finds_the_regions_a_claim_would_land_on() {
        let dir = temp_dir("intersect");
        let database = driver(&dir).get("world");
        let manager = RegionManager::new("world", database);

        manager.add(cube(
            "left",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        ));
        manager.add(cube(
            "far",
            BlockVector3::new(100, 0, 100),
            BlockVector3::new(110, 10, 110),
        ));

        let claim = cube(
            "claim",
            BlockVector3::new(5, 5, 5),
            BlockVector3::new(50, 5, 50),
        );
        let found = manager.query_intersecting(&claim, QueryOption::None);
        assert_eq!(found.len(), 1, "only `left` overlaps the claim");
        assert_eq!(found[0].id(), "left");
    }

    #[test]
    fn a_claim_in_open_land_overlaps_nothing() {
        let dir = temp_dir("intersect-open");
        let database = driver(&dir).get("world");
        let manager = RegionManager::new("world", database);
        manager.add(cube(
            "elsewhere",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        ));
        manager.add(ProtectedRegion::global("__global__").unwrap());

        let claim = cube(
            "claim",
            BlockVector3::new(500, 5, 500),
            BlockVector3::new(510, 5, 510),
        );
        let found = manager.query_intersecting(&claim, QueryOption::None);
        assert!(
            found.is_empty(),
            "the global region must not count as an overlap: {found:?}"
        );
    }

    #[test]
    fn an_oversized_region_still_turns_up_in_an_overlap_query() {
        // The index keeps a region too large to bucket in a separate list, so an overlap
        // query that went through the index would miss it. `/rg claim` would then let a
        // player build a region entirely inside somebody else's.
        let dir = temp_dir("intersect-big");
        let database = driver(&dir).get("world");
        let manager = RegionManager::new("world", database);

        let far = 1_000_000;
        manager.add(cube(
            "continent",
            BlockVector3::new(-far, 0, -far),
            BlockVector3::new(far, 200, far),
        ));
        let claim = cube(
            "claim",
            BlockVector3::new(0, 5, 0),
            BlockVector3::new(10, 5, 10),
        );
        let found = manager.query_intersecting(&claim, QueryOption::None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id(), "continent");
    }

    #[test]
    fn query_intersecting_with_compute_parents_adds_the_ancestors() {
        let dir = temp_dir("intersect-parents");
        let database = driver(&dir).get("world");
        let manager = RegionManager::new("world", database);

        let parent = cube(
            "parent",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(100, 100, 100),
        );
        let child = cube(
            "child",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        );
        child.set_parent(Some(&parent)).expect("not circular");
        manager.add(parent.clone());
        manager.add(child);

        // The claim lands on the child, which is not itself stored anywhere the claim can
        // collide with, so only its parent comes back.
        let claim = cube(
            "claim",
            BlockVector3::new(5, 5, 5),
            BlockVector3::new(6, 6, 6),
        );
        let found = manager.query_intersecting(&claim, QueryOption::ComputeParents);
        assert!(
            found.iter().any(|region| region.id() == "parent"),
            "the ancestor must be included: {found:?}"
        );
    }

    #[test]
    fn count_owned_by_counts_owners_and_not_members() {
        let dir = temp_dir("owned-count");
        let database = driver(&dir).get("world");
        let manager = RegionManager::new("world", database);

        let steve = TestPlayer::new("Steve");
        let alex = TestPlayer::new("Alex");

        let first = cube(
            "first",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(9, 9, 9),
        );
        first.update_owners(|owners| owners.add_player_name("Steve"));
        let second = cube(
            "second",
            BlockVector3::new(20, 0, 20),
            BlockVector3::new(29, 9, 29),
        );
        second.update_owners(|owners| owners.add_player_name("Steve"));
        // Membership must not count: Java asks `getOwners().contains(player)`.
        let third = cube(
            "third",
            BlockVector3::new(40, 0, 40),
            BlockVector3::new(49, 9, 49),
        );
        third.update_members(|members| members.add_player_name("Steve"));
        // And the global region, whose owners are everyone, must not push Steve over.
        manager.add(ProtectedRegion::global("__global__").unwrap());

        manager.add(first);
        manager.add(second);
        manager.add(third);

        assert_eq!(manager.count_owned_by(&steve), 2);
        assert_eq!(manager.count_owned_by(&alex), 0);
    }

    #[test]
    fn count_owned_by_ignores_inherited_ownership() {
        // `RegionManager#getRegionCountOfPlayer` asks
        // `test.getOwners().contains(player)`, which does NOT walk the parent
        // chain. `/rg claim` compares this count against
        // `max-region-count-per-player` (default 7), so counting inherited
        // ownership refuses a claim WorldGuard would allow.
        let dir = temp_dir("owned-count-inherited");
        let database = driver(&dir).get("world");
        let manager = RegionManager::new("world", database);

        let steve = TestPlayer::new("Steve");
        let alice = TestPlayer::new("Alice");

        let parent = cube(
            "parent",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(20, 20, 20),
        );
        parent.update_owners(|owners| owners.add_player_name("Steve"));

        // A child owned by somebody else, which Steve owns only through `parent`.
        let child = cube(
            "child",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(5, 5, 5),
        );
        child.update_owners(|owners| owners.add_player_name("Alice"));
        child.set_parent(Some(&parent)).unwrap();

        let unrelated = cube(
            "unrelated",
            BlockVector3::new(40, 0, 40),
            BlockVector3::new(49, 9, 49),
        );
        unrelated.update_owners(|owners| owners.add_player_name("Steve"));

        manager.add(parent);
        manager.add(child);
        manager.add(unrelated);

        // Steve owns `parent` and `unrelated`, not `child`.
        assert_eq!(manager.count_owned_by(&steve), 2);
        assert_eq!(manager.count_owned_by(&alice), 1);
    }

    #[test]
    fn manager_add_get_remove() {
        let dir = temp_dir("crud");
        let database = driver(&dir).get("world");
        let manager = RegionManager::new("world", database);

        let region = cube(
            "spawn",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        );
        assert!(manager.add(region.clone()));
        assert!(!manager.add(region.clone()));
        assert_eq!(manager.size(), 1);
        assert!(manager.get("SPAWN").is_some());
        assert!(manager.get("spawn").is_some());
        assert!(manager.remove("spawn").is_some());
        assert_eq!(manager.size(), 0);
    }

    #[test]
    fn query_contains_finds_regions_and_the_global_one() {
        let dir = temp_dir("query");
        let database = driver(&dir).get("world");
        let manager = RegionManager::new("world", database);

        manager.add(cube(
            "inner",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        ));
        manager.add(cube(
            "outer",
            BlockVector3::new(100, 0, 100),
            BlockVector3::new(110, 10, 110),
        ));
        manager.add(ProtectedRegion::global("__global__").unwrap());

        let inside = Location::new("world", 5.0, 5.0, 5.0);
        let found = manager.query_contains(&inside, QueryOption::None);
        assert_eq!(found.len(), 2);
        assert!(contains_region(&found, &manager.get("inner").unwrap()));
        assert!(contains_region(&found, &manager.get("__global__").unwrap()));

        let outside = Location::new("world", 500.0, 5.0, 500.0);
        let found = manager.query_contains(&outside, QueryOption::None);
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn compute_parents_includes_ancestors() {
        let dir = temp_dir("parents");
        let database = driver(&dir).get("world");
        let manager = RegionManager::new("world", database);

        let parent = cube(
            "parent",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(20, 20, 20),
        );
        manager.add(parent.clone());
        let child = cube(
            "child",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(5, 5, 5),
        );
        child.set_parent(Some(&parent)).unwrap();
        manager.add(child);

        let found = manager.query_contains(
            &Location::new("world", 1.0, 1.0, 1.0),
            QueryOption::ComputeParents,
        );
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn save_and_load_round_trip_preserves_everything() {
        let dir = temp_dir("roundtrip");
        let driver = driver(&dir);
        let flags = registry();

        let manager = RegionManager::new("world", driver.get("world"));
        let region = cube(
            "spawn",
            BlockVector3::new(-10, 0, -10),
            BlockVector3::new(10, 255, 10),
        );
        region.set_priority(7);
        region.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Deny)));
        region.set_flag(&PASSTHROUGH, Some(FlagValue::State(State::Allow)));
        region.update_owners(|d| {
            d.add_player_name("Steve");
            d.add_player_uuid(uuid::Uuid::from_u128(9));
            d.add_group("builders");
        });
        manager.add(region);

        let poly = ProtectedRegion::polygonal(
            "poly",
            vec![
                BlockVector2::new(0, 0),
                BlockVector2::new(10, 0),
                BlockVector2::new(10, 10),
                BlockVector2::new(0, 10),
            ],
            -64,
            319,
        )
        .unwrap();
        poly.set_flag(&PVP, Some(FlagValue::State(State::Deny)));
        manager.add(poly);

        manager.save().expect("save");

        let reloaded = RegionManager::new("world", driver.get("world"));
        reloaded.load(&flags).expect("load");
        assert_eq!(reloaded.size(), 2);

        let spawn = reloaded.get("spawn").expect("spawn region");
        assert_eq!(spawn.priority(), 7);
        assert_eq!(
            spawn.flag(&BLOCK_BREAK),
            Some(FlagValue::State(State::Deny))
        );
        assert_eq!(
            spawn.flag(&PASSTHROUGH),
            Some(FlagValue::State(State::Allow))
        );
        assert!(spawn.owners().contains_name("steve"));
        assert!(spawn.owners().contains_uuid(uuid::Uuid::from_u128(9)));
        assert!(spawn.owners().groups().contains("builders"));

        let poly = reloaded.get("poly").expect("poly region");
        assert_eq!(poly.region_type(), RegionType::Polygonal);
        assert_eq!(poly.points().len(), 4);
        assert_eq!(poly.flag(&PVP), Some(FlagValue::State(State::Deny)));
    }

    #[test]
    fn global_region_round_trips() {
        let dir = temp_dir("global");
        let driver = driver(&dir);
        let flags = registry();

        let manager = RegionManager::new("world", driver.get("world"));
        let global = ProtectedRegion::global("__global__").unwrap();
        global.set_flag(&BUILD, Some(FlagValue::State(State::Deny)));
        manager.add(global);
        manager.save().expect("save");

        let reloaded = RegionManager::new("world", driver.get("world"));
        reloaded.load(&flags).expect("load");
        let global = reloaded.get("__global__").expect("global");
        assert_eq!(global.region_type(), RegionType::Global);
        assert_eq!(global.flag(&BUILD), Some(FlagValue::State(State::Deny)));
    }

    #[test]
    fn companion_group_flags_survive_save_and_reload() {
        use crate::protection::flags::value::RegionGroup;
        let dir = temp_dir("companion-group");
        let flags = Arc::new(registry());
        let driver = DirectoryYamlDriver::new(&dir, "regions.yml", flags.clone());
        let manager = RegionManager::new("world", driver.get("world"));
        let region = ProtectedRegion::global("__global__").unwrap();
        let group = BLOCK_BREAK.region_group_flag().unwrap();
        region.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Deny)));
        region.set_flag(
            &group,
            Some(FlagValue::RegionGroup(RegionGroup::NonMembers)),
        );
        manager.add(region);
        manager.save().unwrap();
        let text = std::fs::read_to_string(dir.join("world").join("regions.yml")).unwrap();
        assert!(text.contains("block-break-group: NON_MEMBERS"), "{text}");
        let reloaded = RegionManager::new("world", driver.get("world"));
        reloaded.load(flags.as_ref()).unwrap();
        assert_eq!(
            reloaded.get("__global__").unwrap().flag(&group),
            Some(FlagValue::RegionGroup(RegionGroup::NonMembers))
        );
    }

    #[test]
    fn inheritance_round_trips() {
        let dir = temp_dir("inherit");
        let driver = driver(&dir);
        let flags = registry();

        let manager = RegionManager::new("world", driver.get("world"));
        let parent = cube(
            "parent",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(20, 20, 20),
        );
        manager.add(parent.clone());
        let child = cube(
            "child",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(5, 5, 5),
        );
        child.set_parent(Some(&parent)).unwrap();
        manager.add(child);
        manager.save().expect("save");

        let reloaded = RegionManager::new("world", driver.get("world"));
        reloaded.load(&flags).expect("load");
        assert_eq!(
            reloaded.get("child").unwrap().parent_id().as_deref(),
            Some("parent")
        );
    }

    #[test]
    fn region_files_use_the_worldguard_header_and_shape() {
        let dir = temp_dir("shape");
        let driver = driver(&dir);
        let flags = registry();

        let manager = RegionManager::new("world", driver.get("world"));
        manager.add(cube(
            "spawn",
            BlockVector3::new(-10, 0, -10),
            BlockVector3::new(10, 255, 10),
        ));
        manager.save().expect("save");

        let text = std::fs::read_to_string(dir.join("world").join("regions.yml")).unwrap();
        assert!(text.starts_with(REGIONS_FILE_HEADER));
        assert!(text.contains("regions:"));
        assert!(text.contains("    spawn:"));
        assert!(text.contains("        type: cuboid"));
        assert!(text.contains("        priority: 0"));

        // And it parses back.
        let reloaded = RegionManager::new("world", driver.get("world"));
        assert!(reloaded.load(&flags).is_ok());
        assert_eq!(reloaded.size(), 1);
    }

    #[test]
    fn an_orphan_group_flag_key_is_not_rewritten_by_a_save() {
        let dir = temp_dir("orphan-group-key");
        std::fs::create_dir_all(dir.join("world")).unwrap();
        std::fs::write(
            dir.join("world").join("regions.yml"),
            concat!(
                "regions:\n",
                "    spawn:\n",
                "        type: cuboid\n",
                "        priority: 0\n",
                "        min:\n",
                "            x: 0\n",
                "            y: 0\n",
                "            z: 0\n",
                "        max:\n",
                "            x: 10\n",
                "            y: 10\n",
                "            z: 10\n",
                "        flags:\n",
                "            someplugin-flag-group: OWNERS\n",
            ),
        )
        .unwrap();

        // Production loads and saves through one registry, so the placeholder
        // `unmarshal` registers is the flag `marshal_region` looks the value up
        // with.
        let flags = std::sync::Arc::new(registry());
        let driver = DirectoryYamlDriver::new(&dir, "regions.yml", flags.clone());
        let manager = RegionManager::new("world", driver.get("world"));
        manager.load(flags.as_ref()).expect("load");
        manager.save().expect("save");

        // The key survives, so a flag from an uninstalled plugin is not silently
        // renamed in the operator's file on every load/save cycle.
        let text = std::fs::read_to_string(dir.join("world").join("regions.yml")).unwrap();
        assert!(text.contains("someplugin-flag-group: OWNERS"), "{text}");
        assert!(!text.contains("someplugin-flag:"), "{text}");
    }

    #[test]
    fn unknown_region_types_fail_load_without_overwriting() {
        let dir = temp_dir("unknown-type");
        std::fs::create_dir_all(dir.join("world")).unwrap();
        std::fs::write(
            dir.join("world").join("regions.yml"),
            "regions:\n    broken:\n        type: cube-sphere\n        priority: 0\n",
        )
        .unwrap();

        let flags = registry();
        let manager = RegionManager::new("world", driver(&dir).get("world"));
        assert!(manager.load(&flags).is_err());
        assert!(manager.save().is_err());
        assert_eq!(manager.size(), 0);
    }

    #[test]
    fn missing_file_loads_empty() {
        let dir = temp_dir("missing");
        let flags = registry();
        let manager = RegionManager::new("world", driver(&dir).get("world"));
        assert!(manager.load(&flags).is_ok());
        assert_eq!(manager.size(), 0);
    }

    #[test]
    fn malformed_existing_stores_preserve_protection_and_recover_before_mutation() {
        let dir = temp_dir("malformed-recovery");
        let flags = Arc::new(registry());
        let database = DirectoryYamlDriver::new(&dir, "regions.yml", flags.clone()).get("world");
        std::fs::create_dir_all(database.path().parent().unwrap()).unwrap();
        let good = "regions:\n    __global__:\n        type: global\n        flags:\n            pvp: deny\n";
        std::fs::write(database.path(), good).unwrap();
        let container = Arc::new(RegionContainer::new());
        let manager = container
            .load_checked("world", database.clone(), flags.as_ref())
            .unwrap();
        let query = container.create_query();
        let here = Location::new("world", 0., 0., 0.);
        for bad in [
            "",
            "# truncated\n",
            "region: {}\n",
            "regions: []\n",
            "regions:\n    spawn:\n        type: global\n        flags: [pvp, deny]\n",
            "regions:\n    spawn:\n        type: global\n        flags:\n            pvp: denyy\n",
            "regions:\n    spawn:\n        type: global\n        flags:\n            pvp: deny\n            pvp-group: invalid\n",
        ] {
            std::fs::write(database.path(), bad).unwrap();
            assert!(manager.load(flags.as_ref()).is_err(), "{bad:?}");
            assert!(!manager.has_changed());
            assert!(manager.ensure_writable().is_err());
            assert!(manager.save().is_err());
            assert_eq!(std::fs::read_to_string(database.path()).unwrap(), bad);
            assert_eq!(
                query
                    .applicable_regions(&here, QueryOption::ComputeParents, &config())
                    .query_state(None, std::slice::from_ref(&PVP)),
                Some(State::Deny),
            );
            std::fs::write(database.path(), good).unwrap();
            manager.load(flags.as_ref()).unwrap();
            manager.ensure_writable().unwrap();
        }
        manager
            .get("__global__")
            .unwrap()
            .set_flag(&PVP, Some(FlagValue::State(State::Allow)));
        manager.save().unwrap();
        assert!(!manager.has_changed());
        assert!(
            std::fs::read_to_string(database.path())
                .unwrap()
                .contains("pvp: allow")
        );
    }

    #[test]
    fn malformed_existing_store_is_not_published_but_explicit_empty_is_valid() {
        let dir = temp_dir("invalid-startup-empty");
        let database = driver(&dir).get("world");
        std::fs::create_dir_all(database.path().parent().unwrap()).unwrap();
        std::fs::write(database.path(), "# not an empty store\n").unwrap();
        let container = Arc::new(RegionContainer::new());
        assert!(
            container
                .load_checked("world", database.clone(), &registry())
                .is_err()
        );
        assert!(container.get("world").is_none());
        std::fs::write(database.path(), "regions: {}\n").unwrap();
        let manager = container
            .load_checked("world", database, &registry())
            .unwrap();
        assert!(manager.is_empty());
        manager.ensure_writable().unwrap();
    }

    #[test]
    fn build_action_overrides_follow_java_and_failed_load_still_denies() {
        let dir = temp_dir("build-action-overrides");
        let container = Arc::new(RegionContainer::new());
        let manager = container
            .load_checked("world", driver(&dir).get("world"), &registry())
            .unwrap();
        let region = cube("spawn", BlockVector3::ZERO, BlockVector3::new(10, 10, 10));
        manager.add(region.clone());
        let player = TestPlayer::new("Alex");
        let here = Location::new("world", 1., 1., 1.);
        let query = container.create_query();
        let world_config = config();
        for build in [None, Some(State::Deny), Some(State::Allow)] {
            region.set_flag(&BUILD, build.map(FlagValue::State));
            for action in [None, Some(State::Deny), Some(State::Allow)] {
                region.set_flag(&BLOCK_BREAK, action.map(FlagValue::State));
                let expected = action == Some(State::Allow)
                    || (build == Some(State::Allow) && action != Some(State::Deny));
                assert_eq!(
                    query.test_build(
                        &here,
                        &player,
                        std::slice::from_ref(&BLOCK_BREAK),
                        &world_config
                    ),
                    expected,
                    "build={build:?} action={action:?}",
                );
            }
            assert_eq!(
                query.test_build(&here, &player, &[], &world_config),
                build == Some(State::Allow)
            );
        }
        region.set_flag(&BUILD, Some(FlagValue::State(State::Deny)));
        region.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Allow)));
        region.set_flag(&PVP, Some(FlagValue::State(State::Deny)));
        assert!(!query.test_build(
            &here,
            &player,
            &[BLOCK_BREAK.clone(), PVP.clone()],
            &world_config
        ));
        container.remove("world");
        assert!(!query.test_build(
            &here,
            &player,
            std::slice::from_ref(&BLOCK_BREAK),
            &world_config
        ));
    }

    #[test]
    fn unavailable_configuration_denies_even_when_regions_are_disabled() {
        let container = Arc::new(RegionContainer::new());
        let mut config = config();
        config.use_regions = false;
        config.load_error = Some("unreadable world configuration".into());
        let set = container.create_query().applicable_regions(
            &Location::new("world", 0., 0., 0.),
            QueryOption::None,
            &config,
        );
        assert_eq!(
            set.query_state(None, std::slice::from_ref(&PVP)),
            Some(State::Deny)
        );
    }

    #[test]
    fn oversized_regions_stay_findable() {
        let dir = temp_dir("oversized");
        let manager = RegionManager::new("world", driver(&dir).get("world"));
        // Spans far more chunks than the index is willing to bucket.
        manager.add(cube(
            "huge",
            BlockVector3::new(-100_000, 0, -100_000),
            BlockVector3::new(100_000, 255, 100_000),
        ));
        let found =
            manager.query_contains(&Location::new("world", 0.0, 64.0, 0.0), QueryOption::None);
        assert_eq!(found.len(), 1);
        let outside = manager.query_contains(
            &Location::new("world", 500_000.0, 64.0, 0.0),
            QueryOption::None,
        );
        assert_eq!(outside.len(), 0);
    }

    #[test]
    fn container_tracks_loaded_worlds() {
        let dir = temp_dir("container");
        let container = Arc::new(RegionContainer::new());
        let driver = driver(&dir);
        let manager = container
            .load_checked("world", driver.get("world"), &registry())
            .unwrap();
        manager.add(cube("r", BlockVector3::ZERO, BlockVector3::new(1, 1, 1)));

        assert!(container.contains_key("world"));
        assert_eq!(container.loaded(), vec!["world".to_string()]);
        container.remove("world");
        assert!(!container.contains_key("world"));
    }

    #[test]
    fn query_cache_returns_the_same_set_until_invalidated() {
        let dir = temp_dir("cache");
        let manager = RegionManager::new("world", driver(&dir).get("world"));
        manager.add(cube("r", BlockVector3::ZERO, BlockVector3::new(10, 10, 10)));

        let cache = QueryCache::new();
        let location = Location::new("world", 1.0, 1.0, 1.0);
        let first = cache.get(&manager, &location, QueryOption::ComputeParents);
        assert_eq!(first.size(), 1);

        manager.add(cube(
            "r2",
            BlockVector3::ZERO,
            BlockVector3::new(10, 10, 10),
        ));
        // Still cached.
        assert_eq!(
            cache
                .get(&manager, &location, QueryOption::ComputeParents)
                .size(),
            1
        );
        cache.invalidate_all();
        assert_eq!(
            cache
                .get(&manager, &location, QueryOption::ComputeParents)
                .size(),
            2
        );
    }

    /// A non-state flag must come from the **highest-priority** region containing the point.
    ///
    /// `Flag::choose_value` for a non-state flag is "first wins", so the walk order is the
    /// whole answer. Java guarantees that order at the single point every path goes through:
    ///
    /// ```java
    /// public RegionResultSet(List<ProtectedRegion> applicable, ProtectedRegion global, boolean sorted) {
    ///     if (!sorted) {
    ///         NormativeOrders.sort(applicable);
    ///     }
    ///     this.flagValueCalculator = new FlagValueCalculator(applicable, global);
    /// }
    /// ```
    ///
    /// The two-argument constructor `COMPUTE_PARENTS` uses passes `sorted = false`, so Java
    /// sorts there. The Rust `from_sorted_list` trusted its input instead, and
    /// `RegionQuery::applicable_regions` hands it the output of `query_contains`, which only
    /// sorts under `QueryOption::Sort`. Every `Guard::regions` call passes
    /// `ComputeParents`, so every message flag, `spawn`, `teleport-message`, `game-mode` and
    /// `allowed-cmds` was read from whichever overlapping region happened to come first out
    /// of the chunk bucket.
    #[test]
    fn a_non_state_flag_comes_from_the_highest_priority_region() {
        let dir = temp_dir("priority-order");
        let container = Arc::new(RegionContainer::new());
        let manager = container
            .load_checked("world", driver(&dir).get("world"), &registry())
            .unwrap();

        // Added low-priority first, so a bucket-ordered walk yields it first — the exact
        // situation the missing sort mishandles.
        let low = ProtectedRegion::cuboid(
            "aaa-low",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(20, 20, 20),
        )
        .unwrap();
        low.set_priority(0);
        let high = ProtectedRegion::cuboid(
            "zzz-high",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(20, 20, 20),
        )
        .unwrap();
        high.set_priority(100);
        manager.add(Arc::clone(&low));
        manager.add(Arc::clone(&high));

        // A string flag, whose `choose_value` is `values.first()`.
        let message = crate::protection::flags::builtin::ENTRY_DENY_MESSAGE.clone();
        low.set_flag(
            &message,
            Some(FlagValue::String("from the low region".into())),
        );
        high.set_flag(
            &message,
            Some(FlagValue::String("from the high region".into())),
        );

        let at = Location::new("world", 5.0, 5.0, 5.0);
        let set = container.create_query().applicable_regions(
            &at,
            QueryOption::ComputeParents,
            &config(),
        );
        let found = set
            .query_value(None, &message)
            .and_then(|value| value.as_str().map(str::to_owned));
        assert_eq!(
            found.as_deref(),
            Some("from the high region"),
            "the lower-priority region won, so the walk was not priority-ordered"
        );
    }

    /// The same, through `QueryOption::Sort`, which sorts on the way out of the manager.
    ///
    /// This one already passed; it is here so that fixing the other cannot be done by
    /// removing the sort from `query_contains` altogether.
    #[test]
    fn a_non_state_flag_comes_from_the_highest_priority_region_when_sorted() {
        let dir = temp_dir("priority-order-sort");
        let container = Arc::new(RegionContainer::new());
        let manager = container
            .load_checked("world", driver(&dir).get("world"), &registry())
            .unwrap();

        let low = ProtectedRegion::cuboid(
            "aaa-low",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(20, 20, 20),
        )
        .unwrap();
        low.set_priority(0);
        let high = ProtectedRegion::cuboid(
            "zzz-high",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(20, 20, 20),
        )
        .unwrap();
        high.set_priority(100);
        manager.add(Arc::clone(&low));
        manager.add(Arc::clone(&high));

        let message = crate::protection::flags::builtin::ENTRY_DENY_MESSAGE.clone();
        low.set_flag(
            &message,
            Some(FlagValue::String("from the low region".into())),
        );
        high.set_flag(
            &message,
            Some(FlagValue::String("from the high region".into())),
        );

        let at = Location::new("world", 5.0, 5.0, 5.0);
        let set = container
            .create_query()
            .applicable_regions(&at, QueryOption::Sort, &config());
        let found = set
            .query_value(None, &message)
            .and_then(|value| value.as_str().map(str::to_owned));
        assert_eq!(found.as_deref(), Some("from the high region"));
    }

    #[test]
    fn query_intersecting_uses_index_deduplicates_multi_chunk_and_includes_oversized() {
        let dir = temp_dir("intersect-index");
        let manager = RegionManager::new("world", driver(&dir).get("world"));

        let multi = ProtectedRegion::cuboid(
            "multi",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(64, 64, 64),
        )
        .unwrap();
        let oversized = ProtectedRegion::cuboid(
            "huge",
            BlockVector3::new(-2000, 0, -2000),
            BlockVector3::new(2000, 64, 2000),
        )
        .unwrap();
        let far = ProtectedRegion::cuboid(
            "far",
            BlockVector3::new(5000, 0, 5000),
            BlockVector3::new(5020, 64, 5020),
        )
        .unwrap();
        let global = ProtectedRegion::global(GLOBAL_REGION).unwrap();

        manager.add(multi);
        manager.add(oversized);
        manager.add(far);
        manager.add(global);

        let probe = ProtectedRegion::cuboid(
            "probe",
            BlockVector3::new(10, 10, 10),
            BlockVector3::new(40, 40, 40),
        )
        .unwrap();
        let mut ids: Vec<String> = manager
            .query_intersecting(&probe, QueryOption::Sort)
            .into_iter()
            .map(|r| r.id().to_string())
            .collect();
        ids.sort();
        assert_eq!(ids, vec!["huge", "multi"]);

        // An oversized query falls back to the full scan while still excluding __global__.
        let huge_probe = ProtectedRegion::cuboid(
            "huge_probe",
            BlockVector3::new(-3000, 0, -3000),
            BlockVector3::new(6000, 64, 6000),
        )
        .unwrap();
        let mut all_ids: Vec<String> = manager
            .query_intersecting(&huge_probe, QueryOption::None)
            .into_iter()
            .map(|r| r.id().to_string())
            .collect();
        all_ids.sort();
        assert_eq!(all_ids, vec!["far", "huge", "multi"]);
    }
}
