//! Formally verified scalar kernel primitives for the togi compiler.
//!
//! Every function in this crate belongs to Anneal's MIR Profile v1
//! scalar subset and is machine-checked in Lean 4 under
//! `crates/togi_kernel/proof/`.

/// Maximum IEEE-754 safe integer (`2^53 - 1`, `Number.MAX_SAFE_INTEGER`).
pub const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// Minimum IEEE-754 safe integer (`-(2^53 - 1)`, `Number.MIN_SAFE_INTEGER`).
pub const MIN_SAFE_INTEGER: i64 = -9_007_199_254_740_991;

/// Unsigned magnitude bound for safe integer literals (`2^53 - 1`).
pub const MAX_SAFE_MAGNITUDE: u64 = 9_007_199_254_740_991;

/// Returns `true` iff `value` lies within the closed IEEE-754 safe
/// integer interval `[-MAX_SAFE_INTEGER, MAX_SAFE_INTEGER]`.
#[must_use]
#[allow(
  clippy::needless_bitwise_bool,
  reason = "branchless MIR keeps Anneal symbolic execution straight-line"
)]
pub const fn is_safe_int(value: i64) -> bool {
  (value >= MIN_SAFE_INTEGER) & (value <= MAX_SAFE_INTEGER)
}

/// Returns `true` iff an unsigned integer literal `magnitude` does not
/// exceed `Number.MAX_SAFE_INTEGER`.
#[must_use]
pub const fn is_safe_magnitude(magnitude: u64) -> bool {
  magnitude <= MAX_SAFE_MAGNITUDE
}

/// Returns `true` iff the two half-open byte ranges `[start, end)` and
/// `[other_start, other_end)` share at least one offset.
#[must_use]
#[allow(
  clippy::needless_bitwise_bool,
  reason = "branchless MIR keeps Anneal symbolic execution straight-line"
)]
pub const fn ranges_overlap(start: u32, end: u32, other_start: u32, other_end: u32) -> bool {
  (start < end) & (other_start < other_end) & (start < other_end) & (other_start < end)
}
