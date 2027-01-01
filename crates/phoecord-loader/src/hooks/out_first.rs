//! Detours of the client's functions that return more than two words, written once for every
//! system: the detour takes the slot of the result first and returns it, as x86-64 passes it. On
//! arm64 that slot is in `x8`, so a stub stands between the two both ways
//! (`crate::macos::call`).

use crate::hook::{HookError, HookSet};

/// Adds the detour of `target` to `set` and returns the address of the original, which takes the
/// slot first too. On arm64 the target takes at most six words, in registers.
///
/// # Safety
/// As [`HookSet::add`], `detour` being `extern "C-unwind"` with the slot first, and the
/// target returning its result in memory.
pub unsafe fn add(set: &mut HookSet, target: usize, detour: usize) -> Result<usize, HookError> {
    #[cfg(target_os = "macos")]
    let detour = crate::macos::call::sret_entry(detour)?;
    // SAFETY: the caller's contract; the stub hands the arguments on one register up.
    let hook = unsafe { set.add(target as *const (), detour as *const ()) }?;
    let original = hook.original() as usize;
    #[cfg(target_os = "macos")]
    let original = crate::macos::call::sret_thunk(original)?;
    Ok(original)
}
