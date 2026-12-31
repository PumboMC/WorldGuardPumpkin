//! Asking WorldEdit for the player's selection, and giving one back.
//!
//! WorldGuard's region commands (`/rg claim`, `/rg create`, `/rg expand`, …)
//! act on the player's current selection, which lives in WorldEdit's session,
//! and `/rg select` hands a region back the other way. The two are separate
//! WebAssembly components, so this goes through the host's IPC interface.
//!
//! ## Wire format
//!
//! This is the client half of the protocol documented in WorldEdit's
//! `wgipc.rs`. It is duplicated rather than shared because the two plugins are
//! separate builds that do not link against each other; the two files must be
//! changed together. The version byte is what catches it when they are not.
//!
//! Request:  version:u8  kind:u8(1)  player:u16-len  name:utf8
//! Response: version:u8  status:u8  <see `Selection`>
//!
//! The second request kind, `kind 2`, carries a world name and two corners and
//! is answered with a bare status; [`set_player_selection`] sends it.
//!
//! ## Both directions use inclusive corners
//!
//! WorldEdit records `pos1`/`pos2` as the blocks the player clicked and WorldGuard's regions
//! are inclusive on both ends (`ProtectedCuboidRegion#contains` reads
//! `x >= min.x && x < max.x + 1`), so the two agree and neither side may widen.
//!
//! [`set_player_selection`] is the mirror of [`Selection::cuboid_bounds`]: it takes a
//! region's `minimum_point`/`maximum_point` and sends them as WorldEdit's `pos1`/`pos2`
//! unchanged, which is what `WorldEditRegionConverter.convertToSelector` does — it hands
//! `getMaximumPoint()` to `new CuboidRegionSelector(...)` untouched. Widening on either leg
//! would make `/rg select spawn && /rg claim` grow the region by one block on every face,
//! which is exactly what an earlier version of `cuboid_bounds` did.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use pumpkin_plugin_api::ipc;
use wg_core::protection::flags::Flag;

#[derive(Debug, PartialEq)]
struct EditRequest {
    player: String,
    level: String,
    dimension: String,
    position: (i32, i32, i32),
    actions: u8,
}

fn decode_edit(mut input: &[u8]) -> Result<EditRequest, String> {
    if !input.starts_with(&[1, 4]) {
        return Err("Unsupported edit authorization request".into());
    }
    input = &input[2..];
    let mut string = || -> Result<String, String> {
        let length = input.get(..2).ok_or("Truncated edit request")?;
        let length = u16::from_le_bytes([length[0], length[1]]) as usize;
        let value = std::str::from_utf8(input.get(2..2 + length).ok_or("Truncated edit request")?)
            .map_err(|_| "Invalid edit UTF-8")?
            .to_string();
        input = &input[2 + length..];
        Ok(value)
    };
    let player = string()?;
    let level = string()?;
    let dimension = string()?;
    if input.len() != 13 || input[12] == 0 || input[12] > 3 {
        return Err("Invalid edit request bounds/actions".into());
    }
    let coordinate = |i| i32::from_le_bytes(input[i..i + 4].try_into().expect("checked length"));
    Ok(EditRequest {
        player,
        level,
        dimension,
        position: (coordinate(0), coordinate(4), coordinate(8)),
        actions: input[12],
    })
}

const WORLD_CACHE_TTL: Duration = Duration::from_secs(2);

struct CachedWorld {
    level: String,
    dimension: String,
    resource_name: String,
    checked_at: Instant,
}

static WORLD_CACHE: Mutex<Vec<CachedWorld>> = Mutex::new(Vec::new());

fn lookup_cached_world(
    cache: &[CachedWorld],
    level: &str,
    dimension: &str,
    now: Instant,
) -> Option<String> {
    cache
        .iter()
        .find(|entry| {
            entry.level == level
                && entry.dimension == dimension
                && now.duration_since(entry.checked_at) < WORLD_CACHE_TTL
        })
        .map(|entry| entry.resource_name.clone())
}

fn store_cached_world(
    cache: &mut Vec<CachedWorld>,
    level: String,
    dimension: String,
    resource_name: String,
    now: Instant,
) {
    cache.retain(|entry| now.duration_since(entry.checked_at) < WORLD_CACHE_TTL);
    if let Some(existing) = cache
        .iter_mut()
        .find(|entry| entry.level == level && entry.dimension == dimension)
    {
        existing.resource_name = resource_name;
        existing.checked_at = now;
    } else {
        cache.push(CachedWorld {
            level,
            dimension,
            resource_name,
            checked_at: now,
        });
    }
}

fn resolve_edit_world(
    server: &pumpkin_plugin_api::Server,
    level: &str,
    dimension: &str,
) -> Result<String, String> {
    let now = Instant::now();
    {
        let cache = WORLD_CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(name) = lookup_cached_world(&cache, level, dimension, now) {
            return Ok(name);
        }
    }
    let world = server
        .get_all_worlds()
        .into_iter()
        .find(|world| world.get_name() == level && world.get_dimension() == dimension)
        .ok_or("Unknown edit world")?;
    let resource_name = crate::player::world_resource_name(&world);
    let mut cache = WORLD_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    store_cached_world(
        &mut cache,
        level.to_string(),
        dimension.to_string(),
        resource_name.clone(),
        now,
    );
    Ok(resource_name)
}

fn edit_flags(actions: u8) -> &'static [Arc<dyn Flag>] {
    static BREAK_FLAGS: OnceLock<[Arc<dyn Flag>; 1]> = OnceLock::new();
    static PLACE_FLAGS: OnceLock<[Arc<dyn Flag>; 1]> = OnceLock::new();
    static BOTH_FLAGS: OnceLock<[Arc<dyn Flag>; 2]> = OnceLock::new();
    match actions {
        1 => BREAK_FLAGS
            .get_or_init(|| [wg_core::protection::flags::builtin::BLOCK_BREAK.clone()])
            .as_slice(),
        2 => PLACE_FLAGS
            .get_or_init(|| [wg_core::protection::flags::builtin::BLOCK_PLACE.clone()])
            .as_slice(),
        _ => BOTH_FLAGS
            .get_or_init(|| {
                [
                    wg_core::protection::flags::builtin::BLOCK_BREAK.clone(),
                    wg_core::protection::flags::builtin::BLOCK_PLACE.clone(),
                ]
            })
            .as_slice(),
    }
}

/// Authenticated WorldEdit-only IPC, checked again for every actual block write.
pub async fn authorize_edit(message: &[u8]) -> Result<Vec<u8>, String> {
    let request = decode_edit(message)?;
    let platform = crate::platform();
    let server = platform.server();
    let handle = server
        .get_player_by_name(&request.player)
        .ok_or("Edit actor is offline or not a player")?;
    let world = resolve_edit_world(&server, &request.level, &request.dimension)?;
    let guard = crate::events::Guard::new(&platform);
    let player = guard.player(handle);
    let location = wg_core::util::locations::Location::new(
        world,
        f64::from(request.position.0),
        f64::from(request.position.1),
        f64::from(request.position.2),
    );
    let allowed = guard
        .allows(&location, &player, edit_flags(request.actions))
        .await;
    Ok(vec![1, u8::from(allowed)])
}

/// WorldEdit's plugin name, which is also the IPC recipient.
pub const WORLDEDIT: &str = "WorldEdit";

/// The protocol version this build speaks. Must match WorldEdit's
/// `wgipc::PROTOCOL_VERSION`.
pub const PROTOCOL_VERSION: u8 = 1;

/// Request kind: report a player's selection.
const KIND_SELECTION: u8 = 1;

/// Request kind: give a player a selection, which is what `/rg select` sends.
const KIND_SET_SELECTION: u8 = 2;

/// Response status: the player has no complete selection.
const STATUS_NO_SELECTION: u8 = 0;

/// Response status: a selection follows.
const STATUS_SELECTION: u8 = 1;

/// Response status: a set request was carried out.
const STATUS_APPLIED: u8 = 2;

/// A player's selection, in WorldEdit's **inclusive** block coordinates.
///
/// The same convention WorldGuard's own regions use, which is why
/// [`Selection::cuboid_bounds`] only normalises the corners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// The world the selection was made in, if WorldEdit recorded one.
    pub world: Option<String>,
    /// Inclusive lower bound.
    pub min: (i32, i32, i32),
    /// Inclusive upper bound.
    pub max: (i32, i32, i32),
}

impl Selection {
    /// The selection as the corners a `cuboid` region takes.
    ///
    /// Both ends are inclusive on both sides, and WorldGuard's regions are too:
    /// `ProtectedCuboidRegion#contains` reads `x >= min.x && x < max.x + 1`, and
    /// `CuboidRegion#getArea` computes `width = max.x - min.x + 1`. `RegionCommandsBase#
    /// checkRegionFromSelection` hands a WorldEdit selection's two corners straight to
    /// `new ProtectedCuboidRegion(...)` with nothing added to either.
    ///
    /// So the only work here is normalising, because WorldEdit lets a player set `pos2`
    /// before `pos1` and the two corners then arrive in either order.
    ///
    /// Widening the maximum here — which an earlier version of this function did, on the
    /// belief that WorldGuard's regions were half-open — made every region claimed,
    /// created or defined one block too big on all three faces, so a 10x10x10 selection
    /// became an 11x11x11 region. That is the reason the convention is spelled out rather
    /// than left as an apparent detail.
    pub fn cuboid_bounds(&self) -> ((i32, i32, i32), (i32, i32, i32)) {
        // Normalise *before* anything else. The other order would pick the wrong corner.
        let low = (
            self.min.0.min(self.max.0),
            self.min.1.min(self.max.1),
            self.min.2.min(self.max.2),
        );
        let high = (
            self.min.0.max(self.max.0),
            self.min.1.max(self.max.1),
            self.min.2.max(self.max.2),
        );
        // Both corners go through untouched: the region includes the blocks at `min` and
        // at `max`, exactly as WorldEdit's selection does.
        (low, high)
    }
}

/// Append a length-prefixed UTF-8 string.
///
/// The length is checked rather than cast: a name or world longer than `u16::MAX`
/// would otherwise be announced at the wrong length and the reader would run off the
/// end of the name into whatever follows. Names that long cannot exist, so truncating
/// at a char boundary is a guard against corruption rather than a real limit — and it
/// keeps this encoder byte-identical to WorldEdit's, which is what lets both sides pin
/// the same bytes in tests.
fn put_str(out: &mut Vec<u8>, value: &str) {
    let bytes = value.as_bytes();
    let mut end = bytes.len().min(u16::MAX as usize);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    out.extend_from_slice(&(end as u16).to_le_bytes());
    out.extend_from_slice(&bytes[..end]);
}

/// Encode a request for `player`'s selection.
fn encode_selection_request(player: &str) -> Vec<u8> {
    let mut out = vec![PROTOCOL_VERSION, KIND_SELECTION];
    put_str(&mut out, player);
    out
}

/// Encode a request to give `player` a selection spanning `min` to `max`.
///
/// Both corners go out as WorldEdit's inclusive positions, so the caller sends the
/// region's bounds unchanged. See the note on the asymmetry in the module docs.
fn encode_set_selection_request(
    player: &str,
    world: &str,
    min: (i32, i32, i32),
    max: (i32, i32, i32),
) -> Vec<u8> {
    let mut out = vec![PROTOCOL_VERSION, KIND_SET_SELECTION];
    put_str(&mut out, player);
    put_str(&mut out, world);
    for (x, y, z) in [min, max] {
        out.extend_from_slice(&x.to_le_bytes());
        out.extend_from_slice(&y.to_le_bytes());
        out.extend_from_slice(&z.to_le_bytes());
    }
    out
}

/// Decode a selection response.
///
/// `Ok(None)` means the player has no selection, which is an ordinary outcome
/// and not a failure.
fn decode_selection(message: &[u8]) -> Result<Option<Selection>, String> {
    let (version, rest) = message
        .split_first()
        .ok_or_else(|| "empty response".to_string())?;
    if *version != PROTOCOL_VERSION {
        return Err(format!(
            "WorldEdit speaks protocol {version}, this build speaks {PROTOCOL_VERSION}"
        ));
    }
    let (status, rest) = rest
        .split_first()
        .ok_or_else(|| "response has no status".to_string())?;
    match *status {
        STATUS_NO_SELECTION => Ok(None),
        STATUS_SELECTION => {
            if rest.len() < 2 {
                return Err("truncated world name".to_string());
            }
            let len = u16::from_le_bytes([rest[0], rest[1]]) as usize;
            let world = rest
                .get(2..2 + len)
                .ok_or_else(|| "truncated world name".to_string())?;
            let body = rest.get(2 + len..).unwrap_or_default();
            if body.len() < 24 {
                return Err("truncated selection bounds".to_string());
            }
            let coord = |offset: usize| -> i32 {
                let mut bytes = [0u8; 4];
                bytes.copy_from_slice(&body[offset..offset + 4]);
                i32::from_le_bytes(bytes)
            };
            Ok(Some(Selection {
                world: if world.is_empty() {
                    None
                } else {
                    Some(String::from_utf8_lossy(world).into_owned())
                },
                min: (coord(0), coord(4), coord(8)),
                max: (coord(12), coord(16), coord(20)),
            }))
        }
        other => Err(format!("unknown status {other}")),
    }
}

/// Ask WorldEdit for `player`'s current selection.
///
/// Returns `Ok(None)` when the player has no selection, and `Err` when the
/// exchange itself failed — WorldEdit is missing, refuses to answer, or speaks a
/// different protocol version.
pub async fn player_selection(player: &str) -> Result<Option<Selection>, String> {
    let request = encode_selection_request(player);
    // `Result<Result<..>, ()>`: the outer error is a transport failure (no such
    // plugin), the inner is the recipient's own answer.
    let answer = ipc::send_ipc_message(WORLDEDIT.to_string(), request)
        .await
        .map_err(|_| format!("{WORLDEDIT} is not available"))?
        .map_err(|problem| format!("{WORLDEDIT} refused the request: {problem}"))?;
    decode_selection(&answer)
}

/// Give `player` a selection, which is what `/rg select` asks WorldEdit for.
///
/// `min` and `max` are the region's own block bounds and go out unchanged: WorldGuard's
/// maximum is exclusive and WorldEdit's is inclusive, but `WorldEditRegionConverter`
/// passes it through untouched, and reproducing that is what keeps
/// `/rg select spawn && /rg claim` round-tripping to `spawn`.
pub async fn set_player_selection(
    player: &str,
    world: &str,
    min: (i32, i32, i32),
    max: (i32, i32, i32),
) -> Result<(), String> {
    let request = encode_set_selection_request(player, world, min, max);
    let answer = ipc::send_ipc_message(WORLDEDIT.to_string(), request)
        .await
        .map_err(|_| format!("{WORLDEDIT} is not available"))?
        .map_err(|problem| format!("{WORLDEDIT} refused the request: {problem}"))?;

    let (version, rest) = answer
        .split_first()
        .ok_or_else(|| "empty response".to_string())?;
    if *version != PROTOCOL_VERSION {
        return Err(format!(
            "WorldEdit speaks protocol {version}, this build speaks {PROTOCOL_VERSION}"
        ));
    }
    match rest.first() {
        Some(&STATUS_APPLIED) => Ok(()),
        Some(other) => Err(format!("WorldEdit answered with status {other}")),
        None => Err("response has no status".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_plugin_api::Plugin;
    use wg_core::protection::regions::ProtectedRegion;
    use wg_core::util::vector::BlockVector3;

    #[test]
    fn dependency_and_ipc_target_use_the_renamed_plugin() {
        assert_eq!(WORLDEDIT, "WorldEdit");
        assert_eq!(
            crate::WorldGuardPumpkin::new().metadata().dependencies,
            [WORLDEDIT]
        );
    }

    #[test]
    fn edit_authorization_rejects_truncated_invalid_and_trailing_payloads() {
        let mut request = vec![1, 4];
        for value in ["Alex", "world", "minecraft:the_nether"] {
            put_str(&mut request, value);
        }
        for coordinate in [-1_i32, 64, 20] {
            request.extend_from_slice(&coordinate.to_le_bytes());
        }
        request.push(3);
        assert_eq!(
            decode_edit(&request).unwrap(),
            EditRequest {
                player: "Alex".into(),
                level: "world".into(),
                dimension: "minecraft:the_nether".into(),
                position: (-1, 64, 20),
                actions: 3
            }
        );
        for end in 0..request.len() {
            assert!(decode_edit(&request[..end]).is_err(), "length {end}");
        }
        request.push(0);
        assert!(decode_edit(&request).is_err());
        request.pop();
        *request.last_mut().unwrap() = 0;
        assert!(decode_edit(&request).is_err());
        request[4] = 255;
        assert!(decode_edit(&request).is_err());
    }

    #[test]
    fn a_single_block_selection_is_a_single_block_region() {
        let selection = Selection {
            world: None,
            min: (5, 64, 5),
            max: (5, 64, 5),
        };
        // The case that catches the old widening: a one-block selection has to give a
        // one-block region, and it does, because both corners are inclusive on both
        // sides in WorldEdit and in WorldGuard alike.
        assert_eq!(selection.cuboid_bounds(), ((5, 64, 5), (5, 64, 5)));
    }

    #[test]
    fn a_ten_block_selection_is_a_ten_block_region() {
        // 0..=9 is ten blocks on each axis. Widening the maximum would have made this
        // 0..=10, an 11x11x11 region, and the player would have found a block of someone
        // else's land inside their claim.
        let selection = Selection {
            world: None,
            min: (0, 0, 0),
            max: (9, 9, 9),
        };
        assert_eq!(selection.cuboid_bounds(), ((0, 0, 0), (9, 9, 9)));
    }

    #[test]
    fn the_region_built_from_a_selection_contains_exactly_its_blocks() {
        // The end-to-end statement of the same thing, through the engine that will
        // actually be asked. `ProtectedRegion::contains` reads `p < max + 1`, so a region
        // whose maximum is the selection's maximum contains the selection and nothing
        // beyond it.
        let selection = Selection {
            world: None,
            min: (0, 0, 0),
            max: (9, 9, 9),
        };
        let ((x0, y0, z0), (x1, y1, z1)) = selection.cuboid_bounds();
        let region = ProtectedRegion::cuboid(
            "selection",
            BlockVector3::new(x0, y0, z0),
            BlockVector3::new(x1, y1, z1),
        )
        .expect("a cuboid");

        assert!(
            region.contains(BlockVector3::new(0, 0, 0)),
            "the first block"
        );
        assert!(
            region.contains(BlockVector3::new(9, 9, 9)),
            "the last block"
        );
        assert!(
            !region.contains(BlockVector3::new(10, 9, 9)),
            "one past the selection must not be inside"
        );
        assert!(!region.contains(BlockVector3::new(-1, 0, 0)));
        // Ten per axis, which is what `regions.yml` will show as the volume.
        assert_eq!(region.volume(), 1000);
    }

    #[test]
    fn an_inverted_selection_is_normalised() {
        // WorldEdit lets the player set pos2 before pos1, so min can exceed max on the
        // wire. The region builder must not see that.
        let selection = Selection {
            world: None,
            min: (10, 10, 10),
            max: (0, 0, 0),
        };
        assert_eq!(selection.cuboid_bounds(), ((0, 0, 0), (10, 10, 10)));
    }

    #[test]
    fn one_inverted_axis_leaves_the_others_alone() {
        // Normalising per axis, rather than swapping whole corners, is what keeps a
        // selection that is only backwards on one axis from being transposed.
        let selection = Selection {
            world: None,
            min: (0, 64, 20),
            max: (9, 70, 5),
        };
        assert_eq!(selection.cuboid_bounds(), ((0, 64, 5), (9, 70, 20)));
    }

    #[test]
    fn a_selection_response_round_trips() {
        let mut bytes = vec![PROTOCOL_VERSION, STATUS_SELECTION];
        let world = b"world";
        bytes.extend_from_slice(&(world.len() as u16).to_le_bytes());
        bytes.extend_from_slice(world);
        for (x, y, z) in [(1i32, 2i32, 3i32), (10i32, 20i32, 30i32)] {
            bytes.extend_from_slice(&x.to_le_bytes());
            bytes.extend_from_slice(&y.to_le_bytes());
            bytes.extend_from_slice(&z.to_le_bytes());
        }
        let decoded = decode_selection(&bytes).unwrap().unwrap();
        assert_eq!(decoded.world.as_deref(), Some("world"));
        assert_eq!(decoded.min, (1, 2, 3));
        assert_eq!(decoded.max, (10, 20, 30));
    }

    #[test]
    fn no_selection_is_an_ordinary_outcome() {
        assert_eq!(
            decode_selection(&[PROTOCOL_VERSION, STATUS_NO_SELECTION]),
            Ok(None)
        );
    }

    #[test]
    fn a_foreign_protocol_version_is_rejected() {
        assert!(decode_selection(&[99, STATUS_NO_SELECTION]).is_err());
    }

    #[test]
    fn a_truncated_response_is_rejected_rather_than_guessed() {
        let mut bytes = vec![PROTOCOL_VERSION, STATUS_SELECTION];
        bytes.extend_from_slice(&5u16.to_le_bytes());
        bytes.extend_from_slice(b"world");
        bytes.extend_from_slice(&[0; 12]);
        assert!(decode_selection(&bytes).is_err());
        assert!(decode_selection(&[]).is_err());
        assert!(decode_selection(&[PROTOCOL_VERSION]).is_err());
    }

    #[test]
    fn the_request_is_the_exact_bytes_worldedit_accepts() {
        // Generated from WorldEdit's encoder. If either side changes the
        // format, this fails before a player does.
        assert_eq!(
            encode_selection_request("Steve"),
            vec![1, 1, 5, 0, 83, 116, 101, 118, 101]
        );
    }

    #[test]
    fn a_response_decodes_as_worldedit_wrote_it() {
        // Generated from WorldEdit's encoder, not from this crate's.
        let bytes = vec![
            1, 1, 5, 0, 119, 111, 114, 108, 100, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 10, 0, 0, 0,
            20, 0, 0, 0, 30, 0, 0, 0,
        ];
        let decoded = decode_selection(&bytes).unwrap().unwrap();
        assert_eq!(decoded.world.as_deref(), Some("world"));
        assert_eq!(decoded.min, (1, 2, 3));
        assert_eq!(decoded.max, (10, 20, 30));
        assert_eq!(decoded.cuboid_bounds(), ((1, 2, 3), (10, 20, 30)));
    }

    #[test]
    fn no_selection_decodes_as_worldedit_wrote_it() {
        assert_eq!(decode_selection(&[1, 0]), Ok(None));
    }

    #[test]
    fn the_request_carries_the_player_name_verbatim() {
        // WorldEdit keys sessions by name, so the name must not be normalised or
        // trimmed on the way out.
        let bytes = encode_selection_request("Steve");
        assert_eq!(bytes[0], PROTOCOL_VERSION);
        assert_eq!(bytes[1], KIND_SELECTION);
        assert_eq!(&bytes[2..4], &5u16.to_le_bytes());
        assert_eq!(&bytes[4..], b"Steve");
    }

    #[test]
    fn the_set_request_is_the_exact_bytes_worldedit_accepts() {
        // The mirror of WorldEdit's
        // `a_set_selection_request_is_the_exact_bytes_worldguard_sends`. Both sides pin
        // the same bytes, so changing one without the other fails here rather than at a
        // player mid-command.
        assert_eq!(
            encode_set_selection_request("Steve", "world", (1, 2, 3), (4, 5, 6)),
            vec![
                1, 2, // version, kind
                5, 0, 83, 116, 101, 118, 101, // "Steve"
                5, 0, 119, 111, 114, 108, 100, // "world"
                1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, // min
                4, 0, 0, 0, 5, 0, 0, 0, 6, 0, 0, 0, // max
            ]
        );
    }

    #[test]
    fn the_set_request_sends_the_bounds_untouched() {
        // The reason this function exists rather than reusing `cuboid_bounds`: a region's
        // bounds have to reach WorldEdit as-is. Widening them on the way out, or on the way
        // back, would make `/rg select spawn && /rg claim` grow the region on every round
        // trip, and the two directions have to agree for that pair to be a round trip.
        let bytes = encode_set_selection_request("Steve", "world", (0, 64, 0), (16, 80, 16));
        assert_eq!(
            &bytes[bytes.len() - 24..bytes.len() - 12],
            &[0, 0, 0, 0, 64, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            &bytes[bytes.len() - 12..],
            &[16, 0, 0, 0, 80, 0, 0, 0, 16, 0, 0, 0]
        );
    }

    #[test]
    fn the_set_request_handles_negative_and_world_extreme_coordinates() {
        // The bedrock floor and the world ceiling. A cast that read these as unsigned, or
        // a truncation that split them, would put a selection at the wrong end of the
        // world. 32,000,000 is 0x01E84800 and -64 is 0xFFFFFFC0, both little-endian.
        let bytes = encode_set_selection_request(
            "Steve",
            "world",
            (-32_000_000, -64, 0),
            (32_000_000, 319, 0),
        );
        assert_eq!(
            &bytes[bytes.len() - 24..bytes.len() - 12],
            &[0, 184, 23, 254, 192, 255, 255, 255, 0, 0, 0, 0],
            "the lower corner must survive as signed"
        );
        assert_eq!(
            &bytes[bytes.len() - 12..],
            &[0, 72, 232, 1, 63, 1, 0, 0, 0, 0, 0, 0],
            "the upper corner must survive as signed"
        );
    }

    #[test]
    fn a_long_name_is_truncated_rather_than_announced_at_the_wrong_length() {
        // `put_str` clamps to what a `u16` can hold. Casting instead would announce a
        // length that does not match the bytes and the reader would run into the world
        // name that follows.
        let long = "a".repeat(u16::MAX as usize + 10);
        let bytes = encode_set_selection_request(&long, "world", (0, 0, 0), (0, 0, 0));
        assert_eq!(u16::from_le_bytes([bytes[2], bytes[3]]), u16::MAX);
        assert_eq!(bytes.len(), 2 + 2 + u16::MAX as usize + 2 + 5 + 24);
    }

    #[test]
    fn a_multi_byte_name_is_never_split_mid_character() {
        // Bedrock player names are not restricted to ASCII. Cutting a UTF-8 sequence in
        // half would make WorldEdit's `from_utf8_lossy` produce a replacement character,
        // so the selection would be stored under a name the player does not have.
        let bytes = encode_set_selection_request("Ünicöde", "world", (0, 0, 0), (0, 0, 0));
        let len = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
        let name = std::str::from_utf8(&bytes[4..4 + len]).expect("a whole character");
        assert_eq!(name, "Ünicöde");
    }

    #[test]
    fn world_cache_hits_separates_dimensions_and_expires() {
        let mut cache = Vec::new();
        let start = Instant::now();
        store_cached_world(
            &mut cache,
            "world".into(),
            "minecraft:overworld".into(),
            "world".into(),
            start,
        );
        store_cached_world(
            &mut cache,
            "world".into(),
            "minecraft:the_nether".into(),
            "world_nether".into(),
            start,
        );
        assert_eq!(
            lookup_cached_world(&cache, "world", "minecraft:overworld", start).as_deref(),
            Some("world")
        );
        assert_eq!(
            lookup_cached_world(&cache, "world", "minecraft:the_nether", start).as_deref(),
            Some("world_nether")
        );
        assert_eq!(
            lookup_cached_world(
                &cache,
                "world",
                "minecraft:overworld",
                start + WORLD_CACHE_TTL
            ),
            None
        );
    }

    #[test]
    fn edit_flags_returns_reused_static_slices() {
        let brk = edit_flags(1);
        let plc = edit_flags(2);
        let both = edit_flags(3);
        assert_eq!(brk.len(), 1);
        assert_eq!(brk[0].name(), "block-break");
        assert_eq!(plc.len(), 1);
        assert_eq!(plc[0].name(), "block-place");
        assert_eq!(both.len(), 2);
        assert!(std::ptr::eq(brk, edit_flags(1)));
        assert!(std::ptr::eq(plc, edit_flags(2)));
        assert!(std::ptr::eq(both, edit_flags(3)));
    }
}
