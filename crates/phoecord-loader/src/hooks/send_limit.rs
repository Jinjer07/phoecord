//! SplitLargeMessages: a text over your limit gets through the message box's own length check.
//!
//! When you press Enter, Phoenix makes the message with `compose` and that asks for the longest
//! message the account may send (`phoecord_sigs::locate::send_limit`). Over it the client opens
//! its "Your message is too long" window and sends nothing. What was made is checked twice more
//! where it is sent, and a message over the limit is dropped there without a word, its text with
//! it. Four detours change that alone: the ones on `compose` and on the two functions the sender
//! checks with (`expand`, `sent`) note the text for as long as they run, the one on the limit answers a high one inside them,
//! when the text fits in as many messages as the plugin may make of it. A text that does not fit
//! gets the client's own window as before, and stays in the message box. The counter, edits and
//! forum posts ask for the limit outside them and get the true one. A build where one of the
//! four is not found gets none of them.
//!
//! The message then leaves with its whole text, and the plugin cuts it on the way
//! (`phoecord_plugins::split_large_messages`).
//!
//! x86-64, Windows and Linux; macOS on arm64 (#1657), where the account's tier is not known here
//! and the client's own answer counts. `[plugins.split_large_messages]`, off by default: `enabled` is read
//! when the client starts, and it and `maxParts` again after each edit of the settings page.

use phoecord_plugins::character_counter::limit_for;
use phoecord_plugins::fake_nitro_view::shared_view;
use phoecord_plugins::split_large_messages::{self as split, SETTING_MAX};
use phoecord_transport::config::Config;
use std::sync::atomic::{AtomicUsize, Ordering};

/// SplitLargeMessages' table in `config.toml`.
pub const ID: &str = split::PLUGIN_ID;

/// What the message box is told instead: more than any text the plugin may split. The client
/// counts the text with its emoji and mentions written out, which is longer than what is typed.
#[cfg_attr(
    not(all(native_hooks, any(target_arch = "x86_64", target_os = "macos"))),
    allow(dead_code)
)]
const HIGH: usize = 1_000_000;
/// The longest text looked at, in bytes.
#[cfg_attr(
    not(all(native_hooks, any(target_arch = "x86_64", target_os = "macos"))),
    allow(dead_code)
)]
const MAX_TEXT: usize = 1 << 20;

/// The most messages of one text; 0 with the plugin off.
static MAX_PARTS: AtomicUsize = AtomicUsize::new(0);

/// The longest message the client last said it allows; 0 before it was asked.
#[cfg(target_os = "macos")]
static SEEN: AtomicUsize = AtomicUsize::new(0);

/// The client's own limit for CharacterCounter on macOS, 0 while it is not known: the message box
/// asks for it as it is drawn, and the detour on that function notes the answer.
#[cfg(target_os = "macos")]
pub fn seen() -> usize {
    SEEN.load(Ordering::Relaxed)
}

/// Takes the settings of `config`: at start and after an edit on the settings page.
pub fn apply(config: &Config) {
    MAX_PARTS.store(allowed(config), Ordering::Relaxed);
}

/// The most messages `config` allows one text; 0 with the plugin off.
fn allowed(config: &Config) -> usize {
    if config.is_enabled(ID) {
        let set = config.plugins.get(ID).and_then(|t| t.get(SETTING_MAX));
        split::max_parts(set.and_then(|v| v.as_integer().or(v.as_float().map(|f| f as i64))))
    } else {
        0
    }
}

/// How many messages `text` becomes when the client's limit is `limit`; `None` with the plugin
/// off, and when it is more than allowed. The tier FakeNitro remembers comes before the client's
/// answer, which is then the faked one.
pub fn parts(text: &str, limit: usize) -> Option<usize> {
    let view = shared_view();
    let real = crate::hooks::shown_account::among(&view.accounts())
        .and_then(|account| view.real_premium(account))
        .map(|t| limit_for(Some(t)));
    fits(
        text,
        real.unwrap_or(limit),
        MAX_PARTS.load(Ordering::Relaxed),
    )
}

fn fits(text: &str, limit: usize, max: usize) -> Option<usize> {
    (max > 0)
        .then(|| split::parts_of(text, limit, max))
        .flatten()
}

#[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
pub use install::prepare_configured;
#[cfg(target_os = "macos")]
pub use install::prepare_seen;

#[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
mod install {
    use super::{HIGH, ID, MAX_TEXT};
    use crate::hook::{HookError, HookSet};
    use crate::log::Logger;
    use phoecord_sigs::locate::send_limit::SendLimit;
    use phoecord_transport::config::Config;
    use std::cell::Cell;
    use std::panic::{self, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// `limit(ctx)`; a few more words go along.
    type LimitFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;
    /// `compose(out, _, _, text, len, uploads, ..)`: the locator refuses one that takes more
    /// than these.
    type ComposeFn = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> usize;

    /// `expand(out, _, channel, text, len, ..)`: as above, eight.
    type ExpandFn = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> usize;
    /// `sent(out, _, text, len)`: the locator refuses one that takes more.
    type SentFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;

    static LIMIT: AtomicUsize = AtomicUsize::new(0);
    static EXPAND: AtomicUsize = AtomicUsize::new(0);
    static SENT: AtomicUsize = AtomicUsize::new(0);
    static COMPOSE: AtomicUsize = AtomicUsize::new(0);
    static LOGGED: AtomicBool = AtomicBool::new(false);

    thread_local! {
        /// The text `compose`, `expand` or `sent` was given, while it runs.
        static TEXT: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    }

    /// Puts what was noted before back, on a panic of the client's too.
    struct Noted(Option<(usize, usize)>);

    impl Noted {
        /// Notes `text` until this is dropped.
        fn text(text: usize, len: usize) -> Noted {
            Noted(
                TEXT.try_with(|t| t.replace(Some((text, len))))
                    .unwrap_or(None),
            )
        }
    }

    impl Drop for Noted {
        fn drop(&mut self) {
            let _ = TEXT.try_with(|t| t.set(self.0));
        }
    }

    /// Prepares the detours in `set` when `config` switches the plugin on, from the structural
    /// `send_limit` layout of the client at `base`, and takes the settings. Logs why not; returns
    /// what to log once the set is installed.
    ///
    /// # Safety
    /// `base` must be the load address of the image the structural locators ran on.
    pub unsafe fn prepare_configured(
        log: &Logger,
        set: &mut HookSet,
        base: usize,
        config: &Config,
    ) -> Option<String> {
        if !config.is_enabled(ID) || crate::hooks::skip::skipped("send_limit") {
            return None;
        }
        let off = |why: &str| {
            log.log(&format!(
                "{ID}: off, the client refuses long texts itself ({why})"
            ));
            None
        };
        let found = match crate::structural::layouts().map(|l| &l.send_limit) {
            Some(Ok(found)) => *found,
            Some(Err(e)) => return off(e),
            None => return off("no structural locators on this build"),
        };
        super::apply(config);
        let before = set.len();
        // SAFETY: the unique matches of their locator in this image, which checked how many
        // arguments they take.
        match unsafe { hook(set, base, found) } {
            Ok(()) => Some(format!(
                "{ID}: on (limit rva {:#x}, compose rva {:#x}, expand rva {:#x}, sent rva {:#x})",
                found.limit, found.compose, found.expand, found.sent
            )),
            Err(e) => {
                let _ = set.roll_back(before);
                off(&e.to_string())
            }
        }
    }

    /// Prepares the detour on the limit alone, for [`super::seen`], unless SplitLargeMessages' four
    /// are prepared: theirs notes it too. `Err` when there is none.
    ///
    /// # Safety
    /// As [`prepare_configured`].
    #[cfg(target_os = "macos")]
    pub unsafe fn prepare_seen(set: &mut HookSet, base: usize) -> Result<(), String> {
        if LIMIT.load(Ordering::Acquire) != 0 {
            return Ok(());
        }
        let found = match crate::structural::layouts().map(|l| &l.send_limit) {
            Some(Ok(found)) => *found,
            Some(Err(e)) => return Err(e.clone()),
            None => return Err("no structural locators on this build".to_owned()),
        };
        // SAFETY: the caller's contract; the locator's one match in this image.
        unsafe { hook_limit(set, base + found.limit) }.map_err(|e| e.to_string())
    }

    /// Puts the detour on the limit at `at`, with no text noted: it changes no answer.
    ///
    /// # Safety
    /// It must be that function in this process.
    #[cfg(target_os = "macos")]
    pub(super) unsafe fn hook_limit(set: &mut HookSet, at: usize) -> Result<(), HookError> {
        let detour = limit as LimitFn as *const ();
        // SAFETY: the caller's contract; the detour has the function's signature.
        let original = unsafe { set.add(at as *const (), detour) }?.original() as usize;
        LIMIT.store(original, Ordering::Release);
        Ok(())
    }

    /// Puts the four detours on the functions `found` names in the image at `base`.
    ///
    /// arm64 returns what `compose`, `expand` and `sent` make through `x8`: their detours are
    /// entered, and the originals called, the way they are written, the return slot first.
    /// `compose` takes words on the stack there too.
    ///
    /// # Safety
    /// They must be those functions in this process.
    pub(super) unsafe fn hook(
        set: &mut HookSet,
        base: usize,
        found: SendLimit,
    ) -> Result<(), HookError> {
        #[cfg(target_os = "macos")]
        use crate::macos::call::{sret_entry, sret_entry_wide, sret_thunk, sret_thunk_wide};
        let mut put = |rva: usize, detour: usize| {
            // SAFETY: the caller's contract; each detour below has its function's signature.
            unsafe { set.add((base + rva) as *const (), detour as *const ()) }
                .map(|hook| hook.original() as usize)
        };
        let compose = compose as ComposeFn as *const () as usize;
        let expand = expand as ExpandFn as *const () as usize;
        let sent = sent as SentFn as *const () as usize;
        #[cfg(target_os = "macos")]
        let (compose, expand, sent) = (
            sret_entry_wide(compose)?,
            sret_entry(expand)?,
            sret_entry(sent)?,
        );
        let limit = put(found.limit, limit as LimitFn as *const () as usize)?;
        let compose = put(found.compose, compose)?;
        let expand = put(found.expand, expand)?;
        let sent = put(found.sent, sent)?;
        #[cfg(target_os = "macos")]
        let (compose, expand, sent) = (
            sret_thunk_wide(compose)?,
            sret_thunk(expand)?,
            sret_thunk(sent)?,
        );
        LIMIT.store(limit, Ordering::Release);
        COMPOSE.store(compose, Ordering::Release);
        EXPAND.store(expand, Ordering::Release);
        SENT.store(sent, Ordering::Release);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn compose(
        out: usize,
        a1: usize,
        a2: usize,
        text: usize,
        len: usize,
        a5: usize,
        a6: usize,
        a7: usize,
        a8: usize,
        a9: usize,
        a10: usize,
        a11: usize,
    ) -> usize {
        let _noted = Noted::text(text, len);
        // SAFETY: stored by `prepare_configured` before the hook was installed; the client's own
        // argument words, those past its own read from the caller's frame and ignored.
        unsafe {
            let original: ComposeFn = std::mem::transmute(COMPOSE.load(Ordering::Acquire));
            original(out, a1, a2, text, len, a5, a6, a7, a8, a9, a10, a11)
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn expand(
        out: usize,
        a1: usize,
        a2: usize,
        text: usize,
        len: usize,
        a5: usize,
        a6: usize,
        a7: usize,
    ) -> usize {
        let _noted = Noted::text(text, len);
        // SAFETY: as above.
        unsafe {
            let original: ExpandFn = std::mem::transmute(EXPAND.load(Ordering::Acquire));
            original(out, a1, a2, text, len, a5, a6, a7)
        }
    }

    unsafe extern "C-unwind" fn sent(out: usize, a1: usize, text: usize, len: usize) -> usize {
        let _noted = Noted::text(text, len);
        // SAFETY: as above.
        unsafe {
            let original: SentFn = std::mem::transmute(SENT.load(Ordering::Acquire));
            original(out, a1, text, len)
        }
    }

    unsafe extern "C-unwind" fn limit(ctx: usize, a1: usize, a2: usize, a3: usize) -> usize {
        // SAFETY: as above.
        let own = unsafe {
            let original: LimitFn = std::mem::transmute(LIMIT.load(Ordering::Acquire));
            original(ctx, a1, a2, a3)
        };
        #[cfg(target_os = "macos")]
        super::SEEN.store(own, Ordering::Relaxed);
        let Some((text, len)) = TEXT.try_with(Cell::get).ok().flatten() else {
            return own;
        };
        if text == 0 || len <= own || len > MAX_TEXT {
            // Bytes are never fewer than what is counted; a text written out longer than typed
            // still fits in two messages or gets the client's window.
            return own;
        }
        // Nothing may unwind into the client; without an answer its own limit stands.
        let parts = panic::catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: the text `compose`, `expand` or `sent` was given, borrowed until it returns; this
            // runs inside it, on its thread.
            let bytes = unsafe { std::slice::from_raw_parts(text as *const u8, len) };
            super::parts(std::str::from_utf8(bytes).ok()?, own)
        }));
        let Ok(Some(parts)) = parts else {
            return own;
        };
        if parts > 1 && !LOGGED.swap(true, Ordering::Relaxed) {
            Logger::from_env().log(&format!(
                "{ID}: a text over the limit is let through ({parts} messages)"
            ));
        }
        HIGH
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the client's functions give back here: the limit they were told, and what they took.
    #[cfg(target_os = "macos")]
    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Made {
        limit: usize,
        given: [usize; 10],
    }

    /// The client's four functions in their arm64 shapes.
    #[cfg(target_os = "macos")]
    mod client {
        use super::Made;
        use std::hint::black_box;

        pub type Limit = extern "C-unwind" fn(usize) -> usize;
        pub type Few = extern "C-unwind" fn(usize, usize, usize, usize) -> Made;
        pub type Sent = extern "C-unwind" fn(usize, usize, usize) -> Made;
        #[rustfmt::skip]
        pub type Compose = extern "C-unwind" fn(
            usize, usize, usize, usize, usize, usize, usize, usize, usize, usize,
        ) -> Made;

        fn told() -> usize {
            black_box(limit as Limit)(0)
        }

        #[inline(never)]
        pub extern "C-unwind" fn limit(ctx: usize) -> usize {
            2000 + black_box(ctx)
        }

        /// The limit of a client where only that is hooked.
        #[inline(never)]
        pub extern "C-unwind" fn nitro(ctx: usize) -> usize {
            4000 + black_box(ctx)
        }

        #[inline(never)]
        #[rustfmt::skip]
        #[allow(clippy::too_many_arguments)]
        pub extern "C-unwind" fn compose(
            a: usize, b: usize, c: usize, d: usize, e: usize,
            f: usize, g: usize, h: usize, i: usize, j: usize,
        ) -> Made {
            Made { limit: told(), given: [a, b, c, d, e, f, g, h, i, j] }
        }

        #[inline(never)]
        pub extern "C-unwind" fn expand(a: usize, b: usize, c: usize, d: usize) -> Made {
            Made {
                limit: told(),
                given: [a, b, c, d, 0, 0, 0, 0, 0, 1],
            }
        }

        #[inline(never)]
        pub extern "C-unwind" fn sent(a: usize, b: usize, c: usize) -> Made {
            Made {
                limit: told(),
                given: [a, b, c, 0, 0, 0, 0, 0, 0, 2],
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_is_told_a_high_limit_only_for_a_text_that_fits() {
        use std::hint::black_box;
        // CharacterCounter alone: the limit's detour notes the answer and leaves it. In this test
        // because the detours keep the client's function in one place.
        let mut alone = crate::hook::HookSet::new();
        // SAFETY: the stand-in has the shape of the client's function.
        alone
            .install_new(|set| unsafe {
                install::hook_limit(set, client::nitro as client::Limit as usize)
            })
            .unwrap();
        assert_eq!(seen(), 0);
        assert_eq!(black_box(client::nitro as client::Limit)(0), 4000);
        assert_eq!(seen(), 4000);
        alone.uninstall_all().unwrap();
        let mut set = crate::hook::HookSet::new();
        let found = phoecord_sigs::locate::send_limit::SendLimit {
            limit: client::limit as client::Limit as usize,
            compose: client::compose as client::Compose as usize,
            expand: client::expand as client::Few as usize,
            sent: client::sent as client::Sent as usize,
        };
        // SAFETY: the stand-ins have the shapes of the client's functions.
        set.install_new(|set| unsafe { install::hook(set, 0, found) })
            .unwrap();
        // Called through pointers the optimizer does not follow, as the client's code would.
        let compose = black_box(client::compose as client::Compose);
        let expand = black_box(client::expand as client::Few);
        let sent = black_box(client::sent as client::Sent);
        let calls = |text: &str| {
            let (at, len) = (text.as_ptr() as usize, text.len());
            // Other tests take settings of their own meanwhile.
            MAX_PARTS.store(5, Ordering::Relaxed);
            let made = [
                compose(1, 2, at, len, 5, 6, 7, 8, 9, 10),
                expand(1, 2, at, len),
                sent(1, at, len),
            ];
            assert_eq!(made[0].given, [1, 2, at, len, 5, 6, 7, 8, 9, 10]);
            assert_eq!(made[1].given, [1, 2, at, len, 0, 0, 0, 0, 0, 1]);
            assert_eq!(made[2].given, [1, at, len, 0, 0, 0, 0, 0, 0, 2]);
            made.map(|m| m.limit)
        };
        let fits = "word ".repeat(1000);
        assert!((0..1000).any(|_| calls(&fits) == [HIGH; 3]));
        assert_eq!(calls(&"word ".repeat(20_000)), [2000; 3], "too many parts");
        assert_eq!(calls("hi"), [2000; 3]);
        // The counter asks outside them.
        assert_eq!(black_box(client::limit as client::Limit)(0), 2000);
        assert_eq!(seen(), 2000, "the client's own answer, not the high one");
    }

    /// Without the process's settings, which other tests set at the same time.
    #[test]
    fn a_text_is_let_through_when_it_fits_in_the_messages_allowed() {
        let long = "word ".repeat(1000);
        let fits = |config: &str, text: &str, limit| {
            fits(text, limit, allowed(&toml::from_str(config).unwrap()))
        };
        let off = "[plugins.split_large_messages]\nmaxParts = 5";
        assert_eq!(fits(off, &long, 2000), None, "off");
        let on = "[plugins.split_large_messages]\nenabled = true";
        assert_eq!(fits(on, &long, 2000), Some(3));
        assert_eq!(fits(on, &long, 4000), Some(2));
        assert_eq!(fits(on, "hi", 2000), Some(1));
        let two = "[plugins.split_large_messages]\nenabled = true\nmaxParts = 2";
        assert_eq!(fits(two, &long, 2000), None, "too many");
        let switched_off = "[plugins.split_large_messages]\nenabled = false";
        assert_eq!(fits(switched_off, &long, 2000), None);
    }
}
