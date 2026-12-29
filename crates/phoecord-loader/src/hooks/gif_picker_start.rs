//! BetterGifPicker: the GIF picker opens on your favourites (Vencord: BetterGifPicker).
//!
//! Ported from Vencord `src/plugins/betterGifPicker/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; author Samwich), whose one patch turns the picker's initial
//! `resultType: null` into `"Favorites"`.
//!
//! Phoenix's `GifPicker` keeps its view in one byte of its state: 0 is the front page (trending
//! and the categories), 4 is favourites mode. `GifPicker::new(out, ..) -> out` builds the value
//! with that byte left at its zero and never stores it, so the detour calls the original and then
//! sets the byte to 4, when it is 0, in the value it returns. The tile pick and the render do the
//! rest as they do when you click "Favorites" yourself (live on Stable 2.0.101321, 2026-12-15:
//! the picker opens on "← Favorites" with your GIFs loaded, and Back goes to the normal front
//! page). The byte's offset and the favourites value are read from the render by
//! `phoecord_sigs::locate::gif_picker_start`; nothing here is a fixed address.
//!
//! x86-64, Windows and Linux. The constructor takes the out pointer in the first argument register
//! and returns it, with more arguments after (four, one on the stack on 2.0.101321): the detour
//! passes on eight words and returns what the original returns.
//!
//! `[plugins.better_gif_picker]`, off by default, read once when the loader starts.

/// The plugin's table in `config.toml`.
pub const ID: &str = "better_gif_picker";

/// The most a mode byte's offset may be (the picker's state is a few KiB at most); an offset
/// past it is not written.
const MODE_MAX: usize = 0x2000;

/// Whether the byte at `mode` of the picker `out` should be set to `favorites`: `out` is a
/// returned picker (not null), `mode` is within the state, and the byte is still the front
/// page's 0.
///
/// # Safety
/// When `out` is not null and `mode` is below `MODE_MAX`, `out` must be valid for reading
/// `mode + 1` bytes: the picker the constructor just built (the locator took `mode` from the
/// picker's own render, and the constructor copies a value longer than it).
pub unsafe fn wants_favorites(out: *const u8, mode: usize, favorites: u8) -> bool {
    if out.is_null() || mode >= MODE_MAX || favorites == 0 {
        return false;
    }
    // SAFETY: the caller guarantees `out` is readable for `mode + 1` bytes.
    unsafe { out.add(mode).read() == 0 }
}

#[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
pub use install::prepare;

#[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
mod install {
    use crate::hook::{HookError, HookSet};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// `GifPicker::new`: the out pointer first, then its arguments (five on 2.0.101321), which
    /// the detour passes on as eight words.
    type NewFn = unsafe extern "C-unwind" fn(
        *mut u8,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> *mut u8;

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static MODE: AtomicUsize = AtomicUsize::new(0);
    static FAVORITES: AtomicUsize = AtomicUsize::new(0);
    static LOGGED: AtomicBool = AtomicBool::new(false);

    unsafe extern "C-unwind" fn new_picker(
        out: *mut u8,
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
    ) -> *mut u8 {
        // SAFETY: stored by `prepare` before the hook was installed; the original runs with
        // Phoenix's own arguments.
        let made = unsafe {
            let original: NewFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            original(out, a1, a2, a3, a4, a5, a6, a7)
        };
        let mode = MODE.load(Ordering::Relaxed);
        let favorites = FAVORITES.load(Ordering::Relaxed) as u8;
        // The out pointer comes back as the return value; anything else is not a picker made
        // here and is left alone.
        // SAFETY: `made` is the picker the original just built (see `wants_favorites`).
        if made == out && unsafe { super::wants_favorites(made, mode, favorites) } {
            // SAFETY: `wants_favorites` checked the byte is inside the value just built.
            unsafe { made.add(mode).write(favorites) };
            if !LOGGED.swap(true, Ordering::Relaxed) {
                crate::log::Logger::from_env().log(&format!(
                    "{}: the GIF picker opens on Favorites (mode byte +{mode:#x} set to {favorites})",
                    super::ID
                ));
            }
        }
        made
    }

    /// Prepares the detour over `GifPicker::new` at `target`, which sets the byte at `mode` to
    /// `favorites` in a picker that left it 0.
    ///
    /// # Safety
    /// `target` must be the entry of `GifPicker::new`, located by the structural locator, with
    /// enough relocatable bytes at its start, and `mode` the offset of the picker's mode byte
    /// within the value it builds.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        mode: usize,
        favorites: u8,
    ) -> Result<(), HookError> {
        MODE.store(mode, Ordering::Relaxed);
        FAVORITES.store(usize::from(favorites), Ordering::Relaxed);
        // SAFETY: forwarded from the caller's contract; `new_picker` takes and passes on every
        // argument word.
        let detour = new_picker as NewFn as *const () as usize;
        // arm64 returns the picker through `x8`: the detour is entered, and the original called,
        // the way it is written, the return slot first.
        #[cfg(target_os = "macos")]
        let detour = crate::macos::call::sret_entry(detour).map_err(HookError::from)?;
        let hook = unsafe { set.add(target as *const (), detour as *const ()) }?;
        let original = hook.original() as usize;
        #[cfg(target_os = "macos")]
        let original = crate::macos::call::sret_thunk(original).map_err(HookError::from)?;
        ORIGINAL.store(original, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `GifPicker::new` as arm64 has it: four arguments, the picker through `x8`.
    #[cfg(target_os = "macos")]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Picker {
        given: [usize; 4],
        bytes: [u8; 64],
    }

    #[cfg(target_os = "macos")]
    #[inline(never)]
    extern "C-unwind" fn new_picker(a: usize, b: usize, c: usize, mode: usize) -> Picker {
        let mut bytes = [7; 64];
        bytes[0] = std::hint::black_box(mode) as u8;
        Picker {
            given: [a, b, c, mode],
            bytes,
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_macos_picker_opens_on_the_favourites() {
        type New = extern "C-unwind" fn(usize, usize, usize, usize) -> Picker;
        let mut set = crate::hook::HookSet::new();
        let at = std::mem::offset_of!(Picker, bytes);
        // SAFETY: the stand-in above has the constructor's arm64 shape.
        let hooked =
            set.install_new(|set| unsafe { prepare(set, new_picker as New as usize, at, 4) });
        hooked.unwrap();
        // Called through a pointer the optimizer does not follow, as the client's code would.
        let new = std::hint::black_box(new_picker as New);
        let picker = new(11, 12, 13, 0);
        assert_eq!(picker.given, [11, 12, 13, 0]);
        assert_eq!(picker.bytes[0], 4, "the front page becomes the favourites");
        assert_eq!(picker.bytes[1..], [7; 63]);
        assert_eq!(
            new(11, 12, 13, 2).bytes[0],
            2,
            "a mode the client chose stays"
        );
    }

    #[test]
    fn only_a_picker_still_on_the_front_page_is_set() {
        let mut picker = [0u8; 64];
        // SAFETY: `picker` is 64 bytes, every offset read below is inside it or not read.
        unsafe {
            assert!(wants_favorites(picker.as_ptr(), 0x20, 4));
            picker[0x20] = 2;
            assert!(!wants_favorites(picker.as_ptr(), 0x20, 4), "already a mode");
            assert!(!wants_favorites(std::ptr::null(), 0x20, 4));
            assert!(!wants_favorites(picker.as_ptr(), MODE_MAX, 4));
            assert!(!wants_favorites(picker.as_ptr(), 0x20, 0));
        }
    }
}
