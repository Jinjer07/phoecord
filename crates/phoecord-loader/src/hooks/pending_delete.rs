//! MessageLogger keeps your own deleted message in place: hooks on Phoenix's pending message
//! actions, as the reference mod does.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! Deleting
//! your own message from the menu does not go through the gateway: Phoenix records a pending
//! delete (`libdiscord.pending_message_actions`), which takes the row off the screen at once,
//! sends the request, and removes the message from its store when the server confirms it. So
//! your own deleted message vanished whatever MessageLogger did with the gateway's
//! `MESSAGE_DELETE`, and bringing it back as a new message only worked for the channel's newest
//! (live on Stable 2.0.101321, 2026-12-13: the first one vanished, an older one came back later
//! with a history page).
//!
//! The record detour gives up a delete (tag 0, what the record returns when it records nothing;
//! a delete's action holds nothing to drop) and the removal detour skips a message whose delete
//! it gave up. The request still goes out, and the gateway's `MESSAGE_DELETE` then decides as for
//! anyone's message: MessageLogger keeps it (drawn red in place) or passes it, and the client's
//! own handler takes the message off.
//!
//! Windows x64, Linux (System V) and macOS arm64 (out there until a live test,
//! `skip::not_run_on_mac`). On Linux Stable 2.0.101321 the removal is reached through a
//! wrapper that passes `(store, channel, message)` on and then tells the store's listeners; the
//! wrapper is hooked (sigs' `wrapped_removes`). Where no removal is found apart, only the record
//! is hooked and a given-up delete is not reported as kept. `record(store, channel, message, action) -> (tag, id)` returns the pair in
//! `rax:rdx`, on arm64 in `x0:x1` (Rust's pair return; its four callers on 2.0.101321 store both), so the detour is
//! an `extern "Rust"` function like the reference mod's.

use phoecord_transport::config::Config;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

/// The first word of a delete's action (an edit puts its text there).
pub const DELETE: u64 = u64::MAX;

/// Whether the hooks are in: the client keeps your own deleted messages on screen, which the
/// proxy's MessageLogger is told when the loader subscribes to its marks.
pub static KEEPS_OWN: AtomicBool = AtomicBool::new(false);

/// The messages whose delete the record gave up, so their removal is skipped too.
static GIVEN_UP: Mutex<VecDeque<u64>> = Mutex::new(VecDeque::new());
const GIVEN_UP_MAX: usize = 256;

/// Whether your own deletions are to be kept: MessageLogger is on and not told to leave them
/// (`ignoreSelf`), where the client takes them off itself.
pub fn wanted(config: &Config) -> bool {
    let ignore_self = config
        .plugins
        .get("message_logger")
        .and_then(|t| t.get("ignoreSelf").or_else(|| t.get("ignore_self")))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    config.is_enabled("message_logger")
        && !ignore_self
        && !crate::hooks::skip::skipped("pending_delete")
}

/// Whether the record should give up this action: a delete (its first word `-1`) of a message.
pub fn gives_up(channel: u64, message: u64, first: Option<u64>) -> bool {
    channel != 0 && message != 0 && first == Some(DELETE)
}

/// Remembers that `message`'s delete was given up.
pub fn note_given_up(message: u64) {
    let mut ids = GIVEN_UP.lock().unwrap_or_else(|e| e.into_inner());
    if !ids.contains(&message) {
        ids.push_back(message);
        while ids.len() > GIVEN_UP_MAX {
            ids.pop_front();
        }
    }
}

/// Tells MessageLogger that the client keeps `message` on screen: in this process directly, on the
/// proxy transport by pipe (`logger.kept_own`), off the calling thread (the client's UI thread).
/// A delete this hook never saw (Shift+click on the trash button skips the pending record) is
/// then known to MessageLogger as one the client took off, and brought back.
pub fn report_kept(message: u64) {
    #[cfg(not(test))]
    {
        #[cfg(all(native_hooks, feature = "dll"))]
        if crate::worker::in_process().is_some() {
            phoecord_plugins::message_logger::shared_marks().note_client_kept(message);
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("phoecord-kept-own".into())
            .spawn(move || {
                let msg = crate::ipc::Msg::LoggerKeptOwn { message };
                if let Err(e) = crate::pipe::current_pipe_name()
                    .and_then(|name| crate::pipe::send_all(&name, &[msg]))
                {
                    crate::log::Logger::from_env().log(&format!(
                        "message logger: the proxy was not told that message {message} stays ({e})"
                    ));
                }
            });
        if let Err(e) = spawned {
            crate::log::Logger::from_env().log(&format!(
                "message logger: no thread to tell the proxy ({e})"
            ));
        }
    }
    #[cfg(test)]
    let _ = message;
}

/// Whether the removal of `message` is skipped: its delete was given up.
pub fn skips_removal(message: u64) -> bool {
    GIVEN_UP
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&message)
}

#[cfg(native_hooks)]
pub use install::prepare;

#[cfg(native_hooks)]
mod install {
    use super::*;
    use crate::hook::{HookError, HookSet};
    use std::sync::atomic::{AtomicUsize, Ordering};

    type RecordFn = unsafe extern "Rust" fn(usize, u64, u64, *mut u64) -> (u64, u64);
    /// `(store, channel, message)`; three more words are passed on as they came, in case a
    /// build's removal (Linux: a wrapper over it) reads more than the three.
    type RemoveFn = unsafe extern "C-unwind" fn(usize, u64, u64, usize, usize, usize);

    static RECORD: AtomicUsize = AtomicUsize::new(0);
    static REMOVE: AtomicUsize = AtomicUsize::new(0);
    /// Whether a given-up delete is told to MessageLogger as kept ([`report_kept`]): only where
    /// its removal is hooked too, so the message surely stays.
    static REPORTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Prepares the hooks; the caller installs the set. `remove` is `None` where the removal is
    /// inlined (Linux Stable 2.0.101321): the record alone is hooked, and a given-up delete is
    /// not reported as kept, so MessageLogger still brings the message back if the confirmation
    /// takes it off.
    ///
    /// # Safety
    /// `record` and `remove` must be the entries of the pending delete's record and removal
    /// located in this image.
    pub unsafe fn prepare(
        set: &mut HookSet,
        record: usize,
        remove: Option<usize>,
    ) -> Result<(), HookError> {
        // SAFETY: what the caller promises; each detour has its target's ABI (`extern "Rust"`
        // returns the pair in `rax:rdx` on Win64 and System V alike, in `x0:x1` on arm64).
        unsafe {
            let hook = set.add(record as *const (), record_detour as RecordFn as *const ())?;
            RECORD.store(hook.original() as usize, Ordering::Release);
            if let Some(remove) = remove {
                let hook = set.add(remove as *const (), remove_detour as RemoveFn as *const ())?;
                REMOVE.store(hook.original() as usize, Ordering::Release);
                REPORTS.store(true, Ordering::Release);
            }
        }
        Ok(())
    }

    unsafe extern "Rust" fn record_detour(
        store: usize,
        channel: u64,
        message: u64,
        action: *mut u64,
    ) -> (u64, u64) {
        let first = (!action.is_null()).then(|| {
            // SAFETY: `action` is the caller's live action, which the record owns; its first
            // word tells a delete apart.
            unsafe { action.read_unaligned() }
        });
        if gives_up(channel, message, first) {
            note_given_up(message);
            if REPORTS.load(Ordering::Acquire) {
                report_kept(message);
            }
            return (0, 0);
        }
        // SAFETY: stored before the hook was enabled, so it is the trampoline.
        let original: RecordFn = unsafe { std::mem::transmute(RECORD.load(Ordering::Acquire)) };
        // SAFETY: the record's own arguments, unchanged.
        unsafe { original(store, channel, message, action) }
    }

    unsafe extern "C-unwind" fn remove_detour(
        store: usize,
        channel: u64,
        message: u64,
        d: usize,
        e: usize,
        f: usize,
    ) {
        if skips_removal(message) {
            return;
        }
        // SAFETY: stored before the hook was enabled, so it is the trampoline.
        let original: RemoveFn = unsafe { std::mem::transmute(REMOVE.load(Ordering::Acquire)) };
        // SAFETY: the removal's own arguments, unchanged.
        unsafe { original(store, channel, message, d, e, f) }
    }

    #[cfg(all(test, target_os = "macos"))]
    mod tests {
        use super::*;

        /// The pair as the client's callers read it on arm64: `x0` and `x1`.
        #[repr(C)]
        #[derive(Debug, PartialEq, Eq)]
        struct Pair(u64, u64);

        extern "C" fn recorded(_: usize, channel: u64, message: u64, _: *mut u64) -> Pair {
            Pair(1, channel + message)
        }

        #[test]
        fn the_record_s_pair_comes_back_in_its_two_registers() {
            RECORD.store(
                recorded as extern "C" fn(usize, u64, u64, *mut u64) -> Pair as usize,
                Ordering::Release,
            );
            // SAFETY: on arm64 both conventions take these arguments and give this pair back in the
            // same registers, which is what the test is about.
            let call: extern "C" fn(usize, u64, u64, *mut u64) -> Pair =
                unsafe { std::mem::transmute(record_detour as RecordFn) };
            let (mut edit, mut delete) = (5u64, DELETE);
            assert_eq!(call(0, 900_001, 900_002, &mut edit), Pair(1, 1_800_003));
            assert!(!skips_removal(900_002));
            assert_eq!(call(0, 900_001, 900_003, &mut delete), Pair(0, 0));
            assert!(skips_removal(900_003));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_delete_of_a_message_is_given_up() {
        assert!(gives_up(1, 2, Some(DELETE)));
        assert!(!gives_up(1, 2, Some(0x1234)), "an edit");
        assert!(!gives_up(1, 2, None));
        assert!(!gives_up(0, 2, Some(DELETE)));
        assert!(!gives_up(1, 0, Some(DELETE)));
    }

    #[test]
    fn a_given_up_delete_skips_its_removal_only() {
        note_given_up(77);
        assert!(skips_removal(77));
        assert!(!skips_removal(78));
    }
}
