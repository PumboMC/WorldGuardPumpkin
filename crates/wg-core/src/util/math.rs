//! Overflow-checked arithmetic, mirroring `com.sk89q.worldguard.util.MathUtils`.

/// Multiplies two `i64`s, returning an error instead of wrapping.
///
/// Equivalent to Hacker's Delight section 2-12 as used by Java WorldGuard.
pub fn checked_multiply(a: i64, b: i64) -> Option<i64> {
    a.checked_mul(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_products_succeed() {
        assert_eq!(checked_multiply(3, 4), Some(12));
        assert_eq!(checked_multiply(0, i64::MAX), Some(0));
        assert_eq!(checked_multiply(-5, 7), Some(-35));
    }

    #[test]
    fn overflow_is_reported() {
        assert_eq!(checked_multiply(i64::MAX, 2), None);
        assert_eq!(checked_multiply(i64::MIN, -1), None);
    }
}
