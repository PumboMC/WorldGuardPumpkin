//! The flag system.
//!
//! Port of `com.sk89q.worldguard.protection.flags`. The type erasure that Rust
//! performs here corresponds to the unchecked casts Java performs internally,
//! with the concrete flag type retained in the [`FlagValue`] variant so the
//! invariant survives.

pub mod builtin;
pub mod flag;
pub mod registry;
pub mod types;
pub mod value;

pub use builtin::{
    ALLOWED_CMDS, BLOCK_BREAK, BLOCK_PLACE, BLOCKED_CMDS, BUILD, CHORUS_TELEPORT, DENY_MESSAGE,
    ENDERPEARL, ENTRY, ENTRY_DENY_MESSAGE, EXIT, EXIT_DENY_MESSAGE, EXIT_OVERRIDE, GAME_MODE,
    PASSTHROUGH, PVP, SPAWN_LOC, TELE_LOC, TELE_MESSAGE, USE, WEATHER_LOCK,
};
pub use flag::{Flag, RegistrySpec, is_valid_name};
pub use registry::{FlagConflictException, FlagRegistry, SimpleFlagRegistry};
pub use types::{
    BooleanFlag, BuildFlag, CommandStringFlag, DoubleFlag, EnumFlag, GameModeFlag, IntegerFlag,
    LocationFlag, MapFlag, RegionGroupFlag, RegistryFlag, SetFlag, StateFlag, StringFlag,
    TimestampFlag, UUIDFlag, UnknownFlag, VectorFlag, WeatherTypeFlag,
};
pub use value::{
    FlagContext, FlagContextBuilder, FlagEnv, FlagValue, InvalidFlagFormat, RegionGroup, State,
};

/// The built-in flag names in registration order.
///
/// Equivalent to `Flags.INBUILT_FLAGS`, which the flag helper and the
/// third-party divider both depend on.
pub fn inbuilt_flag_names() -> Vec<String> {
    builtin::inbuilt_names()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbuilt_names_has_103_entries() {
        assert_eq!(inbuilt_flag_names().len(), 103);
    }

    #[test]
    fn a_state_flag_narrows_back_to_itself() {
        assert!(BUILD.as_state_flag().is_some());
        assert!(TELE_LOC.as_state_flag().is_none());
    }
}
