//! MessageLogger's client patches (task 2.4.11): the client's own logic skips the messages
//! MessageLogger keeps on screen after their deletion, as Vencord's MessageLogger has it.
//!
//! MessageLogger turns a deletion into an update, so the client still holds such a message as
//! an ordinary one. Without a patch the Up arrow (`chat::EditLastMessage`) opens the editor on a
//! deleted message of yours, whose edit then fails.
//!
//! # Replies
//!
//! Needs no patch here. Vencord makes the client's `ReferencedMessageStore` ignore deletions so
//! a reply's preview keeps the deleted message; MessageLogger already keeps the deletion of a
//! message it holds from the client (an update arrives instead), so the preview stays.
//!
//! # Actions
//!
//! The message menu leaves out the actions that would fail on such a message (edit, reply,
//! forward, thread, pin, delete, mark unread, bookmark, reminder), as Vencord's MessageLogger
//! does: the context menu hook takes each one out right after the client appended it
//! (`hooks::context_menu::HideDeleted`, with [`deleted`]).
//!
//! # Edit-last
//!
//! From ken's static RE of 0.1.0.2208 (private recon note
//! `ken-static-2.4.11-edit-last-2026-12-03.md`): the action's handler asks the message store for
//! the channel's last editable message. The store walks the channel's messages newest first and
//! calls one small predicate on each ([`crate::hooks::found::LastEditablePick`]): it returns the
//! message when it is the user's and editable, else null, and the walk stops at the first
//! message it returns. The detour calls the original and turns a message MessageLogger marked
//! deleted into null, so the walk goes on to the one before it.
//!
//! Windows x64: `pick(env, item) -> *const Message`, `item` a 16-byte slot of the channel's
//! list. A returned message holds its id at [`MESSAGE_ID`].
//!
//! macOS arm64: the walk has no such predicate of its own, so the detour is on the check it asks of
//! each message, whether you may edit it (`phoecord_sigs::locate::edit_last`), and answers no for
//! one marked deleted. On with `PHOECORD_MAC_TRY=edit_last` until it has run on a Mac.
//!
//! # `+:emoji:`
//!
//! From ken's live stack probe on 0.1.0.2208 (2026-12-03, private recon note
//! `ken-static-2.4.11-edit-last-2026-12-03.md`): the composer command reacts through the
//! reaction call ([`crate::hooks::found::EmojiCommand`], `reaction_add`:
//! `(out, channel, message, emoji, …)`) from one step of the command's future
//! (`reaction_command_step`), synchronously, on the UI thread; a click on a reaction reaches the
//! same call by another path. A detour on the step marks the thread while it runs
//! ([`in_command`]); one on the call swaps a message MessageLogger keeps after deletion for the
//! newest live message of the channel before it ([`retarget`], from the plugin's
//! `Marks::newest_live_before`), as Vencord's MessageLogger has `+:emoji:` skip deleted
//! messages. With none known the call goes out unchanged. A click on a deleted message's reaction
//! is left as it is.
//!
//! On 2.0.x (Stable 2.0.101321 and 2.0.101652, task 2.4.34) the step is the poll of the future the
//! chat pane's submit spawns for the reaction (`chat/pane_submit.rs`); one copy, no twin. Its
//! first run and the first reaction call inside it each write one `loader.log` line, for a live
//! check.
//!
//! The marks are those of the built-in plugin in this process ([`deleted`]): an in-process
//! launch, or one whose message rows draw the proxy's (`logger_marks`, Linux and macOS). Through
//! the proxy on Windows nothing is marked here and the patch changes nothing. On with
//! `[plugins.message_logger] enabled = true`. **Not run on Phoenix** (2.5.1).

use super::abi::Memory;

/// In a message the predicate returns: its id.
pub const MESSAGE_ID: usize = 0x1d8;

/// Whether the message at `msg` (as the predicate returned it) must be skipped: its id is one
/// `deleted` says yes to. A message whose id cannot be read is kept, as the client chose it.
pub fn skip(mem: &dyn Memory, msg: usize, deleted: impl Fn(u64) -> bool) -> bool {
    skip_at(mem, msg, MESSAGE_ID, deleted)
}

/// [`skip`] for a message whose id is at `id_at`.
fn skip_at(mem: &dyn Memory, msg: usize, id_at: usize, deleted: impl Fn(u64) -> bool) -> bool {
    if msg == 0 {
        return false;
    }
    msg.checked_add(id_at)
        .and_then(|at| mem.word(at))
        .is_some_and(|id| id != 0 && deleted(id as u64))
}

/// The ids MessageLogger keeps after their deletion, in this process.
pub fn deleted(id: u64) -> bool {
    phoecord_plugins::message_logger::shared_marks().is_deleted(id)
}

/// The message `+:emoji:` reacts to: `message` unless it is one `deleted` says yes to, then
/// `live(channel, message)` (the newest live message before it) when known.
pub fn retarget(
    channel: u64,
    message: u64,
    deleted: impl Fn(u64) -> bool,
    live: impl Fn(u64, u64) -> Option<u64>,
) -> u64 {
    if deleted(message) {
        live(channel, message).unwrap_or(message)
    } else {
        message
    }
}

/// The newest live message of `channel` before `message`, as the built-in plugin saw them.
pub fn newest_live(channel: u64, message: u64) -> Option<u64> {
    phoecord_plugins::message_logger::shared_marks().newest_live_before(channel, message)
}

thread_local! {
    static IN_COMMAND: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Whether this thread is inside the `+:emoji:` command's step.
pub fn in_command() -> bool {
    IN_COMMAND.with(|c| c.get() > 0)
}

/// Runs `f` marked as inside the command's step (nested calls count).
pub fn as_command<R>(f: impl FnOnce() -> R) -> R {
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            IN_COMMAND.with(|c| c.set(c.get().saturating_sub(1)));
        }
    }
    IN_COMMAND.with(|c| c.set(c.get() + 1));
    let _leave = Leave;
    f()
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::{prepare_edit_last, prepare_emoji_command};

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{as_command, deleted, in_command, newest_live, retarget, skip};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// Windows x64: the scan's predicate, `pick(env, item) -> message or null`.
    type PickFn = unsafe extern "C-unwind" fn(usize, usize) -> usize;

    /// The relocated original, set before the hook set is installed.
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    /// Prepares the detour over the predicate at `target`.
    ///
    /// # Safety
    /// `target` must be the entry of the scan's predicate, located by its signature, with enough
    /// relocatable bytes at its start.
    pub unsafe fn prepare_edit_last(set: &mut HookSet, target: usize) -> Result<(), HookError> {
        // SAFETY: forwarded from the caller's contract; `pick` has the signature and ABI of the
        // function it covers and passes both arguments to it unchanged.
        let hook = unsafe { set.add(target as *const (), pick as PickFn as *const ()) }?;
        // Stored before the set is installed, so the detour never runs without it.
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }

    /// Windows x64: the command's step, a future's poll `(out, state) -> out`. The detour passes
    /// all four register arguments on, so a poll that also takes its `Context` in the third (2.0.x
    /// builds, task 2.4.34) gets it unchanged.
    type StepFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;
    /// Windows x64: the reaction call, `(out, channel, message, emoji, emoji_len, a5, a6)`
    /// (live probe: the channel and the message are the 2nd and 3rd arguments).
    type ReactFn = unsafe extern "C-unwind" fn(usize, u64, u64, usize, usize, usize, usize);

    static STEP: AtomicUsize = AtomicUsize::new(0);
    static STEP_TWIN: AtomicUsize = AtomicUsize::new(0);
    static REACT: AtomicUsize = AtomicUsize::new(0);
    /// Whether the one-shot `loader.log` lines of a live check were written: the step's first
    /// run, the first reaction call inside it.
    static STEP_SEEN: AtomicBool = AtomicBool::new(false);
    static REACT_SEEN: AtomicBool = AtomicBool::new(false);

    /// Writes `line` to `loader.log` the first time `seen` is set.
    fn once(seen: &AtomicBool, line: &str) {
        if !seen.swap(true, Ordering::AcqRel) {
            crate::log::Logger::from_env().log(line);
        }
    }

    /// Prepares the `+:emoji:` detours over the command's step at `step` (and its identical twin
    /// `twin`, when the build has two copies) and the reaction call at `react`.
    ///
    /// # Safety
    /// All must be the entries their signatures located, with enough relocatable bytes at their
    /// start, and have the signatures above.
    pub unsafe fn prepare_emoji_command(
        set: &mut HookSet,
        step: usize,
        twin: Option<usize>,
        react: usize,
    ) -> Result<(), HookError> {
        // SAFETY: forwarded from the caller's contract; each detour has the signature and ABI of
        // the function it covers and passes its arguments on.
        let hook = unsafe { set.add(react as *const (), on_react as ReactFn as *const ()) }?;
        REACT.store(hook.original() as usize, Ordering::Release);
        // SAFETY: as above.
        let hook = unsafe { set.add(step as *const (), on_step as StepFn as *const ()) }?;
        STEP.store(hook.original() as usize, Ordering::Release);
        if let Some(twin) = twin {
            // SAFETY: as above.
            let hook = unsafe { set.add(twin as *const (), on_step_twin as StepFn as *const ()) }?;
            STEP_TWIN.store(hook.original() as usize, Ordering::Release);
        }
        Ok(())
    }

    unsafe extern "C-unwind" fn on_step(out: usize, state: usize, a3: usize, a4: usize) -> usize {
        once(&STEP_SEEN, "message_logger: +:emoji: command step ran");
        as_command(|| {
            // SAFETY: the trampoline stored before install; arguments passed on as received.
            unsafe {
                let original: StepFn = std::mem::transmute(STEP.load(Ordering::Acquire));
                original(out, state, a3, a4)
            }
        })
    }

    unsafe extern "C-unwind" fn on_step_twin(
        out: usize,
        state: usize,
        a3: usize,
        a4: usize,
    ) -> usize {
        once(
            &STEP_SEEN,
            "message_logger: +:emoji: command step ran (twin)",
        );
        as_command(|| {
            // SAFETY: as in `on_step`, with the twin's trampoline.
            unsafe {
                let original: StepFn = std::mem::transmute(STEP_TWIN.load(Ordering::Acquire));
                original(out, state, a3, a4)
            }
        })
    }

    unsafe extern "C-unwind" fn on_react(
        out: usize,
        channel: u64,
        message: u64,
        emoji: usize,
        emoji_len: usize,
        a5: usize,
        a6: usize,
    ) {
        let chosen = if in_command() {
            once(
                &REACT_SEEN,
                "message_logger: +:emoji: reaction call reached from the command step",
            );
            std::panic::catch_unwind(|| retarget(channel, message, deleted, newest_live))
                .unwrap_or(message)
        } else {
            message
        };
        if chosen != message {
            crate::log::Logger::from_env()
                .log("message_logger: +:emoji: skipped a deleted message");
        }
        // SAFETY: the trampoline stored before install; every argument but the message passed
        // on as received, the message a snowflake of the same channel.
        unsafe {
            let original: ReactFn = std::mem::transmute(REACT.load(Ordering::Acquire));
            original(out, channel, chosen, emoji, emoji_len, a5, a6)
        }
    }

    /// The client's own predicate; a message MessageLogger marked deleted is not picked.
    unsafe extern "C-unwind" fn pick(env: usize, item: usize) -> usize {
        // SAFETY: the trampoline of the function this detour covers, stored before the detour
        // was installed; both arguments are passed on as received.
        let msg = unsafe {
            let original: PickFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            original(env, item)
        };
        if skip(&ProcessMemory, msg, deleted) {
            0
        } else {
            msg
        }
    }
}

#[cfg(all(native_hooks, target_os = "macos"))]
pub use mac::prepare_edit_last;

#[cfg(all(native_hooks, target_os = "macos"))]
mod mac {
    use super::{deleted, skip_at};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    use phoecord_sigs::locate::edit_last::EditLast;
    use std::panic;
    use std::sync::OnceLock;

    /// `check(message, user) -> bool`, the answer in the low bit of the register.
    type CheckFn = unsafe extern "C-unwind" fn(usize, usize) -> usize;

    /// The relocated original and where a message has its id, set before the hook set is installed.
    static CHECK: OnceLock<(usize, usize)> = OnceLock::new();

    /// Prepares the detour over the check of the client at `base`.
    ///
    /// # Safety
    /// `at` must be the unique match of its locator in the image at `base`.
    pub unsafe fn prepare_edit_last(
        set: &mut HookSet,
        base: usize,
        at: EditLast,
    ) -> Result<(), HookError> {
        // SAFETY: forwarded from the caller's contract; `check` has the signature of the function
        // it covers and passes both arguments on.
        let hook = unsafe {
            set.add(
                (base + at.check) as *const (),
                check as CheckFn as *const (),
            )
        }?;
        let _ = CHECK.set((hook.original() as usize, at.id));
        Ok(())
    }

    unsafe extern "C-unwind" fn check(message: usize, user: usize) -> usize {
        let Some(&(original, id_at)) = CHECK.get() else {
            // Not reachable: set before the hook is installed. No message is editable then.
            return 0;
        };
        // SAFETY: stored by `prepare_edit_last`; the client's own arguments.
        let editable = unsafe { std::mem::transmute::<usize, CheckFn>(original)(message, user) };
        if editable & 1 == 0 {
            return editable;
        }
        // Nothing may unwind into the client; it keeps its own answer then.
        let kept = panic::catch_unwind(|| skip_at(&ProcessMemory, message, id_at, deleted));
        if kept.unwrap_or(false) { 0 } else { editable }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_on_a_deleted_message_goes_to_the_newest_live_one() {
        let deleted = |id| id == 60;
        let live = |channel, before| (channel == 9 && before == 60).then_some(50);
        assert_eq!(retarget(9, 60, deleted, live), 50);
        assert_eq!(retarget(9, 55, deleted, live), 55, "a live message stays");
        assert_eq!(retarget(8, 60, deleted, live), 60, "none known: unchanged");
    }

    #[test]
    fn the_command_mark_holds_inside_nested_steps_only() {
        assert!(!in_command());
        as_command(|| {
            assert!(in_command());
            as_command(|| assert!(in_command()));
            assert!(in_command());
        });
        assert!(!in_command());
        let _ = std::panic::catch_unwind(|| as_command(|| panic!("step")));
        assert!(!in_command(), "left after an unwind too");
    }
    use std::collections::HashMap;

    struct Words(HashMap<usize, u64>);
    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            self.0.get(&addr).is_some_and(|word| {
                let bytes = word.to_le_bytes();
                buf.copy_from_slice(&bytes[..buf.len()]);
                true
            })
        }
    }

    const MSG: usize = 0x5000;

    fn message(id: u64) -> Words {
        Words(HashMap::from([(MSG + MESSAGE_ID, id)]))
    }

    #[test]
    fn a_deleted_message_is_skipped_and_others_are_kept() {
        let deleted = |id| id == 42;
        assert!(skip(&message(42), MSG, deleted));
        assert!(!skip(&message(43), MSG, deleted));
        // Another build's message has its id elsewhere.
        assert!(skip_at(
            &message(42),
            MSG - 0x10,
            MESSAGE_ID + 0x10,
            deleted
        ));
        assert!(!skip_at(&message(42), MSG, 0x10, deleted));
    }

    #[test]
    fn nothing_picked_or_unreadable_is_left_as_the_client_chose() {
        let all = |_| true;
        assert!(!skip(&message(42), 0, all), "null stays null");
        assert!(
            !skip(&Words(HashMap::new()), MSG, all),
            "unreadable is kept"
        );
        assert!(!skip(&message(0), MSG, all), "no id is kept");
    }
}
