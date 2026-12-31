//! Player sessions, ported from `com.sk89q.worldguard.session`.
//!
//! A [`Session`] holds the per-player state that flags act on: which regions
//! the player was last in, whether they are bypassing protection, and the
//! vitals/time handlers that react to the current region set.
//! [`SessionManager`] owns the sessions and is ticked once per second,
//! matching `AbstractSessionManager#RUN_DELAY`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::local_player::{GameMode, LocalPlayer, WeatherType};
use crate::protection::ApplicableRegionSet;
use crate::protection::association::PlayerSubject;
use crate::protection::flags::builtin;
use crate::protection::flags::value::{FlagValue, State};
use crate::protection::regions::ProtectedRegion;
use crate::text::{Color, TextComponent};
use crate::util::format::replace_color_macros;
use crate::util::locations::{Location, is_different_block};

/// The session cache lifetime, matching `AbstractSessionManager`.
pub const SESSION_LIFETIME_MINUTES: u64 = 10;

/// How often sessions are ticked, matching `AbstractSessionManager#RUN_DELAY`.
pub const RUN_DELAY_TICKS: u64 = 20;

/// How long a bypass-permission answer is cached, matching the two-second
/// `LoadingCache` expiry.
const BYPASS_CACHE_SECONDS: u64 = 2;

/// Minimum gap between `last_access` timestamp writes so movement packets do
/// not take a write lock on every tick.
const LAST_ACCESS_UPDATE_INTERVAL: Duration = Duration::from_secs(1);

/// How long a deny message is rate-limited, matching `EntryFlag`'s
/// `MESSAGE_THRESHOLD`.
const MESSAGE_THRESHOLD: Duration = Duration::from_secs(2);

/// How a move was made, ported from `MoveType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveType {
    Respawn,
    Embark,
    Move,
    Glide,
    Swim,
    Teleport,
    Ride,
    OtherNonCancellable,
    OtherCancellable,
}

impl MoveType {
    /// Whether the move can be refused.
    pub fn is_cancellable(&self) -> bool {
        !matches!(self, MoveType::Respawn | MoveType::OtherNonCancellable)
    }

    /// Whether the move was a teleport.
    pub fn is_teleport(&self) -> bool {
        matches!(self, MoveType::Respawn | MoveType::Teleport)
    }
}

/// What a proposed move would run into.
///
/// The distinction between a plain refusal and a bypassable one is what lets bypass be
/// asked once: only entry and exit can be exempted, and their refusals are the ones the
/// boundary check produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveDenial {
    /// The move would be accepted.
    Allowed,
    /// A handler refused it, and bypass would not exempt it.
    Denied,
    /// A boundary handler refused it, and bypass would exempt it.
    Bypassable,
}

/// A per-player session.
///
/// Mutations happen from the command layer while ticks read from the tick
/// thread, so the state that both touch is atomic or behind a lock.
#[derive(Debug)]
pub struct Session {
    disable_bypass: AtomicBool,
    handlers: RwLock<Vec<(&'static str, Box<dyn Handler>)>>,
    last_valid: RwLock<Location>,
    last_regions: RwLock<Vec<Arc<ProtectedRegion>>>,
    need_refresh: AtomicBool,
    last_revision: AtomicU64,
    initialized: AtomicBool,
    /// Wall clock of the last heal or feed tick that changed the player.
    last_vitals_tick: RwLock<Option<Instant>>,
    last_feed_tick: RwLock<Option<Instant>>,
    god_mode: AtomicBool,
    water_breathing: AtomicBool,
}

impl Session {
    /// Create an uninitialised session with the default handler chain.
    pub fn new() -> Self {
        let handlers: Vec<(&'static str, Box<dyn Handler>)> = vec![
            ("heal", Box::new(VitalsHandler::Heal)),
            ("feed", Box::new(VitalsHandler::Feed)),
            ("notify-entry", Box::new(NotifyEntryHandler::default())),
            ("notify-exit", Box::new(NotifyExitHandler::default())),
            ("entry", Box::new(EntryHandler::default())),
            ("exit", Box::new(ExitHandler::default())),
            ("farewell", Box::new(FarewellHandler::default())),
            ("greeting", Box::new(GreetingHandler::default())),
            ("game-mode", Box::new(GameModeHandler::default())),
            ("invincibility", Box::new(InvincibilityHandler::default())),
            ("time-lock", Box::new(TimeLockHandler::default())),
            ("weather-lock", Box::new(WeatherLockHandler::default())),
            ("god-mode", Box::new(GodModeHandler)),
            ("water-breathing", Box::new(WaterBreathingHandler)),
        ];

        Self {
            disable_bypass: AtomicBool::new(false),
            handlers: RwLock::new(handlers),
            last_valid: RwLock::new(Location::new("", 0.0, 0.0, 0.0)),
            last_regions: RwLock::new(Vec::new()),
            need_refresh: AtomicBool::new(false),
            last_revision: AtomicU64::new(0),
            initialized: AtomicBool::new(false),
            last_vitals_tick: RwLock::new(None),
            last_feed_tick: RwLock::new(None),
            god_mode: AtomicBool::new(false),
            water_breathing: AtomicBool::new(false),
        }
    }

    /// Whether region bypass is disabled for this session.
    pub fn has_bypass_disabled(&self) -> bool {
        self.disable_bypass.load(Ordering::Acquire)
    }

    /// Set the bypass state, as `/rg bypass` does.
    ///
    /// Port of `Session#setBypassDisabled`, which also forces the next move to
    /// re-evaluate.
    pub fn set_bypass_disabled(&self, disabled: bool) {
        self.disable_bypass.store(disabled, Ordering::Release);
        self.need_refresh.store(true, Ordering::Release);
    }

    /// Whether god mode is active.
    pub fn has_god_mode(&self) -> bool {
        self.god_mode.load(Ordering::Acquire)
    }

    /// Set god mode.
    pub fn set_god_mode(&self, value: bool) {
        self.god_mode.store(value, Ordering::Release);
    }

    /// Whether the player breathes underwater.
    pub fn has_water_breathing(&self) -> bool {
        self.water_breathing.load(Ordering::Acquire)
    }

    /// Set underwater breathing.
    pub fn set_water_breathing(&self, value: bool) {
        self.water_breathing.store(value, Ordering::Release);
    }

    /// Whether any handler grants invincibility.
    ///
    /// Port of `Session#isInvincible`: `DENY` short-circuits to false,
    /// `ALLOW` records the grant.
    pub fn is_invincible(&self) -> bool {
        let mut invincible = false;
        for (_, handler) in self.handlers.read().expect("handlers").iter() {
            match handler.invincibility() {
                Some(State::Deny) => return false,
                Some(State::Allow) => invincible = true,
                None => {}
            }
        }
        invincible
    }

    /// Whether a handler with the given name is registered.
    pub fn has_handler(&self, name: &str) -> bool {
        self.handlers
            .read()
            .expect("handlers")
            .iter()
            .any(|(key, _)| *key == name)
    }

    /// The invincibility a named handler grants, if it is registered.
    pub fn handler_invincibility(&self, name: &str) -> Option<State> {
        self.handlers
            .read()
            .expect("handlers")
            .iter()
            .find(|(key, _)| *key == name)
            .and_then(|(_, handler)| handler.invincibility())
    }

    /// Register a handler, replacing any with the same name.
    pub fn register(&self, name: &'static str, handler: Box<dyn Handler>) {
        let mut handlers = self.handlers.write().expect("handlers");
        if let Some((_, existing)) = handlers.iter_mut().find(|(key, _)| *key == name) {
            *existing = handler;
        } else {
            handlers.push((name, handler));
        }
    }

    /// Whether the session has been initialised.
    pub fn is_initialized(&self) -> bool {
        self.initialized.load(Ordering::Acquire)
    }

    /// Whether a refresh has been requested (e.g. after `/rg bypass`).
    pub fn needs_refresh(&self) -> bool {
        self.need_refresh.load(Ordering::Acquire)
    }

    /// Whether the session should be re-evaluated for the given region revision.
    pub fn should_refresh_for_revision(&self, revision: u64) -> bool {
        self.need_refresh.load(Ordering::Acquire)
            || self.last_revision.load(Ordering::Acquire) != revision
    }

    /// The position the session last accepted.
    pub fn last_valid(&self) -> Location {
        self.last_valid.read().expect("session").clone()
    }

    /// Initialise against the player's current location.
    pub fn initialize(&self, player: &Arc<dyn LocalPlayer>, set: &dyn ApplicableRegionSet) {
        let current = player.location();
        *self.last_valid.write().expect("session") = current.clone();
        *self.last_regions.write().expect("session") = set.regions();
        self.last_revision.store(
            crate::protection::regions::region_revision(),
            Ordering::Release,
        );
        self.initialized.store(true, Ordering::Release);
        for (_, handler) in self.handlers.write().expect("handlers").iter_mut() {
            handler.initialize(player, &current, set);
        }
    }

    /// Release the handlers, as a quit or world change does.
    pub fn uninitialize(&self, player: &Arc<dyn LocalPlayer>, set: &dyn ApplicableRegionSet) {
        let current = self.last_valid();
        for (_, handler) in self.handlers.write().expect("handlers").iter_mut() {
            handler.uninitialize(player, &current, set);
        }
        self.initialized.store(false, Ordering::Release);
    }

    /// Re-initialise, as `/wg flushstates` does.
    pub fn reset_state(&self, player: &Arc<dyn LocalPlayer>, set: &dyn ApplicableRegionSet) {
        self.uninitialize(player, set);
        self.initialize(player, set);
        self.need_refresh.store(true, Ordering::Release);
    }

    /// Run one tick of the vitals, time and weather handlers.
    pub fn tick(&self, player: &Arc<dyn LocalPlayer>, set: &dyn ApplicableRegionSet) {
        let now = Instant::now();
        let invincible = self.is_invincible();
        for (name, handler) in self.handlers.write().expect("handlers").iter_mut() {
            let last_tick = if *name == "feed" {
                &self.last_feed_tick
            } else {
                &self.last_vitals_tick
            };
            handler.tick(player, set, now, last_tick, invincible);
        }
    }

    /// Validate a move, returning the position to snap back to when denied.
    ///
    /// Port of `Session#testMoveTo`. Returns `None` when the move is allowed.
    pub fn test_move_to(
        &self,
        player: &Arc<dyn LocalPlayer>,
        to: &Location,
        to_set: &dyn ApplicableRegionSet,
        move_type: MoveType,
        forced: bool,
    ) -> Option<Location> {
        self.test_move_to_with_bypass(player, to, to_set, move_type, forced, false)
    }

    /// Validate and update a move, exempting only entry/exit restrictions when bypassing.
    pub fn test_move_to_with_bypass(
        &self,
        player: &Arc<dyn LocalPlayer>,
        to: &Location,
        to_set: &dyn ApplicableRegionSet,
        move_type: MoveType,
        forced: bool,
        bypass: bool,
    ) -> Option<Location> {
        let mut forced = forced;
        if !forced && self.need_refresh.swap(false, Ordering::AcqRel) {
            forced = true;
        }

        let from = self.last_valid();
        if !forced && !is_different_block(&from, to) {
            return None;
        }

        let last_regions = self.last_regions.read().expect("session").clone();
        let destination = to_set.regions();

        let entered: Vec<Arc<ProtectedRegion>> = destination
            .iter()
            .filter(|r| !last_regions.iter().any(|o| Arc::ptr_eq(o, r)))
            .cloned()
            .collect();
        let exited: Vec<Arc<ProtectedRegion>> = last_regions
            .iter()
            .filter(|r| !destination.iter().any(|o| Arc::ptr_eq(o, r)))
            .cloned()
            .collect();

        for (_, handler) in self.handlers.write().expect("handlers").iter_mut() {
            if !handler.test_move_to(player, &from, to, to_set, move_type)
                && move_type.is_cancellable()
            {
                return Some(from);
            }
        }
        for (name, handler) in self.handlers.write().expect("handlers").iter_mut() {
            let handler_move = if bypass && (*name == "entry" || *name == "exit") {
                MoveType::OtherNonCancellable
            } else {
                move_type
            };
            if !handler.on_cross_boundary(
                player,
                &from,
                to,
                to_set,
                (&entered, &exited),
                handler_move,
            ) && move_type.is_cancellable()
            {
                return Some(from);
            }
        }

        *self.last_valid.write().expect("session") = to.clone();
        *self.last_regions.write().expect("session") = destination;
        self.last_revision.store(
            crate::protection::regions::region_revision(),
            Ordering::Release,
        );
        None
    }

    /// Whether the proposed move would be stopped, and whether bypass could exempt it.
    ///
    /// One pass answers both questions: the handlers' own tests run first (a refusal
    /// there is never bypassable), then the boundary check runs without its side
    /// effects. A boundary refusal is what `entry` and `exit` produce, and it is the
    /// only kind bypass exempts, so the caller decides bypass once from this result
    /// rather than re-running the boundary check to find out.
    pub fn check_move(
        &self,
        player: &Arc<dyn LocalPlayer>,
        to: &Location,
        to_set: &dyn ApplicableRegionSet,
        move_type: MoveType,
        forced: bool,
    ) -> MoveDenial {
        let from = self.last_valid();
        if !forced && !self.need_refresh.load(Ordering::Acquire) && !is_different_block(&from, to) {
            return MoveDenial::Allowed;
        }
        let mut handlers = self.handlers.write().expect("handlers");
        for (_, handler) in handlers.iter_mut() {
            if !handler.test_move_to(player, &from, to, to_set, move_type)
                && move_type.is_cancellable()
            {
                return MoveDenial::Denied;
            }
        }
        if !move_type.is_cancellable() {
            return MoveDenial::Allowed;
        }
        for (_, handler) in handlers.iter_mut() {
            if !handler.validate_boundary(player, &from, to, to_set, move_type, false) {
                return MoveDenial::Bypassable;
            }
        }
        MoveDenial::Allowed
    }

    /// Re-run the boundary check to emit its refusal, after [`Self::check_move`]
    /// answered [`MoveDenial::Bypassable`] and bypass was not available.
    ///
    /// The second pass exists only for its side effects (the deny message and the
    /// message rate limit), so it runs only when a denial will actually be shown.
    pub fn announce_boundary_denial(
        &self,
        player: &Arc<dyn LocalPlayer>,
        to: &Location,
        to_set: &dyn ApplicableRegionSet,
        move_type: MoveType,
    ) {
        let from = self.last_valid();
        for (_, handler) in self.handlers.write().expect("handlers").iter_mut() {
            if !handler.validate_boundary(player, &from, to, to_set, move_type, true) {
                return;
            }
        }
    }

    /// Check a proposed move without committing region-boundary effects.
    /// Call `test_move_to` with the host's observed position after acceptance.
    pub fn validate_move_with_bypass(
        &self,
        player: &Arc<dyn LocalPlayer>,
        to: &Location,
        to_set: &dyn ApplicableRegionSet,
        move_type: MoveType,
        forced: bool,
        bypass: bool,
    ) -> Option<Location> {
        let from = self.last_valid();
        match self.check_move(player, to, to_set, move_type, forced) {
            MoveDenial::Allowed => None,
            MoveDenial::Denied => Some(from),
            MoveDenial::Bypassable if bypass => None,
            MoveDenial::Bypassable => {
                self.announce_boundary_denial(player, to, to_set, move_type);
                Some(from)
            }
        }
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

/// Owns every player's session.
///
/// Port of `AbstractSessionManager`.
#[derive(Debug, Default)]
pub struct SessionManager {
    sessions: RwLock<HashMap<uuid::Uuid, Arc<Session>>>,
    last_access: RwLock<HashMap<uuid::Uuid, Instant>>,
    bypass_cache: RwLock<HashMap<(String, uuid::Uuid), (bool, Instant)>>,
    has_custom_handlers: AtomicBool,
    disable_default_bypass: AtomicBool,
    announce_bypass_status: AtomicBool,
    disable_permission_cache: AtomicBool,
}

impl SessionManager {
    pub fn new() -> Self {
        Self { ..Self::default() }
    }

    /// Whether custom handlers are registered, for `/wg running`'s charts.
    pub fn custom_handlers_registered(&self) -> bool {
        self.has_custom_handlers.load(Ordering::Acquire)
    }

    pub fn mark_custom_handlers(&self) {
        self.has_custom_handlers.store(true, Ordering::Release);
    }

    pub fn disable_default_bypass(&self) -> bool {
        self.disable_default_bypass.load(Ordering::Acquire)
    }

    pub fn set_disable_default_bypass(&self, value: bool) {
        self.disable_default_bypass.store(value, Ordering::Release);
    }

    pub fn announce_bypass_status(&self) -> bool {
        self.announce_bypass_status.load(Ordering::Acquire)
    }

    pub fn set_announce_bypass_status(&self, value: bool) {
        self.announce_bypass_status.store(value, Ordering::Release);
    }

    pub fn set_disable_permission_cache(&self, value: bool) {
        self.disable_permission_cache
            .store(value, Ordering::Release);
        if value {
            self.bypass_cache.write().expect("bypass cache").clear();
        }
    }

    /// Drop every session, as `/wg flushstates` does.
    pub fn reset_all_states(&self) {
        self.sessions.write().expect("sessions").clear();
        self.last_access.write().expect("sessions").clear();
        self.bypass_cache.write().expect("bypass cache").clear();
    }

    /// Drop sessions untouched for the cache lifetime.
    ///
    /// Both maps are locked once, in this order, so the purge cannot deadlock
    /// against `get` (which also takes `sessions` then `last_access`).
    pub fn purge_expired(&self) {
        let now = Instant::now();
        let horizon = Duration::from_secs(SESSION_LIFETIME_MINUTES * 60);

        let mut sessions = self.sessions.write().expect("sessions");
        let mut access = self.last_access.write().expect("sessions");

        let expired: Vec<uuid::Uuid> = access
            .iter()
            .filter(|(_, seen)| now.duration_since(**seen) >= horizon)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            sessions.remove(&id);
            access.remove(&id);
        }
        drop(access);
        drop(sessions);

        let bypass_ttl = Duration::from_secs(BYPASS_CACHE_SECONDS);
        self.bypass_cache
            .write()
            .expect("bypass cache")
            .retain(|_, (_, seen)| now.duration_since(*seen) < bypass_ttl);
    }

    /// The session for a player, creating it when needed.
    pub fn get(&self, player: &Arc<dyn LocalPlayer>) -> Arc<Session> {
        let id = player.unique_id();
        if let Some(existing) = self.sessions.read().expect("sessions").get(&id) {
            let now = Instant::now();
            let needs_touch = self
                .last_access
                .read()
                .expect("sessions")
                .get(&id)
                .is_none_or(|seen| now.duration_since(*seen) >= LAST_ACCESS_UPDATE_INTERVAL);
            if needs_touch {
                self.last_access.write().expect("sessions").insert(id, now);
            }
            return existing.clone();
        }
        let session = Arc::new(Session::new());
        // Port of `Session`'s constructor, which seeds `disableBypass` from
        // `cfg.disableDefaultBypass`. Without this the setting is parsed and then never
        // applied: every session would start with bypass allowed, so a server that set
        // `regions.disable-bypass-by-default` would silently behave as though it had not.
        if self.disable_default_bypass() {
            session.set_bypass_disabled(true);
        }
        self.sessions
            .write()
            .expect("sessions")
            .insert(id, session.clone());
        self.last_access
            .write()
            .expect("sessions")
            .insert(id, Instant::now());
        session
    }

    /// The session for a player, if one exists.
    pub fn get_if_present(&self, player: &Arc<dyn LocalPlayer>) -> Option<Arc<Session>> {
        self.sessions
            .read()
            .expect("sessions")
            .get(&player.unique_id())
            .cloned()
    }

    /// How many sessions are live.
    pub fn size(&self) -> usize {
        self.sessions.read().expect("sessions").len()
    }

    /// Whether `player` bypasses region protection in `world`.
    ///
    /// Port of `AbstractSessionManager#hasBypass`: no session or a disabled
    /// bypass short-circuits, and the permission answer is cached for two
    /// seconds unless the cache is turned off.
    pub fn has_bypass(
        &self,
        player: &Arc<dyn LocalPlayer>,
        world: &str,
        bypass_test: impl Fn(&Arc<dyn LocalPlayer>, &str) -> bool,
    ) -> bool {
        self.has_bypass_for(player.unique_id(), world, || bypass_test(player, world))
    }

    /// [`SessionManager::has_bypass`] keyed by uuid alone.
    ///
    /// Java's session cache is keyed by UUID (`AbstractSessionManager`'s `CacheKey`), so
    /// the identity is all the session side needs; only the permission test wants the
    /// player itself. Splitting it this way lets a caller that holds the identity but not
    /// a borrowable `LocalPlayer` ask the same question — which is the situation on
    /// Pumpkin, where a `LocalPlayer` owns a host handle that cannot be cloned out, so the
    /// actor the permission test wants and the player the listener is holding cannot both
    /// be the same value.
    /// Look up the cached bypass answer without running a permission check.
    ///
    /// Returns `Some(false)` when there is no session or bypass is disabled,
    /// `Some(value)` on a fresh cache hit, and `None` when the caller should
    /// query the permission provider and store the result via
    /// [`Self::cache_bypass`]. This split keeps async callers from holding any
    /// lock across `.await`.
    pub fn cached_bypass(&self, id: uuid::Uuid, world: &str) -> Option<bool> {
        let Some(session) = self.session_for(id) else {
            return Some(false);
        };
        if session.has_bypass_disabled() {
            return Some(false);
        }
        if self.disable_permission_cache.load(Ordering::Acquire) {
            return None;
        }
        let key = (world.to_string(), id);
        let now = Instant::now();
        let cache = self.bypass_cache.read().expect("bypass cache");
        if let Some((value, seen)) = cache.get(&key)
            && now.duration_since(*seen) < Duration::from_secs(BYPASS_CACHE_SECONDS)
        {
            return Some(*value);
        }
        None
    }

    /// Store a bypass permission answer in the two-second cache (unless
    /// `disable-permission-cache` is enabled).
    pub fn cache_bypass(&self, id: uuid::Uuid, world: &str, value: bool) {
        if self.disable_permission_cache.load(Ordering::Acquire) {
            return;
        }
        let key = (world.to_string(), id);
        self.bypass_cache
            .write()
            .expect("bypass cache")
            .insert(key, (value, Instant::now()));
    }

    pub fn has_bypass_for(
        &self,
        id: uuid::Uuid,
        world: &str,
        bypass_test: impl Fn() -> bool,
    ) -> bool {
        if let Some(cached) = self.cached_bypass(id, world) {
            return cached;
        }
        let value = bypass_test();
        self.cache_bypass(id, world, value);
        value
    }

    /// The session with this id, if one exists.
    pub fn session_for(&self, id: uuid::Uuid) -> Option<Arc<Session>> {
        self.sessions.read().expect("sessions").get(&id).cloned()
    }

    /// Tick every session, as `BukkitSessionManager#run` does.
    pub fn tick_all(&self, online: &[Arc<dyn LocalPlayer>], sets: &RegionSetLookup<'_>) {
        for player in online {
            let session = self.get(player);
            let set = sets(player);
            session.tick(player, set.as_ref());
        }
    }
}

/// A borrowed view of one handler, so callers can inspect it without holding
/// the session's handler lock.
#[derive(Debug, Clone, Copy)]
pub struct HandlerSnapshot<'a> {
    handler: &'a (dyn Handler + 'static),
}

impl HandlerSnapshot<'_> {
    /// The invincibility this handler grants.
    pub fn invincibility(&self) -> Option<State> {
        self.handler.invincibility()
    }
}

type RegionSetLookup<'a> =
    dyn Fn(&Arc<dyn LocalPlayer>) -> Arc<dyn ApplicableRegionSet + Send + Sync> + 'a;
/// Regions entered and exited during a boundary crossing.
pub type BoundaryChanges<'a> = (&'a [Arc<ProtectedRegion>], &'a [Arc<ProtectedRegion>]);

/// A per-player reaction to region entry, exit and movement.
///
/// Port of `com.sk89q.worldguard.session.handler.Handler`.
pub trait Handler: Send + Sync + std::fmt::Debug {
    /// Called when the session is initialised.
    fn initialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        current: &Location,
        set: &dyn ApplicableRegionSet,
    );

    /// Called when the session is released.
    fn uninitialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        current: &Location,
        set: &dyn ApplicableRegionSet,
    );

    /// Whether the move is allowed. Defaults to allowing.
    fn test_move_to(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        _to_set: &dyn ApplicableRegionSet,
        _move_type: MoveType,
    ) -> bool {
        true
    }

    /// Check a boundary without applying its effects or advancing handler state.
    fn validate_boundary(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        _to_set: &dyn ApplicableRegionSet,
        _move_type: MoveType,
        _notify: bool,
    ) -> bool {
        true
    }

    /// Called once the destination region set is known.
    fn on_cross_boundary(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        _to_set: &dyn ApplicableRegionSet,
        _changes: BoundaryChanges<'_>,
        _move_type: MoveType,
    ) -> bool {
        true
    }

    /// Per-tick hook.
    fn tick(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _set: &dyn ApplicableRegionSet,
        _now: Instant,
        _last_vitals: &RwLock<Option<Instant>>,
        _invincible: bool,
    ) {
    }

    /// The invincibility this handler grants, if any.
    fn invincibility(&self) -> Option<State> {
        None
    }
}

/// The flag subject for a player handle.
///
/// Rust cannot upcast `&dyn LocalPlayer` to `&dyn RegionAssociable`, so the
/// adapter from the association module is used.
fn subject<'a>(player: &'a Arc<dyn LocalPlayer>) -> PlayerSubject<'a> {
    crate::protection::association::subject(player.as_ref())
}

/// `entry` — whether a non-member may walk into the region.
#[derive(Debug, Default)]
pub struct EntryHandler {
    last_message: Option<Instant>,
}

impl Handler for EntryHandler {
    fn validate_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        from: &Location,
        to: &Location,
        to_set: &dyn ApplicableRegionSet,
        move_type: MoveType,
        notify: bool,
    ) -> bool {
        if notify {
            self.on_cross_boundary(player, from, to, to_set, (&[], &[]), move_type)
        } else {
            to_set.test_state(
                Some(&subject(player)),
                std::slice::from_ref(&*builtin::ENTRY),
            )
        }
    }

    fn initialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        to_set: &dyn ApplicableRegionSet,
        _changes: BoundaryChanges<'_>,
        move_type: MoveType,
    ) -> bool {
        let allowed = to_set.test_state(
            Some(&subject(player)),
            std::slice::from_ref(&*builtin::ENTRY),
        );
        if !allowed && move_type.is_cancellable() {
            if let Some(text) = to_set
                .query_value(Some(&subject(player)), &builtin::ENTRY_DENY_MESSAGE)
                .and_then(|v| v.as_str().map(str::to_string))
            {
                let now = Instant::now();
                if self
                    .last_message
                    .is_none_or(|seen| now.duration_since(seen) > MESSAGE_THRESHOLD)
                    && !text.is_empty()
                {
                    player.print_raw(&replace_color_macros(&text));
                    self.last_message = Some(now);
                }
            }
            return false;
        }
        true
    }
}

/// `exit` — whether the player may leave the region.
#[derive(Clone, Debug, Default)]
pub struct ExitHandler {
    stored_message: Option<String>,
    exit_via_teleport: bool,
    last_message: Option<Instant>,
    /// The value the handler last saw, as `FlagValueChangeHandler` tracks it.
    last_value: Option<FlagValue>,
}

impl ExitHandler {
    /// Port of `ExitFlag#update`.
    fn update(
        &mut self,
        set: &dyn ApplicableRegionSet,
        player: &Arc<dyn LocalPlayer>,
        allowed: bool,
    ) {
        if !allowed {
            self.stored_message = set
                .query_value(Some(&subject(player)), &builtin::EXIT_DENY_MESSAGE)
                .and_then(|v| v.as_str().map(str::to_string));
            self.exit_via_teleport = set.test_state(
                Some(&subject(player)),
                std::slice::from_ref(&*builtin::EXIT_VIA_TELEPORT),
            );
        }
    }

    fn send_message(&mut self, player: &Arc<dyn LocalPlayer>) {
        let Some(message) = self.stored_message.clone() else {
            return;
        };
        let now = Instant::now();
        if self
            .last_message
            .is_none_or(|seen| now.duration_since(seen) > MESSAGE_THRESHOLD)
            && !message.is_empty()
        {
            player.print_raw(&replace_color_macros(&message));
            self.last_message = Some(now);
        }
    }

    /// Whether `exit-override` permits leaving anyway.
    fn override_allowed(
        &self,
        to_set: &dyn ApplicableRegionSet,
        player: &Arc<dyn LocalPlayer>,
    ) -> bool {
        to_set
            .query_value(Some(&subject(player)), &builtin::EXIT_OVERRIDE)
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }
}

impl Handler for ExitHandler {
    fn validate_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        from: &Location,
        to: &Location,
        to_set: &dyn ApplicableRegionSet,
        move_type: MoveType,
        notify: bool,
    ) -> bool {
        let mut proposed = self.clone();
        if !notify {
            proposed.stored_message = None;
        }
        let allowed = proposed.on_cross_boundary(player, from, to, to_set, (&[], &[]), move_type);
        if notify {
            self.last_message = proposed.last_message;
        }
        allowed
    }

    fn initialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        let value = set.query_value(Some(&subject(player)), &builtin::EXIT);
        self.last_value = value.clone();
        let allowed = set.test_state(
            Some(&subject(player)),
            std::slice::from_ref(&*builtin::EXIT),
        );
        self.update(set, player, allowed);
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        // Leaving the session clears the flag, so the stored state and message
        // are released too.
        self.on_clear_value(set);
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        to_set: &dyn ApplicableRegionSet,
        _changes: BoundaryChanges<'_>,
        move_type: MoveType,
    ) -> bool {
        let current = to_set.query_value(Some(&subject(player)), &builtin::EXIT);
        let allowed = to_set.test_state(
            Some(&subject(player)),
            std::slice::from_ref(&*builtin::EXIT),
        );

        // Mirrors `FlagValueChangeHandler#onCrossBoundary`: stay in the same
        // extent and the same region set, so nothing changed.
        let mut allowed_move = true;

        match (&current, &self.last_value) {
            // The value went away; a DENY that used to apply still does.
            (None, Some(last)) => {
                if last.as_state().is_some_and(|s| s == State::Deny)
                    && !(move_type.is_teleport() && self.exit_via_teleport)
                    && move_type.is_cancellable()
                    && !self.override_allowed(to_set, player)
                {
                    self.send_message(player);
                    allowed_move = false;
                }
            }
            // A value appeared where there was none.
            (None, None) => {}
            // A value changed.
            (Some(current), last) if last.as_ref() != Some(current) => {
                let last_denied = last
                    .as_ref()
                    .and_then(FlagValue::as_state)
                    .is_some_and(|s| s == State::Deny);
                if allowed
                    && last_denied
                    && !(move_type.is_teleport() && self.exit_via_teleport)
                    && move_type.is_cancellable()
                    && !self.override_allowed(to_set, player)
                {
                    self.send_message(player);
                    allowed_move = false;
                }
            }
            _ => {}
        }

        if allowed_move {
            self.last_value = current.clone();
            self.update(to_set, player, allowed);
        }
        allowed_move
    }
}

impl ExitHandler {
    /// Release the stored state, as `FlagValueChangeHandler#onClearValue` does.
    fn on_clear_value(&mut self, _set: &dyn ApplicableRegionSet) {
        self.last_value = None;
        self.stored_message = None;
        self.exit_via_teleport = false;
    }
}

/// `invincible`.
#[derive(Debug, Default)]
pub struct InvincibilityHandler {
    invincibility: Option<State>,
}

impl Handler for InvincibilityHandler {
    fn initialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        self.invincibility = set
            .query_value(Some(&subject(player)), &builtin::INVINCIBILITY)
            .and_then(|v| v.as_state());
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        to: &Location,
        to_set: &dyn ApplicableRegionSet,
        _changes: BoundaryChanges<'_>,
        _move_type: MoveType,
    ) -> bool {
        self.initialize(player, to, to_set);
        true
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
        self.invincibility = None;
    }

    fn invincibility(&self) -> Option<State> {
        self.invincibility
    }
}

impl InvincibilityHandler {
    /// The invincibility that applies to `player`.
    ///
    /// Port of `InvincibilityFlag#getInvincibility`, which lets
    /// `worldguard.god.override-regions` turn a `DENY` back into "unset".
    pub fn effective(&self, player: &dyn LocalPlayer) -> Option<State> {
        if self.invincibility == Some(State::Deny)
            && player.has_permission("worldguard.god.override-regions")
        {
            return None;
        }
        self.invincibility
    }
}

/// `/wg god`, independent of any region.
#[derive(Debug)]
pub struct GodModeHandler;

impl Handler for GodModeHandler {
    fn initialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }
}

/// `default.pumpkin-scuba`, independent of any region.
#[derive(Debug, Default)]
pub struct WaterBreathingHandler;

impl Handler for WaterBreathingHandler {
    fn initialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }
}

/// `greeting` / `greeting-title`.
#[derive(Debug, Default)]
pub struct GreetingHandler {
    last_messages: Vec<String>,
    last_titles: Vec<String>,
    synced: bool,
    seen_revision: u64,
    last_regions: Vec<Arc<ProtectedRegion>>,
}

fn same_region_set(a: &[Arc<ProtectedRegion>], b: &[Arc<ProtectedRegion>]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| Arc::ptr_eq(x, y))
}

/// Collect a message flag's values, including the per-region ones that the
/// winning set does not surface.
fn collect_values(
    to_set: &dyn ApplicableRegionSet,
    player: &Arc<dyn LocalPlayer>,
    flag: &Arc<dyn crate::protection::flags::flag::Flag>,
) -> Vec<String> {
    let mut all: Vec<String> = to_set
        .query_all_values(Some(&subject(player)), flag)
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    // Due to flag priorities the lower-priority values are not in the winning
    // set, so they are collected separately.
    for region in to_set.regions() {
        if let Some(value) = region.flag(flag)
            && let Some(text) = value.as_str()
        {
            all.push(text.to_string());
        }
    }
    all.sort();
    all.dedup();
    all
}

impl Handler for GreetingHandler {
    /// `GreetingFlag` has no `initialize` override, so the message stack
    /// deliberately starts empty and the first crossing greets.
    fn initialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
        self.synced = false;
        self.last_regions.clear();
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        to_set: &dyn ApplicableRegionSet,
        changes: BoundaryChanges<'_>,
        _move_type: MoveType,
    ) -> bool {
        let rev = crate::protection::regions::region_revision();
        let current_regions = to_set.regions();
        if self.synced
            && self.seen_revision == rev
            && changes.0.is_empty()
            && changes.1.is_empty()
            && same_region_set(&self.last_regions, &current_regions)
        {
            return true;
        }
        let messages = collect_values(to_set, player, &builtin::GREET_MESSAGE);
        // Send the first message that is not already in the previous stack.
        if let Some(message) = messages
            .iter()
            .find(|m| !self.last_messages.contains(m))
            .cloned()
        {
            send_chat(player, &message);
        }
        self.last_messages = messages;

        let titles = collect_values(to_set, player, &builtin::GREET_TITLE);
        if let Some(title) = titles
            .iter()
            .find(|t| !self.last_titles.contains(t))
            .cloned()
        {
            send_title(player, &title);
        }
        self.last_titles = titles;
        self.last_regions = current_regions;
        self.seen_revision = rev;
        self.synced = true;

        true
    }
}

/// `farewell` / `farewell-title`, the mirror of [`GreetingHandler`].
#[derive(Debug, Default)]
pub struct FarewellHandler {
    last_messages: Vec<String>,
    last_titles: Vec<String>,
    synced: bool,
    seen_revision: u64,
    last_regions: Vec<Arc<ProtectedRegion>>,
}

impl Handler for FarewellHandler {
    fn initialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        self.last_messages = collect_values(set, player, &builtin::FAREWELL_MESSAGE);
        self.last_titles = collect_values(set, player, &builtin::FAREWELL_TITLE);
        self.last_regions = set.regions();
        self.seen_revision = crate::protection::regions::region_revision();
        self.synced = true;
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
        self.synced = false;
        self.last_regions.clear();
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        to_set: &dyn ApplicableRegionSet,
        changes: BoundaryChanges<'_>,
        _move_type: MoveType,
    ) -> bool {
        let rev = crate::protection::regions::region_revision();
        let current_regions = to_set.regions();
        if self.synced
            && self.seen_revision == rev
            && changes.0.is_empty()
            && changes.1.is_empty()
            && same_region_set(&self.last_regions, &current_regions)
        {
            return true;
        }
        // The farewell sends the first message that has just gone away.
        let messages = collect_values(to_set, player, &builtin::FAREWELL_MESSAGE);
        if let Some(message) = self
            .last_messages
            .iter()
            .find(|m| !messages.contains(m))
            .cloned()
        {
            send_chat(player, &message);
        }
        self.last_messages = messages;

        let titles = collect_values(to_set, player, &builtin::FAREWELL_TITLE);
        if let Some(title) = self
            .last_titles
            .iter()
            .find(|t| !titles.contains(t))
            .cloned()
        {
            send_title(player, &title);
        }
        self.last_titles = titles;
        self.last_regions = current_regions;
        self.seen_revision = rev;
        self.synced = true;

        true
    }
}

/// `notify-enter`.
#[derive(Debug, Default)]
pub struct NotifyEntryHandler {
    last_value: Option<bool>,
}

/// The `WG: <cause> <description>` notification component.
///
/// Port of `com.sk89q.worldguard.util.formatting.component.Notify`.
fn notify(cause: &str, description: &str) -> TextComponent {
    TextComponent::colored("WG: ", Color::Gray)
        .append(TextComponent::colored(cause, Color::LightPurple))
        .append(TextComponent::colored(description, Color::Gold))
}

impl Handler for NotifyEntryHandler {
    fn initialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        self.last_value = set
            .query_value(None, &builtin::NOTIFY_ENTER)
            .and_then(|v| v.as_bool());
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        to_set: &dyn ApplicableRegionSet,
        _changes: BoundaryChanges<'_>,
        _move_type: MoveType,
    ) -> bool {
        let current = to_set
            .query_value(None, &builtin::NOTIFY_ENTER)
            .and_then(|v| v.as_bool());
        if current == Some(true) && self.last_value != Some(true) {
            let list: Vec<String> = to_set
                .regions()
                .iter()
                .map(|r| r.id().to_string())
                .collect();
            crate::world_guard::broadcast_component(&notify(
                &player.name(),
                &format!(" entered NOTIFY region: {}", list.join(", ")),
            ));
        }
        self.last_value = current;
        true
    }
}

/// `notify-leave`.
#[derive(Debug, Default)]
pub struct NotifyExitHandler {
    last_value: Option<bool>,
}

impl Handler for NotifyExitHandler {
    fn initialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        self.last_value = set
            .query_value(None, &builtin::NOTIFY_LEAVE)
            .and_then(|v| v.as_bool());
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        to_set: &dyn ApplicableRegionSet,
        _changes: BoundaryChanges<'_>,
        _move_type: MoveType,
    ) -> bool {
        let current = to_set
            .query_value(None, &builtin::NOTIFY_LEAVE)
            .and_then(|v| v.as_bool());
        // The exit notify fires when the value disappears.
        if current.is_none() && self.last_value == Some(true) {
            crate::world_guard::broadcast_component(&notify(&player.name(), " left NOTIFY region"));
        }
        self.last_value = current;
        true
    }
}

/// `game-mode`.
#[derive(Debug, Default)]
pub struct GameModeHandler {
    original: Option<GameMode>,
    applied: Option<GameMode>,
}

impl Handler for GameModeHandler {
    fn initialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        self.update(player, set);
    }

    fn uninitialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        self.update(player, set);
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        to_set: &dyn ApplicableRegionSet,
        _changes: BoundaryChanges<'_>,
        _move_type: MoveType,
    ) -> bool {
        self.update(player, to_set);
        true
    }
}

impl GameModeHandler {
    /// Port of `GameModeFlag#updateGameMode`.
    fn update(&mut self, player: &Arc<dyn LocalPlayer>, set: &dyn ApplicableRegionSet) {
        let value = set
            .query_value(Some(&subject(player)), &builtin::GAME_MODE)
            .and_then(|v| match v {
                FlagValue::GameMode(mode) => Some(mode),
                _ => None,
            });

        match value {
            None => {
                // Leaving the region restores whatever the player had.
                if let Some(original) = self.original.take()
                    && player.game_mode() != original
                {
                    player.set_game_mode(original);
                }
                self.applied = None;
            }
            Some(mode) => {
                if player.game_mode() != mode {
                    if self.original.is_none() {
                        self.original = Some(player.game_mode());
                    }
                    player.set_game_mode(mode);
                } else if self.original.is_none() {
                    self.original = Some(player.game_mode());
                }
                self.applied = Some(mode);
            }
        }
    }

    /// The game mode the player had before the flag applied.
    pub fn original_game_mode(&self) -> Option<GameMode> {
        self.original
    }

    /// The game mode the flag last applied.
    pub fn set_game_mode(&self) -> Option<GameMode> {
        self.applied
    }
}

/// `time-lock`.
#[derive(Debug, Default)]
pub struct TimeLockHandler {
    initial: Option<(i64, bool)>,
    last: Option<String>,
}

/// Parse a `time-lock` value, matching Java's `([+\-])?\d+` validation.
fn parse_time_lock(value: &str) -> Option<(i64, bool)> {
    let (negative, digits) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value.strip_prefix('+').unwrap_or(value)),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let ticks: i64 = digits.parse().ok()?;
    Some((
        if negative { -ticks } else { ticks },
        value.starts_with(['+', '-']),
    ))
}

impl Handler for TimeLockHandler {
    fn initialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        self.update(player, set);
    }

    fn uninitialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
        self.restore(player);
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        to_set: &dyn ApplicableRegionSet,
        _changes: BoundaryChanges<'_>,
        _move_type: MoveType,
    ) -> bool {
        self.update(player, to_set);
        true
    }
}

impl TimeLockHandler {
    fn restore(&mut self, player: &Arc<dyn LocalPlayer>) {
        if let Some((time, relative)) = self.initial.take() {
            if time == 0 && relative {
                player.reset_player_time();
            } else {
                player.set_player_time(time, relative);
            }
        }
        self.last = None;
    }

    fn update(&mut self, player: &Arc<dyn LocalPlayer>, set: &dyn ApplicableRegionSet) {
        let value = set
            .query_value(Some(&subject(player)), &builtin::TIME_LOCK)
            .and_then(|v| v.as_str().map(str::to_string));
        if value == self.last {
            return;
        }
        match value.as_deref() {
            Some(value) => {
                if self.last.is_none() {
                    self.initial = Some((
                        player.player_time_offset(),
                        player.is_player_time_relative(),
                    ));
                }
                if let Some((ticks, relative)) = parse_time_lock(value) {
                    player.set_player_time(ticks, relative);
                }
            }
            None => self.restore(player),
        }
        self.last = value;
    }
}

/// `weather-lock`.
#[derive(Debug, Default)]
pub struct WeatherLockHandler {
    initial: Option<WeatherType>,
    last: Option<WeatherType>,
}

impl Handler for WeatherLockHandler {
    fn initialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        set: &dyn ApplicableRegionSet,
    ) {
        self.update(player, set);
    }

    fn uninitialize(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
        self.restore(player);
    }

    fn on_cross_boundary(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        _from: &Location,
        _to: &Location,
        to_set: &dyn ApplicableRegionSet,
        _changes: BoundaryChanges<'_>,
        _move_type: MoveType,
    ) -> bool {
        self.update(player, to_set);
        true
    }
}

impl WeatherLockHandler {
    fn restore(&mut self, player: &Arc<dyn LocalPlayer>) {
        if self.last.take().is_some() {
            match self.initial.take() {
                Some(initial) => player.set_player_weather(initial),
                None => player.reset_player_weather(),
            }
        }
    }

    fn update(&mut self, player: &Arc<dyn LocalPlayer>, set: &dyn ApplicableRegionSet) {
        let weather = set
            .query_value(Some(&subject(player)), &builtin::WEATHER_LOCK)
            .and_then(|value| match value {
                FlagValue::WeatherType(weather) => Some(weather),
                _ => None,
            });
        if weather == self.last {
            return;
        }
        match weather {
            Some(weather) => {
                if self.last.is_none() {
                    self.initial = player.player_weather_override();
                }
                player.set_player_weather(weather);
            }
            None => self.restore(player),
        }
        self.last = weather;
    }

    /// The weather the player had before the flag applied.
    pub fn initial_weather(&self) -> Option<WeatherType> {
        self.initial
    }
}

/// `heal-*` and `feed-*`.
///
/// Port of `HealFlag` and `FeedFlag`, which share their shape: an amount, a
/// delay, and two clamped bounds.
#[derive(Debug)]
pub enum VitalsHandler {
    Heal,
    Feed,
}

type VitalsFlags = (
    Arc<dyn crate::protection::flags::flag::Flag>,
    Arc<dyn crate::protection::flags::flag::Flag>,
    Arc<dyn crate::protection::flags::flag::Flag>,
    Arc<dyn crate::protection::flags::flag::Flag>,
);
impl VitalsHandler {
    fn flags(&self) -> VitalsFlags {
        match self {
            VitalsHandler::Heal => (
                builtin::HEAL_AMOUNT.clone(),
                builtin::HEAL_DELAY.clone(),
                builtin::MIN_HEAL.clone(),
                builtin::MAX_HEAL.clone(),
            ),
            VitalsHandler::Feed => (
                builtin::FEED_AMOUNT.clone(),
                builtin::FEED_DELAY.clone(),
                builtin::MIN_FOOD.clone(),
                builtin::MAX_FOOD.clone(),
            ),
        }
    }
}

impl Handler for VitalsHandler {
    fn initialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }

    fn uninitialize(
        &mut self,
        _player: &Arc<dyn LocalPlayer>,
        _current: &Location,
        _set: &dyn ApplicableRegionSet,
    ) {
    }

    fn tick(
        &mut self,
        player: &Arc<dyn LocalPlayer>,
        set: &dyn ApplicableRegionSet,
        now: Instant,
        last_vitals: &RwLock<Option<Instant>>,
        invincible: bool,
    ) {
        let (amount_flag, delay_flag, min_flag, max_flag) = self.flags();
        let subj = &subject(player);

        let amount = set
            .query_value(Some(subj), &amount_flag)
            .and_then(|v| v.as_int());
        let delay = set
            .query_value(Some(subj), &delay_flag)
            .and_then(|v| v.as_int());

        let (Some(amount), Some(delay)) = (amount, delay) else {
            return;
        };
        if amount == 0 || delay < 0 {
            return;
        }

        // A dead player is not healed, and a negative amount must not damage an
        // invincible or non-survival player.
        match self {
            VitalsHandler::Heal if player.health() <= 0.0 => return,
            _ => {}
        }
        if amount < 0
            && (!matches!(player.game_mode(), GameMode::Survival | GameMode::Adventure)
                || invincible)
        {
            return;
        }

        let (current, default_max) = match self {
            VitalsHandler::Heal => (player.health(), player.max_health()),
            VitalsHandler::Feed => (player.food_level() as f64, 20.0),
        };
        let max = set
            .query_value(Some(subj), &max_flag)
            .and_then(|v| match self {
                VitalsHandler::Heal => v.as_double(),
                VitalsHandler::Feed => v.as_int().map(|i| i as f64),
            })
            .unwrap_or(default_max)
            .min(default_max);
        let min = set
            .query_value(Some(subj), &min_flag)
            .and_then(|v| match self {
                VitalsHandler::Heal => v.as_double(),
                VitalsHandler::Feed => v.as_int().map(|i| i as f64),
            })
            .unwrap_or(0.0)
            .min(default_max);

        // Already at the ceiling and healing.
        if amount > 0 && current >= max {
            return;
        }

        let last = *last_vitals.read().expect("vitals");
        let due = last.is_none_or(|seen| {
            now.duration_since(seen) >= Duration::from_secs(delay.max(0) as u64)
        });
        if delay > 0 && !due {
            return;
        }

        let target = if delay == 0 {
            if amount > 0 { max } else { min }
        } else {
            (current + f64::from(amount)).max(min).min(max)
        };
        match self {
            VitalsHandler::Heal => {
                player.set_health(target);
            }
            VitalsHandler::Feed => {
                player.set_food_level(target as i32);
                player.set_saturation(player.food_level() as f64);
            }
        }
        *last_vitals.write().expect("vitals") = Some(now);
    }
}

/// Port of `MessagingUtil::sendStringToChat`: expand macros, then split on
/// newlines and print each line.
fn send_chat(player: &Arc<dyn LocalPlayer>, message: &str) {
    let expanded = replace_color_macros(message);
    for line in expanded.split('\n') {
        player.print_raw(line);
    }
}

/// Port of `MessagingUtil::sendStringToTitle`: the first newline separates the
/// title from the subtitle.
fn send_title(player: &Arc<dyn LocalPlayer>, message: &str) {
    let expanded = replace_color_macros(message);
    match expanded.split_once('\n') {
        Some((title, subtitle)) => player.send_title(title.trim(), Some(subtitle.trim())),
        None => player.send_title(expanded.trim(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_player::{Actor, GameMode, LocalPlayer, WeatherType};
    use crate::text::TextComponent;
    use crate::util::locations::Location;

    /// A configurable player so the handlers can be exercised.
    #[derive(Debug)]
    struct TestPlayer {
        name: String,
        id: uuid::Uuid,
        health: RwLock<f64>,
        max_health: f64,
        food: RwLock<i32>,
        game_mode: RwLock<GameMode>,
        permissions: RwLock<Vec<String>>,
        messages: RwLock<Vec<String>>,
        titles: RwLock<Vec<(String, Option<String>)>>,
        player_time: RwLock<Option<(i64, bool)>>,
        weather: RwLock<WeatherType>,
        location: RwLock<Location>,
    }

    impl TestPlayer {
        fn new(name: &str) -> Self {
            Self {
                name: name.to_string(),
                id: uuid::Uuid::from_u128(1),
                health: RwLock::new(10.0),
                max_health: 20.0,
                food: RwLock::new(10),
                game_mode: RwLock::new(GameMode::Survival),
                permissions: RwLock::new(Vec::new()),
                messages: RwLock::new(Vec::new()),
                titles: RwLock::new(Vec::new()),
                player_time: RwLock::new(None),
                weather: RwLock::new(WeatherType::Clear),
                location: RwLock::new(Location::new("world", 0.0, 0.0, 0.0)),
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
        fn location(&self) -> Location {
            self.location.read().expect("loc").clone()
        }
        fn has_permission(&self, p: &str) -> bool {
            self.permissions
                .read()
                .expect("perms")
                .iter()
                .any(|x| x == p)
        }
        fn has_group(&self, _g: &str) -> bool {
            false
        }
        fn kick(&self, _m: &str) {}
        fn ban(&self, _m: &str) {}
        fn health(&self) -> f64 {
            *self.health.read().expect("health")
        }
        fn set_health(&self, health: f64) {
            *self.health.write().expect("health") = health;
        }
        fn max_health(&self) -> f64 {
            self.max_health
        }
        fn food_level(&self) -> i32 {
            *self.food.read().expect("food")
        }
        fn set_food_level(&self, level: i32) {
            *self.food.write().expect("food") = level;
        }
        fn saturation(&self) -> f64 {
            5.0
        }
        fn set_saturation(&self, _s: f64) {}
        fn exhaustion(&self) -> f64 {
            0.0
        }
        fn set_exhaustion(&self, _e: f64) {}
        fn game_mode(&self) -> GameMode {
            *self.game_mode.read().expect("mode")
        }
        fn set_game_mode(&self, mode: GameMode) {
            *self.game_mode.write().expect("mode") = mode;
        }
        fn fire_ticks(&self) -> i32 {
            0
        }
        fn set_fire_ticks(&self, _t: i32) {}
        fn reset_fall_distance(&self) {}
        fn player_weather(&self) -> WeatherType {
            *self.weather.read().expect("weather")
        }
        fn set_player_weather(&self, weather: WeatherType) {
            *self.weather.write().expect("weather") = weather;
        }
        fn reset_player_weather(&self) {
            *self.weather.write().expect("weather") = WeatherType::Clear;
        }
        fn is_player_time_relative(&self) -> bool {
            self.player_time
                .read()
                .expect("time")
                .map(|(_, relative)| relative)
                .unwrap_or(false)
        }
        fn player_time_offset(&self) -> i64 {
            self.player_time
                .read()
                .expect("time")
                .map(|(time, _)| time)
                .unwrap_or(0)
        }
        fn set_player_time(&self, time: i64, relative: bool) {
            *self.player_time.write().expect("time") = Some((time, relative));
        }
        fn reset_player_time(&self) {
            *self.player_time.write().expect("time") = None;
        }
        fn teleport(&self, location: &Location, _s: Option<&str>, _f: Option<&str>) {
            *self.location.write().expect("loc") = location.clone();
        }
        fn print_raw(&self, message: &str) {
            self.messages
                .write()
                .expect("msgs")
                .push(message.to_string());
        }
        fn print_component(&self, _c: &TextComponent) {}
        fn print_debug(&self, _m: &str) {}
        fn print_info(&self, _m: &str) {}
        fn print_warning(&self, _m: &str) {}
        fn print_error(&self, _m: &str) {}
        fn send_title(&self, title: &str, subtitle: Option<&str>) {
            self.titles
                .write()
                .expect("titles")
                .push((title.to_string(), subtitle.map(str::to_string)));
        }
    }

    fn player(name: &str) -> Arc<TestPlayer> {
        Arc::new(TestPlayer::new(name))
    }

    fn handle(player: &Arc<TestPlayer>) -> Arc<dyn LocalPlayer> {
        player.clone()
    }

    fn cube(id: &str) -> Arc<ProtectedRegion> {
        ProtectedRegion::cuboid(
            id,
            crate::util::vector::BlockVector3::new(0, 0, 0),
            crate::util::vector::BlockVector3::new(10, 10, 10),
        )
        .unwrap()
    }

    #[test]
    fn move_type_cancellability_matches_java() {
        assert!(!MoveType::Respawn.is_cancellable());
        assert!(MoveType::Teleport.is_cancellable());
        assert!(!MoveType::OtherNonCancellable.is_cancellable());
        assert!(MoveType::OtherCancellable.is_cancellable());
        assert!(MoveType::Respawn.is_teleport());
        assert!(MoveType::Teleport.is_teleport());
        assert!(!MoveType::Move.is_teleport());
    }

    #[test]
    fn time_lock_grammar_matches_java() {
        assert_eq!(parse_time_lock("1000"), Some((1000, false)));
        assert_eq!(parse_time_lock("+1000"), Some((1000, true)));
        assert_eq!(parse_time_lock("-1000"), Some((-1000, true)));
        assert_eq!(parse_time_lock(""), None);
        assert_eq!(parse_time_lock("abc"), None);
        assert_eq!(parse_time_lock("10a"), None);
    }

    #[test]
    fn sessions_are_created_once_per_player() {
        let player = player("Steve");
        let handle = handle(&player);
        let manager = SessionManager::new();
        assert!(manager.get_if_present(&handle).is_none());
        let a = manager.get(&handle);
        let b = manager.get(&handle);
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(manager.size(), 1);
    }

    #[test]
    fn bypass_needs_a_session() {
        let player = player("Steve");
        let handle = handle(&player);
        let manager = SessionManager::new();
        assert!(!manager.has_bypass(&handle, "world", |_, _| true));
        let _session = manager.get(&handle);
        assert!(manager.has_bypass(&handle, "world", |_, _| true));
        // A different world is a different cache key, so the answer is fresh.
        assert!(!manager.has_bypass(&handle, "nether", |_, _| false));
    }

    #[test]
    fn a_disabled_bypass_short_circuits_the_permission() {
        let player = player("Steve");
        let handle = handle(&player);
        let manager = SessionManager::new();
        let session = manager.get(&handle);
        session.set_bypass_disabled(true);
        assert!(!manager.has_bypass(&handle, "world", |_, _| true));
    }

    #[test]
    fn a_new_session_starts_disabled_when_the_config_says_so() {
        // `regions.disable-bypass-by-default`. Java seeds the field in `Session`'s
        // constructor, so the setting has to reach a session that has not been touched. It
        // used to be parsed and then never applied, which made the setting do nothing.
        let player = player("Steve");
        let handle = handle(&player);
        let manager = SessionManager::new();
        manager.set_disable_default_bypass(true);
        assert!(manager.get(&handle).has_bypass_disabled());
        assert!(!manager.has_bypass(&handle, "world", |_, _| true));
    }

    #[test]
    fn a_new_session_starts_enabled_when_the_config_does_not_say_otherwise() {
        let player = player("Steve");
        let handle = handle(&player);
        let manager = SessionManager::new();
        assert!(!manager.get(&handle).has_bypass_disabled());
    }

    #[test]
    fn the_uuid_keyed_question_agrees_with_the_player_keyed_one() {
        // `has_bypass_for` exists only because a Pumpkin `LocalPlayer` owns a host handle
        // that cannot be cloned out, so the listener holding the player and the permission
        // test wanting a `LocalPlayer` cannot be the same value. It is a second door into
        // the same logic, and two doors into one decision is exactly where they drift, so
        // they are held to the same answer here.
        let player = player("Steve");
        let handle = handle(&player);
        let manager = SessionManager::new();

        for granted in [true, false] {
            let _ = manager.get(&handle);
            assert_eq!(
                manager.has_bypass_for(handle.unique_id(), "world", || granted),
                manager.has_bypass(&handle, "world", |_, _| granted),
                "the two entry points disagree with the permission answered {granted}",
            );
        }
    }

    #[test]
    fn the_uuid_keyed_question_honours_a_disabled_bypass() {
        let player = player("Steve");
        let handle = handle(&player);
        let manager = SessionManager::new();
        manager.get(&handle).set_bypass_disabled(true);
        assert!(!manager.has_bypass_for(handle.unique_id(), "world", || true));
    }

    #[test]
    fn the_uuid_keyed_question_needs_a_session_too() {
        let player = player("Steve");
        let handle = handle(&player);
        let manager = SessionManager::new();
        assert!(!manager.has_bypass_for(handle.unique_id(), "world", || true));
        assert!(manager.session_for(handle.unique_id()).is_none());
        let _ = manager.get(&handle);
        assert!(manager.session_for(handle.unique_id()).is_some());
    }

    #[test]
    fn bypass_answers_are_cached() {
        let player = player("Steve");
        let handle = handle(&player);
        let manager = SessionManager::new();
        let _session = manager.get(&handle);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        for _ in 0..3 {
            manager.has_bypass(&handle, "world", |_, _| {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                true
            });
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn entry_blocks_a_denied_move_and_shows_the_message() {
        let region = cube("region");
        region.set_flag(&builtin::ENTRY, Some(FlagValue::State(State::Deny)));
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &set);

        let destination = crate::util::locations::Location::new("world", 5.0, 5.0, 5.0);
        let denied = session.test_move_to(&handle, &destination, &set, MoveType::Move, false);
        assert_eq!(denied, Some(session.last_valid()));
        assert!(!player.messages.read().expect("msgs").is_empty());
    }

    /// A boundary refusal is reported as bypassable on its own, and its message is sent
    /// only by the explicit announcement pass.
    #[test]
    fn an_entry_denial_is_bypassable_and_announced_once() {
        let region = cube("region");
        region.set_flag(&builtin::ENTRY, Some(FlagValue::State(State::Deny)));
        let inside = crate::protection::RegionResultSet::new(vec![region], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);

        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &outside);

        let destination = crate::util::locations::Location::new("world", 5.0, 5.0, 5.0);
        assert_eq!(
            session.check_move(&handle, &destination, &inside, MoveType::Move, false),
            MoveDenial::Bypassable
        );
        assert!(player.messages.read().expect("msgs").is_empty());

        session.announce_boundary_denial(&handle, &destination, &inside, MoveType::Move);
        assert_eq!(player.messages.read().expect("msgs").len(), 1);
    }

    #[test]
    fn entry_allows_an_allowed_move_and_records_it() {
        let region = cube("region");
        region.set_flag(&builtin::ENTRY, Some(FlagValue::State(State::Allow)));
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &set);

        let destination = crate::util::locations::Location::new("world", 5.0, 5.0, 5.0);
        assert_eq!(
            session.test_move_to(&handle, &destination, &set, MoveType::Move, false),
            None
        );
        assert_eq!(session.last_valid(), destination);
    }

    #[test]
    fn proposed_boundary_effects_wait_for_observed_position() {
        let region = cube("region");
        region.set_flag(
            &builtin::GREET_MESSAGE,
            Some(FlagValue::String("hello".into())),
        );
        region.set_flag(&builtin::EXIT, Some(FlagValue::State(State::Deny)));
        let inside = crate::protection::RegionResultSet::new(vec![region], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);
        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &outside);
        let from = session.last_valid();
        let destination = Location::new("world", 5.0, 5.0, 5.0);

        assert!(
            session
                .validate_move_with_bypass(
                    &handle,
                    &destination,
                    &inside,
                    MoveType::Move,
                    false,
                    false
                )
                .is_none()
        );
        assert_eq!(session.last_valid(), from);
        assert!(player.messages.read().unwrap().is_empty());
        // Cancellation or redirection leaves the session at the actual origin.
        session.test_move_to(
            &handle,
            &from,
            &outside,
            MoveType::OtherNonCancellable,
            false,
        );
        assert!(player.messages.read().unwrap().is_empty());

        session.test_move_to(
            &handle,
            &destination,
            &inside,
            MoveType::OtherNonCancellable,
            false,
        );
        assert_eq!(session.last_valid(), destination);
        assert_eq!(player.messages.read().unwrap().as_slice(), &["hello"]);
        assert!(
            session
                .validate_move_with_bypass(&handle, &from, &outside, MoveType::Move, false, false)
                .is_some()
        );
        assert_eq!(session.last_valid(), destination);
        assert!(
            session
                .validate_move_with_bypass(&handle, &from, &outside, MoveType::Move, false, true)
                .is_none()
        );
    }

    #[test]
    fn bypass_exempts_entry_and_exit_but_updates_exit_state() {
        let region = cube("region");
        region.set_flag(&builtin::ENTRY, Some(FlagValue::State(State::Deny)));
        region.set_flag(&builtin::EXIT, Some(FlagValue::State(State::Deny)));
        let inside = crate::protection::RegionResultSet::new(vec![region], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);
        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &outside);
        let in_region = Location::new("world", 5.0, 5.0, 5.0);
        let away = Location::new("world", 50.0, 5.0, 50.0);
        assert!(
            session
                .test_move_to(&handle, &in_region, &inside, MoveType::Move, false)
                .is_some()
        );
        assert!(
            session
                .test_move_to_with_bypass(&handle, &in_region, &inside, MoveType::Move, false, true)
                .is_none()
        );
        assert!(
            session
                .test_move_to(&handle, &away, &outside, MoveType::Move, false)
                .is_some()
        );
        assert!(
            session
                .test_move_to_with_bypass(&handle, &away, &outside, MoveType::Move, false, true)
                .is_none()
        );
    }

    #[test]
    fn entering_exit_allow_from_unset_is_not_denied() {
        let region = cube("region");
        region.set_flag(&builtin::EXIT, Some(FlagValue::State(State::Allow)));
        let inside = crate::protection::RegionResultSet::new(vec![region], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);
        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &outside);
        assert!(
            session
                .test_move_to(
                    &handle,
                    &Location::new("world", 5.0, 5.0, 5.0),
                    &inside,
                    MoveType::Move,
                    false
                )
                .is_none()
        );
    }

    #[test]
    fn exit_overrides_allow_leaving_a_denied_region() {
        let region = cube("region");
        region.set_flag(&builtin::EXIT, Some(FlagValue::State(State::Deny)));
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        // The override is queried against the *destination* set, so it has to
        // live on a region that is still in scope once the player walks out.
        let global = crate::protection::regions::ProtectedRegion::global("__global__").unwrap();
        global.set_flag(&builtin::EXIT_OVERRIDE, Some(FlagValue::Bool(true)));
        let outside = crate::protection::RegionResultSet::new(vec![], Some(global));

        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &outside);

        let in_region = crate::util::locations::Location::new("world", 5.0, 5.0, 5.0);
        session.test_move_to(&handle, &in_region, &set, MoveType::Move, false);

        let destination = crate::util::locations::Location::new("world", 50.0, 5.0, 50.0);
        assert_eq!(
            session.test_move_to(&handle, &destination, &outside, MoveType::Move, false),
            None
        );
    }

    #[test]
    fn exit_denies_leaving_without_an_override() {
        // The flag only acts on a *change*, so the real sequence is: stand
        // outside, walk in, then try to walk out.
        let region = cube("region");
        region.set_flag(&builtin::EXIT, Some(FlagValue::State(State::Deny)));
        let inside = crate::protection::RegionResultSet::new(vec![region], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);

        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &outside);

        let in_region = crate::util::locations::Location::new("world", 5.0, 5.0, 5.0);
        assert_eq!(
            session.test_move_to(&handle, &in_region, &inside, MoveType::Move, false),
            None,
            "entering a region is not governed by `exit`"
        );

        let away = crate::util::locations::Location::new("world", 50.0, 5.0, 50.0);
        assert!(
            session
                .test_move_to(&handle, &away, &outside, MoveType::Move, false)
                .is_some(),
            "leaving a region that denies exit is refused"
        );
    }

    #[test]
    fn exit_allows_leaving_when_allowed() {
        let region = cube("region");
        region.set_flag(&builtin::EXIT, Some(FlagValue::State(State::Allow)));
        let inside = crate::protection::RegionResultSet::new(vec![region], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);

        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &outside);

        let in_region = crate::util::locations::Location::new("world", 5.0, 5.0, 5.0);
        session.test_move_to(&handle, &in_region, &inside, MoveType::Move, false);

        let away = crate::util::locations::Location::new("world", 50.0, 5.0, 50.0);
        assert_eq!(
            session.test_move_to(&handle, &away, &outside, MoveType::Move, false),
            None
        );
    }

    #[test]
    fn exit_via_teleport_skips_the_check() {
        let region = cube("region");
        region.set_flag(&builtin::EXIT, Some(FlagValue::State(State::Deny)));
        region.set_flag(
            &builtin::EXIT_VIA_TELEPORT,
            Some(FlagValue::State(State::Allow)),
        );
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let outside = crate::protection::RegionResultSet::new(vec![], None);

        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &outside);

        let in_region = crate::util::locations::Location::new("world", 5.0, 5.0, 5.0);
        session.test_move_to(&handle, &in_region, &set, MoveType::Move, false);

        let destination = crate::util::locations::Location::new("world", 50.0, 5.0, 50.0);
        assert_eq!(
            session.test_move_to(&handle, &destination, &outside, MoveType::Teleport, false),
            None
        );
    }

    #[test]
    fn invincibility_handler_respects_the_override_permission() {
        let handler = InvincibilityHandler {
            invincibility: Some(State::Deny),
        };

        let plain = player("Steve");
        assert_eq!(handler.effective(plain.as_ref()), Some(State::Deny));

        let privileged = player("Admin");
        privileged
            .permissions
            .write()
            .expect("perms")
            .push("worldguard.god.override-regions".into());
        assert_eq!(handler.effective(privileged.as_ref()), None);
    }

    #[test]
    fn session_invincibility_combines_handlers() {
        let session = Session::new();
        assert!(!session.is_invincible());

        let allow = InvincibilityHandler {
            invincibility: Some(State::Allow),
        };
        let deny = InvincibilityHandler {
            invincibility: Some(State::Deny),
        };
        session.register("invincibility", Box::new(allow));
        assert!(session.is_invincible());
        session.register("invincibility", Box::new(deny));
        assert!(!session.is_invincible());
    }

    #[test]
    fn invincibility_follows_region_entry_and_exit() {
        let region = cube("region");
        region.set_flag(
            &builtin::INVINCIBILITY,
            Some(FlagValue::State(State::Allow)),
        );
        let inside = crate::protection::RegionResultSet::new(vec![region], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);
        let player = player("Steve");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &outside);
        let destination = Location::new("world", 5.0, 5.0, 5.0);
        assert!(
            session
                .test_move_to(&handle, &destination, &inside, MoveType::Move, false)
                .is_none()
        );
        assert!(session.is_invincible());
        let destination = Location::new("world", 50.0, 5.0, 50.0);
        assert!(
            session
                .test_move_to(&handle, &destination, &outside, MoveType::Move, false)
                .is_none()
        );
        assert!(!session.is_invincible());
    }

    #[test]
    fn heal_flag_restores_health() {
        let region = cube("region");
        region.set_flag(&builtin::HEAL_AMOUNT, Some(FlagValue::Int(20)));
        region.set_flag(&builtin::HEAL_DELAY, Some(FlagValue::Int(0)));
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Steve");
        let handle = handle(&player);
        let session = Session::new();
        session.tick(&handle, &set);
        assert_eq!(player.health(), 20.0);
    }

    #[test]
    fn feed_flag_restores_hunger() {
        let region = cube("region");
        region.set_flag(&builtin::FEED_AMOUNT, Some(FlagValue::Int(20)));
        region.set_flag(&builtin::FEED_DELAY, Some(FlagValue::Int(0)));
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Steve");
        let handle = handle(&player);
        let session = Session::new();
        session.tick(&handle, &set);
        assert_eq!(player.food_level(), 20);
    }

    #[test]
    fn heal_does_not_damage_creative_players() {
        let region = cube("region");
        region.set_flag(&builtin::HEAL_AMOUNT, Some(FlagValue::Int(-5)));
        region.set_flag(&builtin::HEAL_DELAY, Some(FlagValue::Int(0)));
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Steve");
        player.set_game_mode(GameMode::Creative);
        let handle = handle(&player);
        let session = Session::new();
        session.tick(&handle, &set);
        assert_eq!(player.health(), 10.0);
    }

    #[test]
    fn heal_does_not_revive_a_dead_player() {
        let region = cube("region");
        region.set_flag(&builtin::HEAL_AMOUNT, Some(FlagValue::Int(20)));
        region.set_flag(&builtin::HEAL_DELAY, Some(FlagValue::Int(0)));
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Steve");
        player.set_health(0.0);
        let handle = handle(&player);
        let session = Session::new();
        session.tick(&handle, &set);
        assert_eq!(player.health(), 0.0);
    }

    #[test]
    fn game_mode_flag_is_applied_and_reverted() {
        let region = cube("region");
        region.set_flag(
            &builtin::GAME_MODE,
            Some(FlagValue::GameMode(GameMode::Spectator)),
        );
        let inside = crate::protection::RegionResultSet::new(vec![region.clone()], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);

        let player = player("Steve");
        let handle = handle(&player);
        let mut handler = GameModeHandler::default();
        handler.initialize(&handle, &handle.location(), &inside);
        assert_eq!(player.game_mode(), GameMode::Spectator);

        handler.on_cross_boundary(
            &handle,
            &handle.location(),
            &handle.location(),
            &outside,
            (&[], &[]),
            MoveType::Move,
        );
        assert_eq!(player.game_mode(), GameMode::Survival);
    }

    #[test]
    fn time_lock_is_applied_and_cleared() {
        let region = cube("region");
        region.set_flag(&builtin::TIME_LOCK, Some(FlagValue::String("-6000".into())));
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Steve");
        let handle = handle(&player);
        let mut handler = TimeLockHandler::default();
        handler.initialize(&handle, &handle.location(), &set);
        assert_eq!(player.player_time_offset(), -6000);
        assert!(player.is_player_time_relative());

        handler.uninitialize(&handle, &handle.location(), &set);
        assert_eq!(player.player_time_offset(), 0);
    }

    #[test]
    fn leaving_time_and_weather_regions_restores_prior_overrides() {
        let region = cube("region");
        region.set_flag(&builtin::TIME_LOCK, Some(FlagValue::String("+1000".into())));
        region.set_flag(
            &builtin::WEATHER_LOCK,
            Some(FlagValue::WeatherType(WeatherType::Clear)),
        );
        let inside = crate::protection::RegionResultSet::new(vec![region], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);
        let player = player("Steve");
        let handle = handle(&player);
        player.set_player_time(8000, false);
        player.set_player_weather(WeatherType::Downfall);
        let mut time = TimeLockHandler::default();
        let mut weather = WeatherLockHandler::default();
        time.initialize(&handle, &handle.location(), &outside);
        weather.initialize(&handle, &handle.location(), &outside);
        for handler in [
            &mut time as &mut dyn Handler,
            &mut weather as &mut dyn Handler,
        ] {
            handler.on_cross_boundary(
                &handle,
                &handle.location(),
                &handle.location(),
                &inside,
                (&[], &[]),
                MoveType::Move,
            );
        }
        assert_eq!(player.player_time_offset(), 1000);
        assert!(player.is_player_time_relative());
        assert_eq!(player.player_weather(), WeatherType::Clear);
        for handler in [
            &mut time as &mut dyn Handler,
            &mut weather as &mut dyn Handler,
        ] {
            handler.on_cross_boundary(
                &handle,
                &handle.location(),
                &handle.location(),
                &outside,
                (&[], &[]),
                MoveType::Move,
            );
        }
        assert_eq!(player.player_time_offset(), 8000);
        assert!(!player.is_player_time_relative());
        assert_eq!(player.player_weather(), WeatherType::Downfall);
    }

    #[test]
    fn delayed_heal_and_feed_apply_amounts_independently() {
        let region = cube("region");
        for (flag, amount) in [
            (&builtin::HEAL_AMOUNT, 2),
            (&builtin::FEED_AMOUNT, 3),
            (&builtin::HEAL_DELAY, 5),
            (&builtin::FEED_DELAY, 5),
        ] {
            region.set_flag(flag, Some(FlagValue::Int(amount)));
        }
        let set = crate::protection::RegionResultSet::new(vec![region], None);
        let player = player("Steve");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &set);
        session.tick(&handle, &set);
        assert_eq!(player.health(), 12.0);
        assert_eq!(player.food_level(), 13);
        session.tick(&handle, &set);
        assert_eq!(player.health(), 12.0);
        assert_eq!(player.food_level(), 13);
    }

    #[test]
    fn weather_lock_is_applied_and_restored() {
        let region = cube("region");
        region.set_flag(
            &builtin::WEATHER_LOCK,
            Some(FlagValue::WeatherType(WeatherType::Thunder)),
        );
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Steve");
        let handle = handle(&player);
        let mut handler = WeatherLockHandler::default();
        handler.initialize(&handle, &handle.location(), &set);
        assert_eq!(player.player_weather(), WeatherType::Thunder);
        assert_eq!(handler.initial_weather(), Some(WeatherType::Clear));

        handler.uninitialize(&handle, &handle.location(), &set);
        assert_eq!(player.player_weather(), WeatherType::Clear);
    }

    #[test]
    fn greeting_is_sent_once_per_distinct_message() {
        let region = cube("region");
        region.set_flag(
            &builtin::GREET_MESSAGE,
            Some(FlagValue::String("&aHello".into())),
        );
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Steve");
        let handle = handle(&player);
        let mut handler = GreetingHandler::default();
        handler.initialize(&handle, &handle.location(), &set);
        handler.on_cross_boundary(
            &handle,
            &handle.location(),
            &handle.location(),
            &set,
            (&[], &[]),
            MoveType::Move,
        );
        assert_eq!(player.messages.read().expect("msgs").len(), 1);

        // The same region again does not re-greet.
        handler.on_cross_boundary(
            &handle,
            &handle.location(),
            &handle.location(),
            &set,
            (&[], &[]),
            MoveType::Move,
        );
        assert_eq!(player.messages.read().expect("msgs").len(), 1);
    }

    #[test]
    fn farewell_fires_when_the_message_goes_away() {
        let region = cube("region");
        region.set_flag(
            &builtin::FAREWELL_MESSAGE,
            Some(FlagValue::String("&cBye".into())),
        );
        let inside = crate::protection::RegionResultSet::new(vec![region], None);
        let outside = crate::protection::RegionResultSet::new(vec![], None);

        let player = player("Steve");
        let handle = handle(&player);
        let mut handler = FarewellHandler::default();
        handler.initialize(&handle, &handle.location(), &inside);
        handler.on_cross_boundary(
            &handle,
            &handle.location(),
            &handle.location(),
            &outside,
            (&[], &[]),
            MoveType::Move,
        );
        assert_eq!(player.messages.read().expect("msgs").len(), 1);
        assert_eq!(player.messages.read().expect("msgs")[0], "§cBye");
    }

    #[test]
    fn titles_split_on_the_first_newline() {
        let region = cube("region");
        region.set_flag(
            &builtin::GREET_TITLE,
            Some(FlagValue::String("Title\nSubtitle".into())),
        );
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Steve");
        let handle = handle(&player);
        let mut handler = GreetingHandler::default();
        handler.initialize(&handle, &handle.location(), &set);
        handler.on_cross_boundary(
            &handle,
            &handle.location(),
            &handle.location(),
            &set,
            (&[], &[]),
            MoveType::Move,
        );
        let titles = player.titles.read().expect("titles");
        assert_eq!(titles.len(), 1);
        assert_eq!(
            titles[0],
            ("Title".to_string(), Some("Subtitle".to_string()))
        );
    }

    #[test]
    fn a_non_cancellable_move_is_not_blocked() {
        let region = cube("region");
        region.set_flag(&builtin::ENTRY, Some(FlagValue::State(State::Deny)));
        let set = crate::protection::RegionResultSet::new(vec![region], None);

        let player = player("Alex");
        let handle = handle(&player);
        let session = Session::new();
        session.initialize(&handle, &set);

        let destination = crate::util::locations::Location::new("world", 5.0, 5.0, 5.0);
        assert_eq!(
            session.test_move_to(&handle, &destination, &set, MoveType::Respawn, false),
            None
        );
    }

    #[test]
    fn a_console_actor_needs_no_player() {
        let console = crate::local_player::ConsoleActor::named_actor("CONSOLE");
        let _actor: Arc<dyn Actor> = console;
    }

    #[test]
    fn cached_bypass_and_disable_permission_cache_work_without_blocking() {
        let manager = SessionManager::new();
        let p = player("Cached");
        let handle = handle(&p);
        let id = handle.unique_id();

        // No session yet -> short-circuits to Some(false).
        assert_eq!(manager.cached_bypass(id, "world"), Some(false));

        let _session = manager.get(&handle);
        assert_eq!(manager.cached_bypass(id, "world"), None);

        manager.cache_bypass(id, "world", true);
        assert_eq!(manager.cached_bypass(id, "world"), Some(true));
        assert_eq!(manager.cached_bypass(id, "nether"), None);

        // Disabling bypass on the session overrides the cache immediately.
        manager.get(&handle).set_bypass_disabled(true);
        assert_eq!(manager.cached_bypass(id, "world"), Some(false));
        manager.get(&handle).set_bypass_disabled(false);
        assert_eq!(manager.cached_bypass(id, "world"), Some(true));

        // Disabling the permission cache clears cached entries and skips future stores.
        manager.set_disable_permission_cache(true);
        assert_eq!(manager.cached_bypass(id, "world"), None);
        manager.cache_bypass(id, "world", true);
        assert_eq!(manager.cached_bypass(id, "world"), None);
    }

    #[test]
    fn session_refresh_tracks_region_revision_changes() {
        let p = player("Stationary");
        let handle = handle(&p);
        let session = Session::new();
        let empty = crate::protection::RegionResultSet::new(vec![], None);
        session.initialize(&handle, &empty);

        let rev_before = crate::protection::regions::region_revision();
        assert!(!session.should_refresh_for_revision(rev_before));

        let region = cube("rev-test");
        region.set_flag(&builtin::PVP, Some(FlagValue::State(State::Deny)));
        let rev_after = crate::protection::regions::region_revision();
        assert!(rev_after > rev_before);
        assert!(session.should_refresh_for_revision(rev_after));

        session.test_move_to(
            &handle,
            &handle.location(),
            &empty,
            MoveType::OtherNonCancellable,
            true,
        );
        assert!(!session.should_refresh_for_revision(rev_after));
    }
}
