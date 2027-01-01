//! VoicePing's `others`: who sends which audio stream, from the voice gateway's text frames
//! (`phoecord_sigs::locate::voice_gateway`). The client reads each frame the voice server sends
//! with `decode(out, call, text, len, ..)`; the detour copies the text first, through
//! [`ProcessMemory`] (a wrong guess is a refused read, never a fault), and hands it on unchanged
//! with every argument as it came. What it says goes to [`crate::voice_quality`].
//!
//! Windows x64 and macOS arm64, where `out` is in `x8` ([`crate::hooks::out_first`]). Static on
//! Canary 2.0.102280 and Stable 2.0.102170, on macOS also Canary 2.0.102346: not seen live yet.

use crate::hook::{HookError, HookSet};
use crate::hooks::ProcessMemory;
use crate::hooks::abi::Memory;
use crate::voice_quality;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// `decode(out, call, text, len, a5) -> out`: six words passed on, the sixth the caller's own
/// stack, which the decoder never reads.
type DecodeFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize) -> usize;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// Frames that named a sender, for one log line on the first.
static NAMED: AtomicU32 = AtomicU32::new(0);

/// What the frame at `text` says, read without trusting the address.
fn read(mem: &impl Memory, text: usize, len: usize) -> Option<voice_quality::Said> {
    if !voice_quality::worth_reading(len) {
        return None;
    }
    let mut bytes = vec![0u8; len];
    if !mem.read(text, &mut bytes) {
        return None;
    }
    // Most frames are heartbeats: skip the parse unless an op that names senders is there.
    let wanted = [
        &b"\"op\":5"[..],
        b"\"op\":12",
        b"\"op\":13",
        b"\"op\":2,",
        b"\"op\":2}",
    ];
    if !wanted
        .iter()
        .any(|op| bytes.windows(op.len()).any(|w| w == *op))
    {
        return None;
    }
    voice_quality::said(&bytes)
}

unsafe extern "C-unwind" fn decode(
    out: usize,
    call: usize,
    text: usize,
    len: usize,
    a5: usize,
    a6: usize,
) -> usize {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(said) = read(&ProcessMemory, text, len) {
            if matches!(said, voice_quality::Said::Sends { .. })
                && NAMED.fetch_add(1, Ordering::Relaxed) == 0
            {
                crate::log::Logger::from_env()
                    .log("voice ping: the voice gateway named a member's audio stream");
            }
            let mut calls = voice_quality::shared();
            voice_quality::hear(calls.get_or_insert_with(Default::default), said);
        }
    }));
    // SAFETY: the trampoline stored before the hook was installed, called with the client's own
    // arguments.
    unsafe {
        let original: DecodeFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
        original(out, call, text, len, a5, a6)
    }
}

/// Prepares the detour on the decoder at `target`; the caller installs the set.
///
/// # Safety
/// `target` must be the decoder `phoecord_sigs::locate::voice_gateway::text_decoder` found in this
/// process's image.
pub unsafe fn prepare(set: &mut HookSet, target: usize) -> Result<(), HookError> {
    if ORIGINAL.load(Ordering::Acquire) != 0 {
        return Err(HookError::Detour("already prepared".into()));
    }
    // SAFETY: forwarded from the caller's contract; `decode` takes the decoder's words and passes
    // them all on.
    let original =
        unsafe { crate::hooks::out_first::add(set, target, decode as DecodeFn as usize) }?;
    ORIGINAL.store(original, Ordering::Release);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice_quality::Said;

    #[test]
    fn a_frame_is_read_where_the_decoder_has_it() {
        let frame = br#"{"op":5,"d":{"user_id":"123","ssrc":456,"speaking":1},"seq":3}"#;
        let at = frame.as_ptr() as usize;
        assert_eq!(
            read(&ProcessMemory, at, frame.len()),
            Some(Said::Sends {
                user: 123,
                ssrc: 456
            })
        );
        let beat = br#"{"op":6,"d":{"t":1234567890123,"seq_ack":3}}"#;
        assert_eq!(
            read(&ProcessMemory, beat.as_ptr() as usize, beat.len()),
            None
        );
        assert_eq!(read(&ProcessMemory, 0, frame.len()), None, "no text");
        assert_eq!(read(&ProcessMemory, at, 1 << 30), None, "not a length");
    }
}
