//! Grayscale glyphs while the backdrop shows.
//!
//! GPUI draws text in an opaque window with subpixel (ClearType) glyphs. Their blend mixes each
//! colour channel on its own and leaves the frame's alpha as it was: right in a frame cleared to
//! opaque white. While [`super::layer`] shows its picture the frame starts from nothing
//! ([`super::clear`]), so wherever the theme left a panel transparent a glyph stays at alpha 0
//! and Windows composes it as almost nothing: dark text vanishes, light text is a faint glow, and
//! text on a translucent panel is only as strong as the panel. Seen with a light theme whose chat
//! and Friends list are fully transparent: names and statuses were gone, the avatars and buttons
//! were there.
//!
//! GPUI itself draws grayscale glyphs in a transparent window, whose blend writes the alpha. To
//! GPUI this window stays opaque, so while the picture shows the window's text rendering mode is
//! set to grayscale, as `App::set_text_rendering_mode` would, and back to what it was once the
//! picture no longer shows. The mode is a `Rc<Cell<TextRenderingMode>>` the windows share with the
//! app; its place in `Window` is read off `paint_glyph`
//! (`phoecord_sigs::locate::paint::Paints::text_mode`). It is written on the UI thread before the
//! root view renders, ahead of that frame's paint, and the window is refreshed so the views GPUI
//! caches paint their text again.

use crate::hooks::abi::Memory;
use crate::hooks::guard::LogFn;
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// GPUI's `TextRenderingMode`: the platform's choice (subpixel where ClearType is on), subpixel,
/// grayscale.
pub const PLATFORM_DEFAULT: u8 = 0;
pub const SUBPIXEL: u8 = 1;
pub const GRAYSCALE: u8 = 2;

/// In the mode's `Rc`: the cell's byte, after the two counts.
const VALUE: usize = phoecord_sigs::locate::paint::TEXT_MODE_VALUE;

/// Offset in `Window` of the mode's `Rc`; 0: not known, nothing is done.
static FIELD: AtomicUsize = AtomicUsize::new(0);

/// The mode the cell held before it was set to grayscale; [`NONE`]: it was not set here.
static SAVED: AtomicU8 = AtomicU8::new(NONE);
const NONE: u8 = u8::MAX;

/// Says where `Window` keeps the mode's `Rc`, from the structural locators.
pub fn set_field(offset: usize) {
    FIELD.store(offset, Ordering::Release);
}

/// What a frame does with the cell: the mode to write, if any, and the mode to keep for later.
///
/// While the picture shows, any mode but grayscale is put aside and grayscale written; once it no
/// longer shows, the mode put aside comes back, unless the cell was changed since (then it stays
/// as the client set it). A value that is no mode is left alone.
fn next(shown: bool, current: u8, saved: Option<u8>) -> (Option<u8>, Option<u8>) {
    if current > GRAYSCALE {
        return (None, saved);
    }
    match (shown, saved) {
        (true, _) if current == GRAYSCALE => (None, saved),
        (true, saved) => (Some(GRAYSCALE), saved.or(Some(current))),
        (false, Some(mode)) if current == GRAYSCALE => (Some(mode), None),
        (false, _) => (None, None),
    }
}

/// Whether the backdrop's picture covers the window now.
fn shown() -> bool {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        super::clear::is_shown()
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        false
    }
}

/// The [`ViewHook`] on the root view's render that keeps the mode.
pub struct TextModeHook<M> {
    memory: M,
    log: LogFn,
    shown: fn() -> bool,
}

impl<M: Memory + Send + Sync + 'static> TextModeHook<M> {
    pub fn new(memory: M, log: LogFn) -> Self {
        TextModeHook { memory, log, shown }
    }

    /// The cell's address in `window`, when the `Rc` there reads as one.
    fn cell(&self, window: usize, field: usize) -> Option<usize> {
        let rc = self
            .memory
            .word(window.checked_add(field)?)
            .filter(|&rc| rc != 0 && rc % 8 == 0)?;
        // A live `Rc`: at least one strong and one weak count.
        let strong = self.memory.word(rc)?;
        let weak = self.memory.word(rc.checked_add(8)?)?;
        (strong >= 1 && weak >= 1).then_some(rc + VALUE)
    }

    /// Reads the cell and returns what [`next`] wants written, with the cell's address.
    fn step(&self, window: usize) -> Option<(usize, u8)> {
        let field = FIELD.load(Ordering::Acquire);
        if field == 0 {
            return None;
        }
        let shown = (self.shown)();
        let saved = match SAVED.load(Ordering::Acquire) {
            NONE => None,
            mode => Some(mode),
        };
        if !shown && saved.is_none() {
            return None;
        }
        let at = self.cell(window, field)?;
        let mut byte = [0u8];
        if !self.memory.read(at, &mut byte) {
            return None;
        }
        let (write, keep) = next(shown, byte[0], saved);
        SAVED.store(keep.unwrap_or(NONE), Ordering::Release);
        write.map(|mode| (at, mode))
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for TextModeHook<M> {
    fn before(&self, call: &RenderCall) {
        let Some((at, mode)) = self.step(call.window) else {
            return;
        };
        // SAFETY: `at` is the byte of the window's `Cell<TextRenderingMode>`, just read through
        // the `Rc` the window holds, on the UI thread that owns it, before this frame's paint
        // reads it; a `Cell` has no borrow to break, and `mode` is one of its values.
        unsafe { (at as *mut u8).write(mode) };
        #[cfg(native_hooks)]
        crate::hooks::element_rules::refresh::want_frame();
        (self.log)(&format!(
            "backdrop: text drawn {} ({})",
            if mode == GRAYSCALE {
                "grayscale while the picture shows"
            } else {
                "as before, the picture is gone"
            },
            mode
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[test]
    fn grayscale_while_shown_and_the_old_mode_after() {
        // Shown: the platform's choice is put aside for grayscale, once.
        assert_eq!(
            next(true, PLATFORM_DEFAULT, None),
            (Some(GRAYSCALE), Some(PLATFORM_DEFAULT))
        );
        assert_eq!(
            next(true, GRAYSCALE, Some(PLATFORM_DEFAULT)),
            (None, Some(PLATFORM_DEFAULT))
        );
        // The client asks for subpixel again while shown: grayscale again, the first mode kept.
        assert_eq!(
            next(true, SUBPIXEL, Some(PLATFORM_DEFAULT)),
            (Some(GRAYSCALE), Some(PLATFORM_DEFAULT))
        );
        // Gone: the mode comes back.
        assert_eq!(
            next(false, GRAYSCALE, Some(PLATFORM_DEFAULT)),
            (Some(PLATFORM_DEFAULT), None)
        );
        assert_eq!(
            next(false, GRAYSCALE, Some(SUBPIXEL)),
            (Some(SUBPIXEL), None)
        );
    }

    #[test]
    fn what_was_not_set_here_is_left_alone() {
        // Never shown: nothing.
        for mode in [PLATFORM_DEFAULT, SUBPIXEL, GRAYSCALE] {
            assert_eq!(next(false, mode, None), (None, None));
        }
        // Grayscale already, by the client: nothing to put aside, nothing to give back.
        assert_eq!(next(true, GRAYSCALE, None), (None, None));
        // Changed by the client after the picture went: stays.
        assert_eq!(next(false, SUBPIXEL, Some(PLATFORM_DEFAULT)), (None, None));
        // Not a mode: untouched either way.
        assert_eq!(next(true, 7, None), (None, None));
        assert_eq!(next(false, 7, Some(0)), (None, Some(0)));
    }

    /// Memory of words and bytes at given addresses.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<HashMap<usize, u8>>>);

    impl Fake {
        fn word(&self, at: usize, value: usize) {
            let mut map = self.0.lock().unwrap();
            for (i, b) in value.to_le_bytes().into_iter().enumerate() {
                map.insert(at + i, b);
            }
        }
    }

    impl Memory for Fake {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let map = self.0.lock().unwrap();
            for (i, b) in buf.iter_mut().enumerate() {
                match map.get(&(addr + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    fn hook(memory: Fake, shown: fn() -> bool) -> TextModeHook<Fake> {
        TextModeHook {
            memory,
            log: Arc::new(|_| {}),
            shown,
        }
    }

    /// The cell's address is read through the window's `Rc`, which must look alive; one test
    /// owns the statics.
    #[test]
    fn the_cell_is_found_through_a_live_rc() {
        const WINDOW: usize = 0x1000;
        const FIELD_AT: usize = 0x4e48;
        const RC: usize = 0x9000;
        let memory = Fake::default();
        memory.word(WINDOW + FIELD_AT, RC);
        memory.word(RC, 2);
        memory.word(RC + 8, 1);
        memory
            .0
            .lock()
            .unwrap()
            .insert(RC + VALUE, PLATFORM_DEFAULT);

        set_field(0);
        assert_eq!(hook(memory.clone(), || true).step(WINDOW), None, "no field");
        set_field(FIELD_AT);
        SAVED.store(NONE, Ordering::Release);
        assert_eq!(
            hook(memory.clone(), || false).step(WINDOW),
            None,
            "not shown"
        );
        assert_eq!(
            hook(memory.clone(), || true).step(WINDOW),
            Some((RC + VALUE, GRAYSCALE))
        );
        assert_eq!(SAVED.load(Ordering::Acquire), PLATFORM_DEFAULT);
        memory.0.lock().unwrap().insert(RC + VALUE, GRAYSCALE);
        assert_eq!(
            hook(memory.clone(), || false).step(WINDOW),
            Some((RC + VALUE, PLATFORM_DEFAULT))
        );
        assert_eq!(SAVED.load(Ordering::Acquire), NONE);

        // A dead `Rc` (no weak count) is not written.
        memory.word(RC + 8, 0);
        memory
            .0
            .lock()
            .unwrap()
            .insert(RC + VALUE, PLATFORM_DEFAULT);
        assert_eq!(hook(memory, || true).step(WINDOW), None);
        set_field(0);
        SAVED.store(NONE, Ordering::Release);
    }
}
